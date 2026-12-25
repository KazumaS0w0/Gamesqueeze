use rusqlite::Connection;
use std::path::{Path, PathBuf};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[test]
fn reopen_unicode() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.db");
    let path = dir.path().join("游戏 ü");
    std::fs::create_dir(&path).unwrap();
    for _ in 0..2 {
        folders(&file, Some(&path)).unwrap();
    }
    assert_eq!(folders(&file, None).unwrap(), [path]);
}
#[test]
fn newer_schema() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("test.db");
    Connection::open(&file)
        .unwrap()
        .execute_batch("PRAGMA user_version=999")
        .unwrap();
    assert!(folders(&file, None).is_err());
}

pub fn migrate(db: &mut Connection) -> rusqlite::Result<()> {
    db.execute_batch("PRAGMA foreign_keys=ON")?;
    let _ = db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;");
    let tx = db.transaction()?;
    let ver = tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    match ver {
        0 => {
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS ds_evidence(
                    game TEXT PRIMARY KEY REFERENCES games(id),
                    generation INTEGER NOT NULL,
                    complete INTEGER NOT NULL,
                    checked_at INTEGER NOT NULL,
                    files_json TEXT NOT NULL
                 );
                 PRAGMA user_version=2;",
            )?;
        }
        1 => {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS ds_evidence(
                    game TEXT PRIMARY KEY REFERENCES games(id),
                    generation INTEGER NOT NULL,
                    complete INTEGER NOT NULL,
                    checked_at INTEGER NOT NULL,
                    files_json TEXT NOT NULL
                 );
                 PRAGMA user_version=2;",
            )?;
        }
        2 => (),
        _ => return Err(rusqlite::Error::InvalidQuery),
    }
    tx.commit()
}

pub fn recent_game_jobs(db: &Connection, game_id: &str, limit: usize) -> Vec<String> {
    let Ok(mut stmt) = db.prepare(
        "SELECT datetime(started,'unixepoch','localtime') || ' · ' || action || ' ' || coalesce(method,'') || ' · ' || state
         FROM jobs WHERE game=? ORDER BY id DESC LIMIT ?",
    ) else {
        return Vec::new();
    };
    stmt.query_map(rusqlite::params![game_id, limit as i64], |r| r.get(0))
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

#[test]
fn b01_store() {
    let mut db = Connection::open_in_memory().unwrap();
    for _ in 0..2 {
        migrate(&mut db).unwrap();
    }
    let ver: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ver, 2);
    for tbl in [
        "games",
        "files",
        "jobs",
        "events",
        "settings",
        "samples",
        "ds_evidence",
    ] {
        let ok: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
                [tbl],
                |r| r.get(0),
            )
            .unwrap();
        assert!(ok, "missing table {tbl}");
    }
}

/// Remove orphan duplicate `games` rows left by older builds that inserted raw UTF-8
/// device paths as `games.id` during estimate caching. Preserves all rows with jobs/files.
pub fn cleanup_corrupt_games(db: &Connection) -> rusqlite::Result<usize> {
    db.execute(
        "DELETE FROM samples WHERE game LIKE '\\\\?\\%'
         AND game NOT IN (SELECT game FROM jobs)
         AND game NOT IN (SELECT game FROM files)",
        [],
    )?;
    db.execute(
        "DELETE FROM ds_evidence WHERE game LIKE '\\\\?\\%'
         AND game NOT IN (SELECT game FROM jobs)
         AND game NOT IN (SELECT game FROM files)",
        [],
    )?;
    db.execute(
        "DELETE FROM games WHERE id LIKE '\\\\?\\%'
         AND id NOT IN (SELECT game FROM jobs)
         AND id NOT IN (SELECT game FROM files)",
        [],
    )
}

/// Persist all scanned games, DirectStorage evidence, and local-change alert deduplication
/// in a single SQLite transaction instead of per-game autocommit fsyncs.
pub fn save_scan_batch(
    db: &mut Connection,
    games: &[crate::catalog::Game],
    generation: i64,
    alert_opt_in: bool,
) -> Result<Option<String>> {
    let tx = db.transaction()?;
    let mut alert_title: Option<String> = None;
    for g in games {
        save_game(&tx, g, generation)?;
        crate::direct_storage::save_evidence(&tx, &g.id, generation, !g.incomplete, &g.hints)?;
        if alert_title.is_none() && g.update_info.has_candidates() {
            let fp = crate::estimate::fingerprint(&g.candidate_list);
            if crate::updates::should_alert_change(&tx, alert_opt_in, &g.id, &fp).unwrap_or(false) {
                alert_title = Some(g.title.clone());
            }
        }
    }
    tx.commit()?;
    Ok(alert_title)
}

pub fn save_game(db: &Connection, g: &crate::catalog::Game, generation: i64) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let root: Vec<u8> = g
        .path
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    let aliases = serde_json::to_string(&g.aliases)?;
    db.execute(
        "INSERT INTO games(id,root,title,aliases,build,generation,scanned,status) VALUES(?,?,?,?,?,?,unixepoch(),?)
         ON CONFLICT(id) DO UPDATE SET root=excluded.root, title=excluded.title, aliases=excluded.aliases,
         build=coalesce(excluded.build,games.build), generation=excluded.generation, scanned=excluded.scanned, status=excluded.status",
        rusqlite::params![
            g.id,
            root,
            g.title,
            aliases,
            g.build,
            generation,
            if g.offline { "offline" } else { "local" }
        ],
    )?;
    Ok(())
}

pub fn cached_offline_games(
    db: &Connection,
    active_ids: &std::collections::HashSet<String>,
) -> Vec<crate::catalog::Game> {
    use std::os::windows::ffi::OsStringExt;
    let Ok(mut stmt) =
        db.prepare("SELECT id, root, title, aliases, build, baseline_build FROM games")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Vec<u8>>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, Option<String>>(5)?,
        ))
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows.flatten() {
        let (id, root_bytes, title, aliases_json, build, _baseline_build) = row;
        if active_ids.contains(&id) || root_bytes.len() % 2 != 0 {
            continue;
        }
        let words: Vec<u16> = root_bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .collect();
        let path = PathBuf::from(std::ffi::OsString::from_wide(&words));
        if path.exists() {
            continue;
        }
        let aliases: Vec<String> = serde_json::from_str(&aliases_json).unwrap_or_default();
        let platform = if aliases.is_empty() {
            "Cache".to_owned()
        } else {
            aliases.join(" + ")
        };
        let drive = path
            .components()
            .next()
            .map(|v| {
                v.as_os_str()
                    .to_string_lossy()
                    .trim_start_matches(r"\\?\")
                    .to_owned()
            })
            .unwrap_or_default();
        out.push(crate::catalog::Game {
            id,
            title,
            platform,
            aliases,
            build,
            drive,
            offline: true,
            block_reason: Some("Drive offline atau folder tidak terjangkau".into()),
            path,
            ..Default::default()
        });
    }
    out
}

pub fn load_cached_snapshot(db: &Connection) -> (Vec<crate::catalog::Game>, String) {
    use std::os::windows::ffi::OsStringExt;
    let stamp: String = db
        .query_row(
            "SELECT coalesce(strftime('%H.%M', max(scanned), 'unixepoch', 'localtime'), '') FROM games",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();
    let Ok(mut stmt) = db.prepare(
        "SELECT id, root, title, aliases, build, status FROM games ORDER BY title COLLATE NOCASE",
    ) else {
        return (Vec::new(), stamp);
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Vec<u8>>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, String>(5)?,
        ))
    }) else {
        return (Vec::new(), stamp);
    };
    let mut out = Vec::new();
    for row in rows.flatten() {
        let (id, root_bytes, title, aliases_json, build, status) = row;
        if !root_bytes.len().is_multiple_of(2) {
            continue;
        }
        let words: Vec<u16> = root_bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .collect();
        let path = PathBuf::from(std::ffi::OsString::from_wide(&words));
        let aliases: Vec<String> = serde_json::from_str(&aliases_json).unwrap_or_default();
        let platform = if aliases.is_empty() {
            "Cache".to_owned()
        } else {
            aliases.join(" + ")
        };
        let drive = path
            .components()
            .next()
            .map(|v| {
                v.as_os_str()
                    .to_string_lossy()
                    .trim_start_matches(r"\\?\")
                    .to_owned()
            })
            .unwrap_or_default();
        let offline = status == "offline" || !path.exists();
        let mut g = crate::catalog::Game {
            id: id.clone(),
            title,
            platform,
            aliases,
            build,
            drive,
            offline,
            block_reason: offline.then(|| "Drive offline atau folder tidak terjangkau".into()),
            path,
            ..Default::default()
        };
        if let Ok(Some((complete, checked_at, files))) =
            crate::direct_storage::load_evidence(db, &id)
        {
            g.hints = files.clone();
            g.ds = crate::direct_storage::classify(files, None, complete, Some(checked_at));
        }
        out.push(g);
    }
    (out, stamp)
}

pub fn recover_interrupted(db: &Connection) -> rusqlite::Result<usize> {
    use std::os::windows::ffi::OsStringExt;
    let mut stmt = db.prepare(
        "SELECT j.id, g.root, j.action FROM jobs j JOIN games g ON g.id=j.game WHERE j.state IN ('planned','started')",
    )?;
    let stale: Vec<(i64, Vec<u8>, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .flatten()
        .collect();
    drop(stmt);
    let mut count = 0usize;
    for (job_id, root_bytes, action) in stale {
        let mut reason =
            "Aplikasi berhenti sebelum pekerjaan selesai; pindai ulang untuk verifikasi."
                .to_owned();
        if root_bytes.len().is_multiple_of(2) {
            let words: Vec<u16> = root_bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|x| u16::from_le_bytes([x[0], x[1]]))
                .collect();
            let root = PathBuf::from(std::ffi::OsString::from_wide(&words));
            let last_rel: Option<String> = db
                .query_row(
                    "SELECT detail FROM events WHERE job=? AND state='started' ORDER BY id DESC LIMIT 1",
                    [job_id],
                    |r| r.get(0),
                )
                .ok();
            if let Some(rel) = last_rel {
                let candidate = root.join(&rel);
                if action == "Kompresi" && matches!(crate::compact::probe(&candidate), Ok(Some(_)))
                {
                    reason = format!(
                        "Terputus (Perlu tinjau): '{rel}' sudah terkompres WOF tanpa verifikasi penuh."
                    );
                }
            }
        }
        count += db.execute(
            "UPDATE jobs SET state='Terputus', ended=unixepoch(), reason=coalesce(reason,?) WHERE id=?",
            rusqlite::params![reason, job_id],
        )?;
    }
    Ok(count)
}

#[test]
fn d05_journal() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db).unwrap();
    db.execute_batch(
        "INSERT INTO games(id,root,title,aliases,status) VALUES('g1',x'01','Game','[]','local');
         INSERT INTO jobs(game,batch,action,state,started) VALUES('g1','b1','Kompresi','planned',10);",
    )
    .unwrap();
    assert_eq!(recover_interrupted(&db).unwrap(), 1);
    let st: String = db
        .query_row("SELECT state FROM jobs WHERE game='g1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(st, "Terputus");
}

#[test]
fn d09_recover() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch(
        "INSERT INTO games(id,root,title,aliases,status) VALUES('x',x'01','Ex','[]','local');
         INSERT INTO jobs(game,batch,action,state,started) VALUES('x','b1','Kompresi','started',10);",
    )
    .unwrap();
    assert_eq!(recover_interrupted(&db).unwrap(), 1);
    let state: String = db
        .query_row("SELECT state FROM jobs WHERE game='x'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(state, "Terputus");
    assert_eq!(recover_interrupted(&db).unwrap(), 0);
}

pub fn remove_manual_conn(db: &Connection, path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let bytes: Vec<u8> = path
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    db.execute("DELETE FROM manual WHERE root=?", [bytes])?;
    Ok(())
}

pub fn remove_manual(path: &Path) -> Result<()> {
    let db = connect()?;
    remove_manual_conn(&db, path)
}

pub fn reset_preferences(db: &Connection) -> rusqlite::Result<()> {
    db.execute("DELETE FROM settings", [])?;
    Ok(())
}

#[test]
fn e04_folders() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db).unwrap();
    db.execute_batch(
        "INSERT INTO games(id,root,title,aliases,status) VALUES('g1',x'01','A','[]','local');
         INSERT INTO jobs(game,batch,action,state,started) VALUES('g1','b','Kompresi','Selesai',1);
         INSERT INTO settings(key,value) VALUES('theme','oled'),('worker_mode','2');",
    )
    .unwrap();
    reset_preferences(&db).unwrap();
    let settings_left: i64 = db
        .query_row("SELECT count(*) FROM settings", [], |r| r.get(0))
        .unwrap();
    let jobs_left: i64 = db
        .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(settings_left, 0);
    assert_eq!(jobs_left, 1);
}

pub fn load(add: Option<&Path>) -> Result<Vec<PathBuf>> {
    folders(&location()?, add)
}
pub fn connect() -> Result<Connection> {
    let mut db =
        Connection::open_with_flags(location()?, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch("PRAGMA foreign_keys=ON")?;
    let _ = db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;");
    let ver = db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    if ver == 1 {
        migrate(&mut db)?;
    } else if ver != 2 {
        return Err("Versi database tidak cocok".into());
    }
    Ok(db)
}
static PORTABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_portable(on: bool) {
    PORTABLE.store(on, std::sync::atomic::Ordering::Release);
}

pub fn is_portable() -> bool {
    PORTABLE.load(std::sync::atomic::Ordering::Acquire)
}

pub fn machine_fingerprint() -> String {
    winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Cryptography")
        .and_then(|k| k.get_value::<String, _>("MachineGuid"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .unwrap_or_else(|| "unknown-machine".to_owned())
}

/// In portable mode, detect when the DB moved to a different machine and clear
/// inherited schedule/machine authorizations so identities must be re-validated.
pub fn verify_portable_machine(db: &Connection, current_id: &str) -> rusqlite::Result<bool> {
    use rusqlite::OptionalExtension;
    let prev: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key='portable_machine'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match prev {
        Some(old) if old != current_id => {
            db.execute(
                "DELETE FROM settings WHERE key LIKE 'schedule_%' OR key='first_tray_hint'",
                [],
            )?;
            db.execute(
                "INSERT OR REPLACE INTO settings(key,value) VALUES('portable_machine',?)",
                [current_id],
            )?;
            Ok(false)
        }
        None => {
            db.execute(
                "INSERT OR REPLACE INTO settings(key,value) VALUES('portable_machine',?)",
                [current_id],
            )?;
            Ok(true)
        }
        Some(_) => Ok(true),
    }
}

#[test]
fn k06_machine_change() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db).unwrap();
    assert!(verify_portable_machine(&db, "pc-a").unwrap());
    db.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES('schedule_enabled','1')",
        [],
    )
    .unwrap();
    assert!(!verify_portable_machine(&db, "pc-b").unwrap());
    let enabled: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key='schedule_enabled'",
            [],
            |r| r.get(0),
        )
        .ok();
    assert_eq!(enabled, None);
}

pub fn db_location(
    portable: bool,
    exe_dir: Option<&Path>,
    local_app_data: Option<&Path>,
) -> Result<PathBuf> {
    if portable {
        let dir = exe_dir.ok_or("Direktori aplikasi tidak ditemukan")?;
        std::fs::create_dir_all(dir)?;
        return Ok(dir.join("library.db"));
    }
    let root = local_app_data
        .ok_or("LOCALAPPDATA tidak ditemukan")?
        .join("GameSqueeze");
    std::fs::create_dir_all(&root)?;
    Ok(root.join("library.db"))
}

#[test]
fn k06_portable() {
    let dir = tempfile::tempdir().unwrap();
    let p = db_location(true, Some(dir.path()), None).unwrap();
    assert_eq!(p, dir.path().join("library.db"));
    let app = tempfile::tempdir().unwrap();
    let s = db_location(false, None, Some(app.path())).unwrap();
    assert_eq!(s, app.path().join("GameSqueeze").join("library.db"));
}

fn location() -> Result<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    db_location(is_portable(), exe_dir.as_deref(), local.as_deref())
}
pub fn manual_folders(db: &mut Connection, add: Option<&Path>) -> Result<Vec<PathBuf>> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let tx = db.transaction()?;
    if let Some(p) = add {
        let bytes = p
            .as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        tx.execute("INSERT OR IGNORE INTO manual VALUES (?)", [bytes])?;
    }
    let mut paths = vec![];
    for row in tx
        .prepare("SELECT root FROM manual")?
        .query_map([], |r| r.get::<_, Vec<u8>>(0))?
    {
        let b = row?;
        if b.len() % 2 != 0 {
            return Err("Path rusak".into());
        }
        let words = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .collect::<Vec<_>>();
        paths.push(PathBuf::from(std::ffi::OsString::from_wide(&words)));
    }
    tx.commit()?;
    Ok(paths)
}

fn folders(file: &Path, add: Option<&Path>) -> Result<Vec<PathBuf>> {
    let mut db = Connection::open(file)?;
    migrate(&mut db).map_err(|_| "Versi basis data tidak didukung")?;
    manual_folders(&mut db, add)
}
#[test]
fn history_order() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("INSERT INTO games(id,root,title,aliases,status) VALUES('x',x'01','Example','[]','local');INSERT INTO jobs(game,batch,action,state,started) VALUES('x','single','Kompresi','Selesai',1),('x','single','Dekompresi','Terhenti',2)").unwrap();
    let rows = history(&db).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].summary.contains("Dekompresi"));
}
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub id: i64,
    pub title: String,
    pub state: String,
    pub summary: String,
}

pub fn history(db: &Connection) -> Result<Vec<HistoryEntry>> {
    let mut stmt = db.prepare(
        "SELECT j.id, g.title,
         CASE WHEN j.state='started' THEN 'Belum terverifikasi' ELSE j.state END,
         datetime(j.started,'unixepoch','localtime'),
         coalesce(j.drive_label,''),
         j.action,
         coalesce(j.method,''),
         CASE WHEN j.ended IS NOT NULL AND j.ended >= j.started THEN (j.ended - j.started) ELSE NULL END,
         j.before_bytes,
         j.after_bytes,
         (SELECT count(*) FROM events WHERE job=j.id AND state='verified'),
         coalesce(j.reason,'')
         FROM jobs j JOIN games g ON g.id=j.game ORDER BY j.id DESC LIMIT 50",
    )?;
    let rows = stmt.query_map([], |r| {
        let id: i64 = r.get(0)?;
        let title: String = r.get(1)?;
        let state: String = r.get(2)?;
        let started: String = r.get(3)?;
        let drive: String = r.get(4)?;
        let action: String = r.get(5)?;
        let method: String = r.get(6)?;
        let dur: Option<i64> = r.get(7)?;
        let before: Option<i64> = r.get(8)?;
        let after: Option<i64> = r.get(9)?;
        let count: i64 = r.get(10)?;
        let reason: String = r.get(11)?;
        let mut parts = vec![started];
        if !drive.is_empty() {
            parts.push(drive);
        }
        parts.push(if method.is_empty() {
            action
        } else {
            format!("{action} {method}")
        });
        if let Some(s) = dur {
            parts.push(format!("{s} dtk"));
        }
        if let (Some(b), Some(a)) = (before, after) {
            let delta = b - a;
            let lbl = if delta >= 0 {
                format!("Hemat {}", crate::metrics::iec(delta as u128))
            } else {
                format!(
                    "Bertambah {}",
                    crate::metrics::iec(delta.unsigned_abs() as u128)
                )
            };
            parts.push(format!(
                "{} → {} ({lbl})",
                crate::metrics::iec(b.max(0) as u128),
                crate::metrics::iec(a.max(0) as u128)
            ));
        }
        parts.push(format!("{state} · {count} file"));
        if !reason.is_empty() {
            parts.push(reason);
        }
        Ok(HistoryEntry {
            id,
            title,
            state,
            summary: parts.join("   ·   "),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[derive(Clone, Debug)]
pub struct JobBreakdown {
    pub text: String,
    pub failed_count: usize,
    pub is_compress: bool,
}

pub fn job_detail(db: &Connection, job_id: i64) -> Result<JobBreakdown> {
    let (header, action): (String, String) = db.query_row(
        "SELECT g.title || '\n' || datetime(j.started,'unixepoch','localtime') || ' · ' || j.action || ' ' || coalesce(j.method,'') || ' · ' || j.state || coalesce('\nAlasan: ' || j.reason, ''), j.action
         FROM jobs j JOIN games g ON g.id=j.game WHERE j.id=?",
        [job_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut stmt =
        db.prepare("SELECT fid, state, detail FROM events WHERE job=? ORDER BY id ASC LIMIT 200")?;
    let mut verified_fids = std::collections::HashSet::new();
    let mut started_fids = Vec::new();
    let mut skipped_count = 0usize;
    let mut lines = Vec::new();
    let rows = stmt.query_map([job_id], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in rows.flatten() {
        let (fid, st, det) = row;
        if st == "verified" {
            if let Some(id) = fid {
                verified_fids.insert(id);
            }
        } else if st == "started" {
            if let Some(id) = fid {
                started_fids.push(id);
            }
        } else if st == "skipped" {
            skipped_count += 1;
        }
        lines.push(format!("[{st}] {det}"));
    }
    let failed_count = started_fids
        .into_iter()
        .filter(|id| !verified_fids.contains(id))
        .count();
    let text = format!(
        "{header}\n\nRingkasan: {} sukses · {} dilewati · {} gagal\n\nRincian berkas ({} catatan):\n{}",
        verified_fids.len(),
        skipped_count,
        failed_count,
        lines.len(),
        if lines.is_empty() {
            "Tidak ada catatan berkas.".to_owned()
        } else {
            lines.join("\n")
        }
    );
    Ok(JobBreakdown {
        text,
        failed_count,
        is_compress: action == "Kompresi",
    })
}

#[test]
fn e02_details() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db).unwrap();
    db.execute_batch(
        "INSERT INTO games(id,root,title,aliases,status) VALUES('g1',x'01','Alpha','[]','local');
         INSERT INTO jobs(id,game,batch,action,method,state,started,reason) VALUES(5,'g1','b','Kompresi','XPRESS8K','Parsial',10,'File terkunci');
         INSERT INTO events(job,at,fid,state,detail) VALUES(5,10,'f1','started','a.pak'),(5,11,'f1','verified','a.pak'),(5,12,'f2','started','b.pak');",
    )
    .unwrap();
    let info = job_detail(&db, 5).unwrap();
    assert_eq!(info.failed_count, 1);
    assert!(info.is_compress);
    assert!(info.text.contains("1 sukses · 0 dilewati · 1 gagal"));
    assert!(info.text.contains("b.pak"));
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrendDay {
    pub date: String,
    pub saved: i64,
    pub restored: i64,
    pub net: Option<i64>,
    pub has_jobs: bool,
}

#[test]
fn g03_history() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db).unwrap();
    db.execute_batch(
        "INSERT INTO games(id,root,title,aliases,status) VALUES('x',x'01','Ex','[]','local');
         INSERT INTO jobs(game,batch,action,drive_label,state,started,ended,before_bytes,after_bytes)
         VALUES('x','a','Kompresi','D:','Selesai',1,unixepoch(),1000,200),
               ('x','b','Dekompresi','D:','Selesai',2,unixepoch(),200,500),
               ('x','c','Kompresi','C:','Selesai',3,unixepoch(),500,100);",
    )
    .unwrap();
    let (has_d, days_d) = trend_for_drive(&db, Some("D:")).unwrap();
    assert!(has_d);
    let today = days_d.last().unwrap();
    assert_eq!(today.saved, 800);
    assert_eq!(today.restored, 300);
    assert_eq!(today.net, Some(500));
    let (has_e, _) = trend_for_drive(&db, Some("E:")).unwrap();
    assert!(!has_e);
}

#[test]
fn net_days() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("INSERT INTO games(id,root,title,aliases,status) VALUES('x',x'01','Example','[]','local');INSERT INTO jobs(game,batch,action,state,started,ended,before_bytes,after_bytes)VALUES('x','a','Kompresi','Selesai',1,unixepoch(),100,40),('x','b','Dekompresi','Selesai',2,unixepoch(),30,50),('x','c','Kompresi','Selesai',3,unixepoch()-86400,NULL,NULL)").unwrap();
    let (_, v) = trend_for_drive(&db, None).unwrap();
    assert_eq!(v.len(), 30);
    assert_eq!(v[29].net, Some(40));
    assert_eq!(v[28].net, None);
    assert_eq!(v[27].net, Some(0));
}

pub fn trend_for_drive(db: &Connection, drive: Option<&str>) -> Result<(bool, Vec<TrendDay>)> {
    let drv = drive.filter(|d| !d.is_empty());
    let has_any: bool = if let Some(d) = drv {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE drive_label=?)",
            [d],
            |r| r.get(0),
        )?
    } else {
        db.query_row("SELECT EXISTS(SELECT 1 FROM jobs)", [], |r| r.get(0))?
    };
    let mut stmt = db.prepare(
        "WITH RECURSIVE days(d) AS (
            SELECT date('now','localtime','-29 days')
            UNION ALL
            SELECT date(d,'+1 day') FROM days WHERE d < date('now','localtime')
        )
        SELECT d,
            coalesce(sum(CASE WHEN j.before_bytes > j.after_bytes THEN j.before_bytes - j.after_bytes ELSE 0 END), 0),
            coalesce(sum(CASE WHEN j.after_bytes > j.before_bytes THEN j.after_bytes - j.before_bytes ELSE 0 END), 0),
            CASE
                WHEN count(j.id) = 0 THEN 0
                WHEN count(j.id) = count(j.before_bytes - j.after_bytes) AND min(j.state = 'Selesai')
                    THEN sum(j.before_bytes - j.after_bytes)
            END,
            count(j.id) > 0
        FROM days
        LEFT JOIN jobs j
            ON date(coalesce(j.ended, j.started), 'unixepoch', 'localtime') = d
            AND (?1 IS NULL OR j.drive_label = ?1)
        GROUP BY d
        ORDER BY d",
    )?;
    let list = stmt
        .query_map([drv], |r| {
            Ok(TrendDay {
                date: r.get(0)?,
                saved: r.get(1)?,
                restored: r.get(2)?,
                net: r.get(3)?,
                has_jobs: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((has_any, list))
}
