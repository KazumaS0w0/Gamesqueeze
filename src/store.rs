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

pub fn recover_interrupted(db: &Connection) -> rusqlite::Result<usize> {
    db.execute(
        "UPDATE jobs SET state='Terputus', ended=unixepoch(), reason=coalesce(reason,'Aplikasi berhenti sebelum pekerjaan selesai; pindai ulang untuk verifikasi.') WHERE state='started'",
        [],
    )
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

pub fn load(add: Option<&Path>) -> Result<Vec<PathBuf>> {
    folders(&location()?, add)
}
pub fn connect() -> Result<Connection> {
    let mut db =
        Connection::open_with_flags(location()?, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch("PRAGMA foreign_keys=ON")?;
    let ver = db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    if ver == 1 {
        migrate(&mut db)?;
    } else if ver != 2 {
        return Err("Versi database tidak cocok".into());
    }
    Ok(db)
}
fn location() -> Result<PathBuf> {
    let root =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA tidak ditemukan")?)
            .join("GameSqueeze");
    std::fs::create_dir_all(&root)?;
    Ok(root.join("library.db"))
}
fn folders(file: &Path, add: Option<&Path>) -> Result<Vec<PathBuf>> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let mut db = Connection::open(file)?;
    migrate(&mut db).map_err(|_| "Versi basis data tidak didukung")?;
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
#[test]
fn history_order() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("INSERT INTO games(id,root,title,aliases,status) VALUES('x',x'01','Example','[]','local');INSERT INTO jobs(game,batch,action,state,started) VALUES('x','single','Kompresi','Selesai',1),('x','single','Dekompresi','Terhenti',2)").unwrap();
    let rows = history(&db).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].1.contains("Dekompresi"));
}
pub fn history(db: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt=db.prepare("SELECT title, datetime(j.started,'unixepoch','localtime') || '   ·   ' || action || '   ' || coalesce(method,'') || '   ·   ' || CASE WHEN state='started' THEN 'Belum terverifikasi' ELSE state END || '   ·   ' || (SELECT count(*) FROM events WHERE job=j.id AND state='verified') || ' file' || coalesce('   ·   ' || reason,'') FROM jobs j JOIN games g ON g.id=j.game ORDER BY j.id DESC LIMIT 50")?;
    Ok(stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}
#[test]
fn net_days() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("INSERT INTO games(id,root,title,aliases,status) VALUES('x',x'01','Example','[]','local');INSERT INTO jobs(game,batch,action,state,started,ended,before_bytes,after_bytes)VALUES('x','a','Kompresi','Selesai',1,unixepoch(),100,40),('x','b','Dekompresi','Selesai',2,unixepoch(),30,50),('x','c','Kompresi','Selesai',3,unixepoch()-86400,NULL,NULL)").unwrap();
    let v = trend(&db).unwrap();
    assert_eq!(v.len(), 30);
    assert_eq!(v[29].1, Some(40));
    assert_eq!(v[28].1, None);
    assert_eq!(v[27].1, Some(0));
}
pub fn trend(db: &Connection) -> Result<Vec<(String, Option<i64>)>> {
    let mut stmt=db.prepare("WITH RECURSIVE days(d) AS (SELECT date('now','localtime','-29 days') UNION ALL SELECT date(d,'+1 day') FROM days WHERE d<date('now','localtime')) SELECT d, CASE WHEN count(j.id)=0 THEN 0 WHEN count(j.id)=count(j.before_bytes-j.after_bytes) AND min(j.state='Selesai') THEN sum(j.before_bytes-j.after_bytes) END FROM days LEFT JOIN jobs j ON date(coalesce(j.ended,j.started),'unixepoch','localtime')=d GROUP BY d ORDER BY d")?;
    Ok(stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}
