use rusqlite::Connection;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WofCacheEntry {
    pub logical: u64,
    pub mtime: i64,
    pub ctime: i64,
    pub method: Option<&'static str>,
    pub allocated: u64,
}

#[derive(Clone, Debug, Default)]
pub struct WofCacheDelta {
    pub upserts: Vec<(i64, WofCacheEntry)>,
    pub stale_fids: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WofSkippedEntry {
    pub fid: String,
    /// Exact logical size in bytes, or `< 0` for legacy rows backfilled from `events`.
    pub logical: i64,
    /// Exact Windows FILETIME `LastWriteTime`, or `< 0` for legacy backfilled rows.
    pub mtime: i64,
    pub method: &'static str,
    /// Unix epoch seconds when the skip was recorded.
    pub recorded_at: i64,
}

#[derive(Clone, Debug, Default)]
pub struct WofSkippedDelta {
    pub upserts: Vec<WofSkippedEntry>,
    pub stale_fids: Vec<String>,
}

pub fn method_rank(method: &str) -> u8 {
    match method {
        "XPRESS4K" => 1,
        "XPRESS8K" => 2,
        "XPRESS16K" => 3,
        "LZX" => 4,
        _ => 0,
    }
}

/// Convert Windows FILETIME (100-ns ticks since 1601-01-01) to Unix epoch seconds.
pub fn filetime_to_unix_secs(ft: i64) -> Option<i64> {
    const EPOCH_DIFF_SECS: i64 = 11_644_473_600;
    if ft <= 0 {
        return None;
    }
    (ft / 10_000_000).checked_sub(EPOCH_DIFF_SECS)
}

pub fn parse_fid_key(fid: &str) -> Option<(u32, i64)> {
    let mut parts = fid.split(':');
    let vol: u32 = parts.next()?.parse().ok()?;
    let hi: u32 = parts.next()?.parse().ok()?;
    let lo: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let raw = (u64::from(hi) << 32) | u64::from(lo);
    Some((vol, raw as i64))
}

impl WofSkippedEntry {
    pub fn is_legacy(&self) -> bool {
        self.logical < 0 || self.mtime < 0
    }

    pub fn matches_file(&self, eof: u64, mtime: i64, target_method: &str) -> bool {
        let target_rank = method_rank(target_method);
        if target_rank == 0 || method_rank(self.method) < target_rank {
            return false;
        }
        if self.is_legacy() {
            filetime_to_unix_secs(mtime).is_some_and(|u| u <= self.recorded_at)
        } else {
            u64::try_from(self.logical).ok() == Some(eof) && self.mtime == mtime
        }
    }
}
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

const V3_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS wof_cache(
    game TEXT NOT NULL REFERENCES games(id) ON DELETE CASCADE,
    fid INTEGER NOT NULL,
    logical INTEGER NOT NULL,
    mtime INTEGER NOT NULL,
    ctime INTEGER NOT NULL,
    method TEXT,
    allocated INTEGER NOT NULL,
    PRIMARY KEY(game, fid)
);
CREATE TABLE IF NOT EXISTS game_cache(
    game TEXT PRIMARY KEY REFERENCES games(id) ON DELETE CASCADE,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    allocated_bytes INTEGER NOT NULL DEFAULT 0,
    saved_bytes INTEGER NOT NULL DEFAULT 0,
    wof_count INTEGER NOT NULL DEFAULT 0,
    wof_logical INTEGER NOT NULL DEFAULT 0,
    candidates_count INTEGER NOT NULL DEFAULT 0,
    eligible_bytes INTEGER NOT NULL DEFAULT 0,
    incomplete INTEGER NOT NULL DEFAULT 0,
    block_reason TEXT,
    managed INTEGER NOT NULL DEFAULT 0,
    restore INTEGER NOT NULL DEFAULT 0,
    estimate_bytes INTEGER,
    covered_bytes INTEGER NOT NULL DEFAULT 0,
    update_changed INTEGER NOT NULL DEFAULT 0,
    update_build_only INTEGER NOT NULL DEFAULT 0,
    update_last_method TEXT
);
PRAGMA user_version=3;";

const V4_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS wof_skipped(
    game TEXT NOT NULL REFERENCES games(id) ON DELETE CASCADE,
    fid TEXT NOT NULL,
    logical INTEGER NOT NULL,
    mtime INTEGER NOT NULL,
    method TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY(game, fid)
);
INSERT OR IGNORE INTO wof_skipped(game, fid, logical, mtime, method, recorded_at)
SELECT j.game,
       e.fid,
       -1,
       -1,
       CASE max(CASE coalesce(j.method, 'LZX')
           WHEN 'LZX' THEN 4
           WHEN 'XPRESS16K' THEN 3
           WHEN 'XPRESS8K' THEN 2
           WHEN 'XPRESS4K' THEN 1
           ELSE 4
       END)
           WHEN 4 THEN 'LZX'
           WHEN 3 THEN 'XPRESS16K'
           WHEN 2 THEN 'XPRESS8K'
           WHEN 1 THEN 'XPRESS4K'
           ELSE 'LZX'
       END,
       max(e.at)
FROM events e
JOIN jobs j ON j.id = e.job
WHERE e.state = 'skipped'
  AND e.fid IS NOT NULL
  AND e.fid != ''
  AND j.action = 'Kompresi'
  AND j.game IN (SELECT id FROM games)
GROUP BY j.game, e.fid;
UPDATE game_cache
SET candidates_count = max(0, candidates_count - (
        SELECT count(*) FROM wof_skipped ws WHERE ws.game = game_cache.game
    )),
    update_changed = max(0, update_changed - (
        SELECT count(*) FROM wof_skipped ws WHERE ws.game = game_cache.game
    ))
WHERE game IN (SELECT DISTINCT game FROM wof_skipped);
PRAGMA user_version=4;";

const V5_SCHEMA_SQL: &str = "
ALTER TABLE game_cache ADD COLUMN app_id TEXT;
ALTER TABLE game_cache ADD COLUMN launch_exe TEXT;
ALTER TABLE game_cache ADD COLUMN icon_exe TEXT;
CREATE TABLE IF NOT EXISTS icon_cache(
    game TEXT PRIMARY KEY REFERENCES games(id) ON DELETE CASCADE,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    rgba BLOB NOT NULL,
    updated_at INTEGER NOT NULL
);
PRAGMA user_version=5;";

const V6_SCHEMA_SQL: &str = "
CREATE TABLE games_v6(
    id TEXT PRIMARY KEY,
    root BLOB NOT NULL,
    title TEXT NOT NULL,
    aliases TEXT NOT NULL,
    build TEXT,
    baseline_build TEXT,
    generation INTEGER NOT NULL DEFAULT 0,
    scanned INTEGER,
    status TEXT NOT NULL
);
INSERT INTO games_v6(id,root,title,aliases,build,baseline_build,generation,scanned,status)
    SELECT id,root,title,aliases,build,baseline_build,generation,scanned,status FROM games;
DROP TABLE games;
ALTER TABLE games_v6 RENAME TO games;
CREATE INDEX IF NOT EXISTS games_root ON games(root);
CREATE INDEX IF NOT EXISTS jobs_game_id ON jobs(game, id DESC);
CREATE INDEX IF NOT EXISTS files_game_rel ON files(game, rel);
CREATE INDEX IF NOT EXISTS jobs_drive_date ON jobs(drive_label, ended, started);
CREATE INDEX IF NOT EXISTS events_job_state ON events(job, state);
PRAGMA user_version=6;";

const DB_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(5000);

fn configure_connection(db: &Connection) -> rusqlite::Result<()> {
    db.busy_timeout(DB_BUSY_TIMEOUT)?;
    db.execute_batch("PRAGMA foreign_keys=ON")?;
    let _ = db.execute_batch("PRAGMA journal_mode=WAL;");
    let _ = db.execute_batch("PRAGMA synchronous=NORMAL;");
    Ok(())
}

pub fn migrate(db: &mut Connection) -> rusqlite::Result<()> {
    configure_connection(db)?;
    let initial_ver = db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    if initial_ver == 6 {
        return Ok(());
    }
    if !(0..=5).contains(&initial_ver) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    // Rebuilding `games` (v6) to drop the UNIQUE constraint on `root` requires
    // disabling foreign_keys outside the transaction per SQLite ALTER TABLE protocol.
    db.execute_batch("PRAGMA foreign_keys=OFF")?;
    let res = (|| -> rusqlite::Result<()> {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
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
                     );",
                )?;
                tx.execute_batch(V3_SCHEMA_SQL)?;
                tx.execute_batch(V4_SCHEMA_SQL)?;
                tx.execute_batch(V5_SCHEMA_SQL)?;
                tx.execute_batch(V6_SCHEMA_SQL)?;
                crate::applog::ok(
                    crate::applog::Category::Storage,
                    Some("SQLite"),
                    "Basis data baru dibuat (skema v6, mode WAL)",
                    None,
                );
            }
            1 => {
                tx.execute_batch(
                    "CREATE TABLE IF NOT EXISTS ds_evidence(
                        game TEXT PRIMARY KEY REFERENCES games(id),
                        generation INTEGER NOT NULL,
                        complete INTEGER NOT NULL,
                        checked_at INTEGER NOT NULL,
                        files_json TEXT NOT NULL
                     );",
                )?;
                tx.execute_batch(V3_SCHEMA_SQL)?;
                tx.execute_batch(V4_SCHEMA_SQL)?;
                tx.execute_batch(V5_SCHEMA_SQL)?;
                tx.execute_batch(V6_SCHEMA_SQL)?;
                crate::applog::ok(
                    crate::applog::Category::Storage,
                    Some("SQLite"),
                    "Migrasi skema basis data v1 → v6 selesai",
                    None,
                );
            }
            2 => {
                tx.execute_batch(V3_SCHEMA_SQL)?;
                tx.execute_batch(V4_SCHEMA_SQL)?;
                tx.execute_batch(V5_SCHEMA_SQL)?;
                tx.execute_batch(V6_SCHEMA_SQL)?;
                crate::applog::ok(
                    crate::applog::Category::Storage,
                    Some("SQLite"),
                    "Migrasi skema basis data v2 → v6 selesai",
                    None,
                );
            }
            3 => {
                tx.execute_batch(V4_SCHEMA_SQL)?;
                tx.execute_batch(V5_SCHEMA_SQL)?;
                tx.execute_batch(V6_SCHEMA_SQL)?;
                crate::applog::ok(
                    crate::applog::Category::Storage,
                    Some("SQLite"),
                    "Migrasi skema basis data v3 → v6 selesai",
                    None,
                );
            }
            4 => {
                tx.execute_batch(V5_SCHEMA_SQL)?;
                tx.execute_batch(V6_SCHEMA_SQL)?;
                crate::applog::ok(
                    crate::applog::Category::Storage,
                    Some("SQLite"),
                    "Migrasi skema basis data v4 → v6 selesai",
                    None,
                );
            }
            5 => {
                tx.execute_batch(V6_SCHEMA_SQL)?;
                crate::applog::ok(
                    crate::applog::Category::Storage,
                    Some("SQLite"),
                    "Migrasi skema basis data v5 → v6 selesai (index performa + reinstall-safe root)",
                    None,
                );
            }
            6 => (),
            _ => return Err(rusqlite::Error::InvalidQuery),
        }
        tx.commit()
    })();
    let _ = db.execute_batch("PRAGMA foreign_keys=ON");
    res
}

pub fn recent_game_jobs(db: &Connection, game_id: &str, limit: usize) -> Vec<String> {
    let en = crate::metrics::is_english();
    let Ok(mut stmt) = db.prepare_cached(
        "SELECT datetime(started,'unixepoch','localtime'), action, coalesce(method,''), state
         FROM jobs WHERE game=? ORDER BY id DESC LIMIT ?",
    ) else {
        return Vec::new();
    };
    stmt.query_map(rusqlite::params![game_id, limit as i64], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })
    .ok()
    .map(|rows| {
        rows.flatten()
            .map(|(ts, act, method, st)| {
                let a = loc_job_action(&act, en);
                let s = loc_job_state(&st, en);
                if method.is_empty() {
                    format!("{ts} · {a} · {s}")
                } else {
                    format!("{ts} · {a} {method} · {s}")
                }
            })
            .collect()
    })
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
    assert_eq!(ver, 6);
    for tbl in [
        "games",
        "files",
        "jobs",
        "events",
        "settings",
        "samples",
        "ds_evidence",
        "wof_cache",
        "game_cache",
        "wof_skipped",
        "icon_cache",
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
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM samples WHERE game LIKE '\\\\?\\%'
         AND game NOT IN (SELECT game FROM jobs)
         AND game NOT IN (SELECT game FROM files)",
        [],
    )?;
    tx.execute(
        "DELETE FROM ds_evidence WHERE game LIKE '\\\\?\\%'
         AND game NOT IN (SELECT game FROM jobs)
         AND game NOT IN (SELECT game FROM files)",
        [],
    )?;
    let removed = tx.execute(
        "DELETE FROM games WHERE id LIKE '\\\\?\\%'
         AND id NOT IN (SELECT game FROM jobs)
         AND id NOT IN (SELECT game FROM files)",
        [],
    )?;
    tx.commit()?;
    Ok(removed)
}

/// Remove stale `games` rows whose folders still exist on an online drive (not offline drives)
/// but are no longer discovered as games (e.g. non-game apps filtered out after detector hardening).
/// Strictly preserves every row that has compression `jobs` or tracked `files`.
pub fn prune_stale_undiscovered_games(
    db: &mut Connection,
    active_ids: &std::collections::HashSet<String>,
) -> rusqlite::Result<usize> {
    use std::os::windows::ffi::OsStringExt;
    let candidates: Vec<(String, Vec<u8>)> = {
        let mut stmt = db.prepare(
            "SELECT id, root FROM games
             WHERE status='local'
               AND id NOT IN (SELECT game FROM jobs)
               AND id NOT IN (SELECT game FROM files)",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        rows.flatten().collect()
    };
    let mut to_remove = Vec::new();
    for (id, root_bytes) in candidates {
        if active_ids.contains(&id) || !root_bytes.len().is_multiple_of(2) {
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
            to_remove.push(id);
        }
    }
    if to_remove.is_empty() {
        return Ok(0);
    }
    let tx = db.transaction()?;
    for id in &to_remove {
        tx.execute("DELETE FROM samples WHERE game=?", [id])?;
        tx.execute("DELETE FROM ds_evidence WHERE game=?", [id])?;
        tx.execute("DELETE FROM games WHERE id=?", [id])?;
    }
    tx.commit()?;
    Ok(to_remove.len())
}

/// Load all cached WOF file probe results keyed by `game_id -> fid` in ONE SQLite scan
/// before parallel directory walks begin (zero DB contention during walk).
pub fn load_all_wof_cache(db: &Connection) -> HashMap<String, HashMap<i64, WofCacheEntry>> {
    let mut out: HashMap<String, HashMap<i64, WofCacheEntry>> = HashMap::new();
    let Ok(mut stmt) =
        db.prepare("SELECT game, fid, logical, mtime, ctime, method, allocated FROM wof_cache")
    else {
        return out;
    };
    let Ok(mut rows) = stmt.query([]) else {
        return out;
    };
    while let Ok(Some(r)) = rows.next() {
        let Some(game) = r.get_ref(0).ok().and_then(|v| v.as_str().ok()) else {
            continue;
        };
        let (Ok(fid), Ok(logical), Ok(mtime), Ok(ctime), Ok(allocated)) = (
            r.get::<_, i64>(1),
            r.get::<_, i64>(2),
            r.get::<_, i64>(3),
            r.get::<_, i64>(4),
            r.get::<_, i64>(6),
        ) else {
            continue;
        };
        let method = r
            .get_ref(5)
            .ok()
            .and_then(|v| v.as_str_or_null().ok().flatten())
            .and_then(|s| crate::compact::MODES.iter().copied().find(|m| *m == s));
        let entry = WofCacheEntry {
            logical: u64::try_from(logical).unwrap_or(0),
            mtime,
            ctime,
            method,
            allocated: u64::try_from(allocated).unwrap_or(0),
        };
        if let Some(map) = out.get_mut(game) {
            map.insert(fid, entry);
        } else {
            let mut map = HashMap::new();
            map.insert(fid, entry);
            out.insert(game.to_owned(), map);
        }
    }
    out
}

/// Load all known incompressible (`WOF_NOT_BENEFICIAL`) files keyed by `game_id -> (vol, file_id)`
/// in ONE SQLite scan before parallel directory walks begin (zero per-file string allocation).
pub fn load_all_wof_skipped(
    db: &Connection,
) -> HashMap<String, HashMap<(u32, i64), WofSkippedEntry>> {
    let mut out: HashMap<String, HashMap<(u32, i64), WofSkippedEntry>> = HashMap::new();
    let Ok(mut stmt) =
        db.prepare("SELECT game, fid, logical, mtime, method, recorded_at FROM wof_skipped")
    else {
        return out;
    };
    let Ok(mut rows) = stmt.query([]) else {
        return out;
    };
    while let Ok(Some(r)) = rows.next() {
        let Some(game) = r.get_ref(0).ok().and_then(|v| v.as_str().ok()) else {
            continue;
        };
        let (Ok(fid), Ok(logical), Ok(mtime), Ok(recorded_at)) = (
            r.get::<_, String>(1),
            r.get::<_, i64>(2),
            r.get::<_, i64>(3),
            r.get::<_, i64>(5),
        ) else {
            continue;
        };
        let Some(key) = parse_fid_key(&fid) else {
            continue;
        };
        let method = r
            .get_ref(4)
            .ok()
            .and_then(|v| v.as_str().ok())
            .and_then(|s| crate::compact::MODES.iter().copied().find(|m| *m == s))
            .unwrap_or("LZX");
        let entry = WofSkippedEntry {
            fid,
            logical,
            mtime,
            method,
            recorded_at,
        };
        if let Some(map) = out.get_mut(game) {
            map.insert(key, entry);
        } else {
            let mut map = HashMap::new();
            map.insert(key, entry);
            out.insert(game.to_owned(), map);
        }
    }
    out
}

/// Load known incompressible files for one game keyed by `"vol:hi:lo"` (used by `engine::prepare_with_ds`).
pub fn load_game_wof_skipped_map(
    db: &Connection,
    game_id: &str,
) -> HashMap<String, WofSkippedEntry> {
    let mut out = HashMap::new();
    let Ok(mut stmt) = db.prepare_cached(
        "SELECT fid, logical, mtime, method, recorded_at FROM wof_skipped WHERE game=?",
    ) else {
        return out;
    };
    let Ok(mut rows) = stmt.query([game_id]) else {
        return out;
    };
    while let Ok(Some(r)) = rows.next() {
        let (Ok(fid), Ok(logical), Ok(mtime), Ok(recorded_at)) = (
            r.get::<_, String>(0),
            r.get::<_, i64>(1),
            r.get::<_, i64>(2),
            r.get::<_, i64>(4),
        ) else {
            continue;
        };
        let method = r
            .get_ref(3)
            .ok()
            .and_then(|v| v.as_str().ok())
            .and_then(|s| crate::compact::MODES.iter().copied().find(|m| *m == s))
            .unwrap_or("LZX");
        out.insert(
            fid.clone(),
            WofSkippedEntry {
                fid,
                logical,
                mtime,
                method,
                recorded_at,
            },
        );
    }
    out
}

/// Load known incompressible files for one game keyed by `(vol, file_id)` (used by post-job refresh).
pub fn load_game_wof_skipped_by_fid(
    db: &Connection,
    game_id: &str,
) -> HashMap<(u32, i64), WofSkippedEntry> {
    let mut out = HashMap::new();
    let Ok(mut stmt) = db.prepare_cached(
        "SELECT fid, logical, mtime, method, recorded_at FROM wof_skipped WHERE game=?",
    ) else {
        return out;
    };
    let Ok(mut rows) = stmt.query([game_id]) else {
        return out;
    };
    while let Ok(Some(r)) = rows.next() {
        let (Ok(fid), Ok(logical), Ok(mtime), Ok(recorded_at)) = (
            r.get::<_, String>(0),
            r.get::<_, i64>(1),
            r.get::<_, i64>(2),
            r.get::<_, i64>(4),
        ) else {
            continue;
        };
        let Some(key) = parse_fid_key(&fid) else {
            continue;
        };
        let method = r
            .get_ref(3)
            .ok()
            .and_then(|v| v.as_str().ok())
            .and_then(|s| crate::compact::MODES.iter().copied().find(|m| *m == s))
            .unwrap_or("LZX");
        out.insert(
            key,
            WofSkippedEntry {
                fid,
                logical,
                mtime,
                method,
                recorded_at,
            },
        );
    }
    out
}

/// Load the last managed compression method for every game that has a baseline in one query.
pub fn load_all_last_methods(db: &Connection) -> HashMap<String, &'static str> {
    let mut out = HashMap::new();
    let Ok(mut stmt) = db.prepare(
        "SELECT game, method FROM files WHERE baseline IS NOT NULL AND method IS NOT NULL
         ORDER BY game, mtime DESC, fid ASC",
    ) else {
        return out;
    };
    let Ok(mut rows) = stmt.query([]) else {
        return out;
    };
    while let Ok(Some(r)) = rows.next() {
        let Some(game) = r.get_ref(0).ok().and_then(|v| v.as_str().ok()) else {
            continue;
        };
        if out.contains_key(game) {
            continue;
        }
        if let Some(m) = r
            .get_ref(1)
            .ok()
            .and_then(|v| v.as_str().ok())
            .and_then(|s| crate::compact::MODES.iter().copied().find(|m| *m == s))
        {
            out.insert(game.to_owned(), m);
        }
    }
    out
}

/// Persist a single file skipped due to `ERROR_COMPRESSION_NOT_BENEFICIAL`.
/// Retains any stronger method already recorded for the exact same `(logical, mtime)`.
pub fn record_wof_skipped(
    db: &Connection,
    game_id: &str,
    fid: &str,
    logical: u64,
    mtime: i64,
    method: &'static str,
) -> rusqlite::Result<()> {
    let log_i = i64::try_from(logical).unwrap_or(i64::MAX);
    let existing: Option<(i64, i64, String)> = db
        .query_row(
            "SELECT logical, mtime, method FROM wof_skipped WHERE game=? AND fid=?",
            rusqlite::params![game_id, fid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    let effective_method = match existing {
        Some((prev_log, prev_mt, ref prev_m))
            if prev_log == log_i
                && prev_mt == mtime
                && method_rank(prev_m) > method_rank(method) =>
        {
            prev_m.as_str()
        }
        _ => method,
    };
    db.execute(
        "INSERT OR REPLACE INTO wof_skipped(game,fid,logical,mtime,method,recorded_at)
         VALUES(?,?,?,?,?,unixepoch())",
        rusqlite::params![game_id, fid, log_i, mtime, effective_method],
    )?;
    Ok(())
}

fn save_game_cache(db: &Connection, g: &crate::catalog::Game) -> rusqlite::Result<()> {
    let clamp_i64 = |v: u128| i64::try_from(v).unwrap_or(i64::MAX);
    let launch_exe = g
        .launch_exe
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());
    let icon_exe = g
        .icon_exe
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());
    let mut stmt = db.prepare_cached(
        "INSERT INTO game_cache(
            game, size_bytes, allocated_bytes, saved_bytes, wof_count, wof_logical,
            candidates_count, eligible_bytes, incomplete, block_reason, managed, restore,
            estimate_bytes, covered_bytes, update_changed, update_build_only, update_last_method,
            app_id, launch_exe, icon_exe
         ) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
         ON CONFLICT(game) DO UPDATE SET
            size_bytes=excluded.size_bytes,
            allocated_bytes=excluded.allocated_bytes,
            saved_bytes=excluded.saved_bytes,
            wof_count=excluded.wof_count,
            wof_logical=excluded.wof_logical,
            candidates_count=excluded.candidates_count,
            eligible_bytes=excluded.eligible_bytes,
            incomplete=excluded.incomplete,
            block_reason=excluded.block_reason,
            managed=excluded.managed,
            restore=excluded.restore,
            estimate_bytes=excluded.estimate_bytes,
            covered_bytes=excluded.covered_bytes,
            update_changed=excluded.update_changed,
            update_build_only=excluded.update_build_only,
            update_last_method=excluded.update_last_method,
            app_id=coalesce(excluded.app_id, game_cache.app_id),
            launch_exe=coalesce(excluded.launch_exe, game_cache.launch_exe),
            icon_exe=coalesce(excluded.icon_exe, game_cache.icon_exe)",
    )?;
    stmt.execute(rusqlite::params![
        g.id,
        clamp_i64(g.size),
        clamp_i64(g.allocated),
        clamp_i64(g.saved),
        i64::try_from(g.wof).unwrap_or(i64::MAX),
        clamp_i64(g.wof_logical),
        i64::try_from(g.candidates).unwrap_or(i64::MAX),
        clamp_i64(g.eligible),
        i64::from(g.incomplete),
        g.block_reason,
        i64::from(g.managed),
        i64::from(g.restore),
        g.estimate.map(clamp_i64),
        clamp_i64(g.covered),
        i64::try_from(g.update_info.changed_files).unwrap_or(i64::MAX),
        i64::from(g.update_info.build_only),
        g.update_info.last_method,
        g.app_id,
        launch_exe,
        icon_exe,
    ])?;
    Ok(())
}

/// Persist normalized RGBA game icons into `icon_cache` in a single WAL transaction
/// so subsequent launches render every icon immediately before scanning starts.
pub fn save_icon_cache_batch(
    db: &mut Connection,
    items: &[(String, u32, u32, Vec<u8>)],
) -> rusqlite::Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let tx = db.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO icon_cache(game, width, height, rgba, updated_at)
             SELECT ?1, ?2, ?3, ?4, unixepoch()
             WHERE EXISTS(SELECT 1 FROM games WHERE id = ?1)",
        )?;
        for (game_id, width, height, rgba) in items {
            let expected = (*width as usize)
                .checked_mul(*height as usize)
                .and_then(|n| n.checked_mul(4));
            if game_id.is_empty() || *width == 0 || *height == 0 || expected != Some(rgba.len()) {
                continue;
            }
            stmt.execute(rusqlite::params![
                game_id,
                i64::from(*width),
                i64::from(*height),
                rgba.as_slice(),
            ])?;
        }
    }
    tx.commit()
}

/// Load all persisted normalized RGBA game icons keyed by canonical path string in ONE SQLite query.
pub fn load_cached_icons(db: &Connection) -> Vec<(String, crate::icons::RawIcon)> {
    use std::os::windows::ffi::OsStringExt;
    let Ok(mut stmt) = db.prepare(
        "SELECT g.root, ic.width, ic.height, ic.rgba
         FROM icon_cache ic
         JOIN games g ON g.id = ic.game",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Vec<u8>>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, Vec<u8>>(3)?,
        ))
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows.flatten() {
        let (root_bytes, w_i, h_i, data) = row;
        if !root_bytes.len().is_multiple_of(2) {
            continue;
        }
        let Ok(width) = u32::try_from(w_i) else {
            continue;
        };
        let Ok(height) = u32::try_from(h_i) else {
            continue;
        };
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4));
        if width == 0 || height == 0 || expected != Some(data.len()) {
            continue;
        }
        let words: Vec<u16> = root_bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .collect();
        let path = PathBuf::from(std::ffi::OsString::from_wide(&words));
        out.push((
            path.to_string_lossy().into_owned(),
            crate::icons::RawIcon::Rgba {
                width,
                height,
                data,
            },
        ));
    }
    out
}

/// Persist freshly computed estimates (and unmeasurable markers) into `samples` and `game_cache`
/// in one WAL transaction so unmeasurable games are not re-sampled on every scan.
pub fn save_estimates_batch(
    db: &mut Connection,
    method: &str,
    items: &[(String, String, Option<crate::estimate::EstimateResult>)],
) -> rusqlite::Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let tx = db.transaction()?;
    let mut upd_cache =
        tx.prepare_cached("UPDATE game_cache SET estimate_bytes=?, covered_bytes=? WHERE game=?")?;
    for (game_id, fp, res_opt) in items {
        if let Some(res) = res_opt {
            crate::estimate::save_cache(&tx, game_id, fp, method, *res)?;
            let covered = i64::try_from(res.covered).unwrap_or(i64::MAX);
            let est = i64::try_from(res.potential).unwrap_or(i64::MAX);
            let _ = upd_cache.execute(rusqlite::params![est, covered, game_id]);
        } else {
            crate::estimate::save_unmeasurable(&tx, game_id, fp, method)?;
        }
    }
    drop(upd_cache);
    tx.commit()
}

/// Persist all scanned games, game summary cache, incremental WOF cache deltas,
/// DirectStorage evidence, and local-change alert deduplication in a single WAL transaction.
pub fn save_scan_batch(
    db: &mut Connection,
    games: &[crate::catalog::Game],
    wof_deltas: &[(String, WofCacheDelta)],
    skipped_deltas: &[(String, WofSkippedDelta)],
    generation: i64,
    alert_opt_in: bool,
) -> Result<Option<String>> {
    let tx = db.transaction()?;
    let mut alert_title: Option<String> = None;
    for g in games {
        save_game(&tx, g, generation)?;
        if !g.offline {
            save_game_cache(&tx, g)?;
        }
        crate::direct_storage::save_evidence(&tx, &g.id, generation, !g.incomplete, &g.hints)?;
        if alert_title.is_none() && g.update_info.has_candidates() {
            let fp = crate::estimate::fingerprint(&g.candidate_list);
            if crate::updates::should_alert_change(&tx, alert_opt_in, &g.id, &fp).unwrap_or(false) {
                alert_title = Some(g.title.clone());
            }
        }
    }
    if !wof_deltas.is_empty() {
        let mut upsert_stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO wof_cache(game,fid,logical,mtime,ctime,method,allocated)
             VALUES(?,?,?,?,?,?,?)",
        )?;
        let mut del_stmt = tx.prepare_cached("DELETE FROM wof_cache WHERE game=? AND fid=?")?;
        for (game_id, delta) in wof_deltas {
            for &(fid, entry) in &delta.upserts {
                upsert_stmt.execute(rusqlite::params![
                    game_id,
                    fid,
                    i64::try_from(entry.logical).unwrap_or(i64::MAX),
                    entry.mtime,
                    entry.ctime,
                    entry.method,
                    i64::try_from(entry.allocated).unwrap_or(i64::MAX),
                ])?;
            }
            for &fid in &delta.stale_fids {
                del_stmt.execute(rusqlite::params![game_id, fid])?;
            }
        }
    }
    if !skipped_deltas.is_empty() {
        let mut up_skip = tx.prepare_cached(
            "INSERT OR REPLACE INTO wof_skipped(game,fid,logical,mtime,method,recorded_at)
             VALUES(?,?,?,?,?,?)",
        )?;
        let mut del_skip = tx.prepare_cached("DELETE FROM wof_skipped WHERE game=? AND fid=?")?;
        for (game_id, delta) in skipped_deltas {
            for entry in &delta.upserts {
                up_skip.execute(rusqlite::params![
                    game_id,
                    entry.fid,
                    entry.logical,
                    entry.mtime,
                    entry.method,
                    entry.recorded_at,
                ])?;
            }
            for fid in &delta.stale_fids {
                del_skip.execute(rusqlite::params![game_id, fid])?;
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
    let status = if g.offline { "offline" } else { "local" };
    // If a game was reinstalled at the same path with a new NTFS FileId, retire any older row
    // occupying that root so historical jobs remain intact without duplicating the Library entry.
    if !g.offline {
        let mut retire_stmt =
            db.prepare_cached("UPDATE games SET status='replaced' WHERE root=? AND id!=?")?;
        retire_stmt.execute(rusqlite::params![&root, &g.id])?;
    }
    let mut upsert_stmt = db.prepare_cached(
        "INSERT INTO games(id,root,title,aliases,build,generation,scanned,status) VALUES(?,?,?,?,?,?,unixepoch(),?)
         ON CONFLICT(id) DO UPDATE SET root=excluded.root, title=excluded.title, aliases=excluded.aliases,
         build=coalesce(excluded.build,games.build), generation=excluded.generation, scanned=excluded.scanned, status=excluded.status",
    )?;
    upsert_stmt.execute(rusqlite::params![
        g.id, root, g.title, aliases, g.build, generation, status
    ])?;
    Ok(())
}

pub fn cached_offline_games(
    db: &Connection,
    active_ids: &std::collections::HashSet<String>,
) -> Vec<crate::catalog::Game> {
    use std::os::windows::ffi::OsStringExt;
    let Ok(mut stmt) =
        db.prepare("SELECT id, root, title, aliases, build FROM games WHERE status != 'replaced'")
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
        ))
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows.flatten() {
        let (id, root_bytes, title, aliases_json, build) = row;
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
            block_reason: Some(
                if crate::metrics::is_english() {
                    "Offline drive or folder unreachable"
                } else {
                    "Drive offline atau folder tidak terjangkau"
                }
                .into(),
            ),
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
            "SELECT coalesce(strftime('%H.%M', max(scanned), 'unixepoch', 'localtime'), '') FROM games WHERE status != 'replaced'",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();

    // Load top-3 recent jobs for ALL games in a single window query (eliminates N+1 queries).
    let en = crate::metrics::is_english();
    let mut recent_by_game: HashMap<String, Vec<String>> = HashMap::new();
    if let Ok(mut jstmt) = db.prepare(
        "SELECT game, ts, action, method, state FROM (
            SELECT game,
                   datetime(started,'unixepoch','localtime') AS ts,
                   action,
                   coalesce(method,'') AS method,
                   state,
                   ROW_NUMBER() OVER (PARTITION BY game ORDER BY id DESC) AS rn
            FROM jobs
         ) WHERE rn <= 3 ORDER BY game, rn ASC",
    ) && let Ok(jrows) = jstmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    }) {
        for (gid, ts, act, method, st) in jrows.flatten() {
            let a = loc_job_action(&act, en);
            let s = loc_job_state(&st, en);
            let line = if method.is_empty() {
                format!("{ts} · {a} · {s}")
            } else {
                format!("{ts} · {a} {method} · {s}")
            };
            recent_by_game.entry(gid).or_default().push(line);
        }
    }

    let Ok(mut stmt) = db.prepare(
        "SELECT g.id, g.root, g.title, g.aliases, g.build, g.status,
                coalesce(c.size_bytes, 0), coalesce(c.allocated_bytes, 0), coalesce(c.saved_bytes, 0),
                coalesce(c.wof_count, 0), coalesce(c.wof_logical, 0),
                coalesce(c.candidates_count, 0), coalesce(c.eligible_bytes, 0),
                coalesce(c.incomplete, 0), c.block_reason,
                coalesce(c.managed, 0), coalesce(c.restore, 0),
                c.estimate_bytes, coalesce(c.covered_bytes, 0),
                coalesce(c.update_changed, 0), coalesce(c.update_build_only, 0), c.update_last_method,
                c.app_id, c.launch_exe, c.icon_exe,
                d.complete, d.checked_at, d.files_json
         FROM games g
         LEFT JOIN game_cache c ON c.game = g.id
         LEFT JOIN ds_evidence d ON d.game = g.id
         WHERE g.status != 'replaced'
         ORDER BY coalesce(c.size_bytes, 0) DESC, g.title COLLATE NOCASE",
    ) else {
        return (Vec::new(), stamp);
    };
    let Ok(mut rows) = stmt.query([]) else {
        return (Vec::new(), stamp);
    };
    let mut out = Vec::new();
    while let Ok(Some(r)) = rows.next() {
        let Ok(id) = r.get::<_, String>(0) else {
            continue;
        };
        let Ok(root_bytes) = r.get::<_, Vec<u8>>(1) else {
            continue;
        };
        if !root_bytes.len().is_multiple_of(2) {
            continue;
        }
        let Ok(title) = r.get::<_, String>(2) else {
            continue;
        };
        let aliases_json: String = r.get(3).unwrap_or_default();
        let build: Option<String> = r.get(4).unwrap_or(None);
        let status: String = r.get(5).unwrap_or_default();
        let size_bytes: i64 = r.get(6).unwrap_or(0);
        let allocated_bytes: i64 = r.get(7).unwrap_or(0);
        let saved_bytes: i64 = r.get(8).unwrap_or(0);
        let wof_count: i64 = r.get(9).unwrap_or(0);
        let wof_logical: i64 = r.get(10).unwrap_or(0);
        let candidates_count: i64 = r.get(11).unwrap_or(0);
        let eligible_bytes: i64 = r.get(12).unwrap_or(0);
        let incomplete: i64 = r.get(13).unwrap_or(0);
        let cached_block_reason: Option<String> = r.get(14).unwrap_or(None);
        let managed: i64 = r.get(15).unwrap_or(0);
        let restore: i64 = r.get(16).unwrap_or(0);
        let estimate_bytes: Option<i64> = r.get(17).unwrap_or(None);
        let covered_bytes: i64 = r.get(18).unwrap_or(0);
        let update_changed: i64 = r.get(19).unwrap_or(0);
        let update_build_only: i64 = r.get(20).unwrap_or(0);
        let update_last_method: Option<String> = r.get(21).unwrap_or(None);
        let app_id: Option<String> = r.get(22).unwrap_or(None);
        let launch_exe: Option<String> = r.get(23).unwrap_or(None);
        let icon_exe: Option<String> = r.get(24).unwrap_or(None);
        let ds_complete: Option<i64> = r.get(25).unwrap_or(None);
        let ds_checked_at: Option<i64> = r.get(26).unwrap_or(None);
        let ds_files_json: Option<String> = r.get(27).unwrap_or(None);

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
        let block_reason = if offline {
            Some(
                if en {
                    "Offline drive or folder unreachable"
                } else {
                    "Drive offline atau folder tidak terjangkau"
                }
                .into(),
            )
        } else {
            cached_block_reason
        };
        let mut g = crate::catalog::Game {
            id: id.clone(),
            title,
            platform,
            aliases,
            app_id: app_id.filter(|s| !s.is_empty()),
            build,
            drive,
            size: u128::try_from(size_bytes).unwrap_or(0),
            allocated: u128::try_from(allocated_bytes).unwrap_or(0),
            saved: u128::try_from(saved_bytes).unwrap_or(0),
            wof: usize::try_from(wof_count).unwrap_or(0),
            wof_logical: u128::try_from(wof_logical).unwrap_or(0),
            candidates: usize::try_from(candidates_count).unwrap_or(0),
            eligible: u128::try_from(eligible_bytes).unwrap_or(0),
            incomplete: incomplete != 0,
            block_reason,
            managed: managed != 0,
            restore: restore != 0,
            estimate: estimate_bytes.and_then(|v| u128::try_from(v).ok()),
            covered: u128::try_from(covered_bytes).unwrap_or(0),
            update_info: crate::updates::UpdateInfo {
                changed_files: usize::try_from(update_changed).unwrap_or(0),
                old_build: None,
                new_build: None,
                last_method: update_last_method,
                build_only: update_build_only != 0,
            },
            offline,
            path,
            launch_exe: launch_exe.filter(|s| !s.is_empty()).map(PathBuf::from),
            icon_exe: icon_exe.filter(|s| !s.is_empty()).map(PathBuf::from),
            ..Default::default()
        };
        if let (Some(comp), Some(checked), Some(json)) = (ds_complete, ds_checked_at, ds_files_json)
        {
            let files: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
            g.hints = files.clone();
            g.ds = crate::direct_storage::classify(files, None, comp != 0, Some(checked));
        }
        g.recent_jobs = recent_by_game.remove(&id).unwrap_or_default();
        out.push(g);
    }
    (out, stamp)
}

#[test]
fn b01_v3_caches() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let g = crate::catalog::Game {
        id: "100:0:1".into(),
        title: "CachedTitle".into(),
        platform: "Steam".into(),
        aliases: vec!["Steam".into()],
        drive: "C:".into(),
        size: 10_000_000,
        allocated: 6_000_000,
        saved: 4_000_000,
        wof: 12,
        wof_logical: 8_000_000,
        candidates: 3,
        eligible: 2_000_000,
        estimate: Some(900_000),
        covered: 2_000_000,
        managed: true,
        restore: true,
        path: dir.path().to_owned(),
        ..Default::default()
    };
    let delta = WofCacheDelta {
        upserts: vec![(
            42,
            WofCacheEntry {
                logical: 1_048_576,
                mtime: 100,
                ctime: 200,
                method: Some("XPRESS8K"),
                allocated: 512_000,
            },
        )],
        stale_fids: vec![],
    };
    save_scan_batch(&mut db, &[g], &[("100:0:1".into(), delta)], &[], 1, false).unwrap();

    let all_wof = load_all_wof_cache(&db);
    let entry = all_wof["100:0:1"][&42];
    assert_eq!(entry.method, Some("XPRESS8K"));
    assert_eq!(entry.allocated, 512_000);
    assert_eq!(entry.ctime, 200);

    let (snap, _) = load_cached_snapshot(&db);
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].size, 10_000_000);
    assert_eq!(snap[0].saved, 4_000_000);
    assert_eq!(snap[0].estimate, Some(900_000));
    assert_eq!(snap[0].wof, 12);
    assert!(snap[0].managed && snap[0].restore);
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
    if stale.is_empty() {
        return Ok(0);
    }
    let mut updates: Vec<(i64, String, String)> = Vec::with_capacity(stale.len());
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
                .prepare_cached(
                    "SELECT detail FROM events WHERE job=? AND state='started' ORDER BY id DESC LIMIT 1",
                )?
                .query_row([job_id], |r| r.get(0))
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
        updates.push((job_id, action, reason));
    }
    let tx = db.unchecked_transaction()?;
    let mut upd_stmt = tx.prepare_cached(
        "UPDATE jobs SET state='Terputus', ended=unixepoch(), reason=coalesce(reason,?) WHERE id=?",
    )?;
    let mut count = 0usize;
    for (job_id, _, reason) in &updates {
        count += upd_stmt.execute(rusqlite::params![reason, job_id])?;
    }
    drop(upd_stmt);
    tx.commit()?;
    for (job_id, action, reason) in updates {
        crate::applog::warn(
            crate::applog::Category::Storage,
            Some("JOB_RECOVERED"),
            Some(&format!("Job #{job_id}")),
            format!("Pekerjaan {action} yang terputus dipulihkan menjadi status Terputus"),
            Some(reason),
        );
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

pub fn reset_preferences(db: &Connection) -> rusqlite::Result<()> {
    db.execute("DELETE FROM settings", [])?;
    Ok(())
}

pub fn get_setting(db: &Connection, key: &str) -> Option<String> {
    db.query_row("SELECT value FROM settings WHERE key=?", [key], |r| {
        r.get::<_, String>(0)
    })
    .ok()
}

pub fn set_setting(db: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES(?,?)",
        (key, value),
    )?;
    Ok(())
}

pub fn bool_setting(db: &Connection, key: &str, default: bool) -> bool {
    match get_setting(db, key).as_deref() {
        Some("1") | Some("true") => true,
        Some("0") | Some("false") => false,
        _ => default,
    }
}

#[cfg(test)]
pub fn set_bool_setting(db: &Connection, key: &str, value: bool) -> rusqlite::Result<()> {
    set_setting(db, key, if value { "1" } else { "0" })
}

pub fn path_list_setting(db: &Connection, key: &str) -> Vec<PathBuf> {
    get_setting(db, key)
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .map(|v| v.into_iter().map(PathBuf::from).collect())
        .unwrap_or_default()
}

pub fn save_path_list_setting(
    db: &Connection,
    key: &str,
    paths: &[PathBuf],
) -> rusqlite::Result<()> {
    let list: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let json = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
    set_setting(db, key, &json)
}

fn norm_setting_key(p: &Path) -> String {
    p.canonicalize()
        .unwrap_or_else(|_| p.to_owned())
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase()
}

pub fn custom_scan_roots(db: &Connection) -> Vec<PathBuf> {
    path_list_setting(db, "custom_scan_roots")
}

pub fn add_custom_scan_root(db: &Connection, dir: &Path) -> rusqlite::Result<Vec<PathBuf>> {
    let tx = db.unchecked_transaction()?;
    let mut list = custom_scan_roots(&tx);
    let key = norm_setting_key(dir);
    if !list.iter().any(|p| norm_setting_key(p) == key) {
        list.push(dir.to_owned());
        save_path_list_setting(&tx, "custom_scan_roots", &list)?;
    }
    tx.commit()?;
    Ok(list)
}

pub fn remove_custom_scan_root(db: &Connection, dir: &Path) -> rusqlite::Result<Vec<PathBuf>> {
    let tx = db.unchecked_transaction()?;
    let key = norm_setting_key(dir);
    let mut list = custom_scan_roots(&tx);
    list.retain(|p| norm_setting_key(p) != key);
    save_path_list_setting(&tx, "custom_scan_roots", &list)?;
    tx.commit()?;
    Ok(list)
}

pub fn forced_games(db: &Connection) -> std::collections::HashSet<String> {
    path_list_setting(db, "forced_games")
        .into_iter()
        .map(|p| norm_setting_key(&p))
        .collect()
}

pub fn add_forced_game(db: &Connection, dir: &Path) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    let mut list = path_list_setting(&tx, "forced_games");
    let key = norm_setting_key(dir);
    if !list.iter().any(|p| norm_setting_key(p) == key) {
        list.push(dir.to_owned());
        save_path_list_setting(&tx, "forced_games", &list)?;
    }
    // Remove from ignored if previously ignored
    let mut ign = path_list_setting(&tx, "ignored_folders");
    let prev_len = ign.len();
    ign.retain(|p| norm_setting_key(p) != key);
    if ign.len() != prev_len {
        save_path_list_setting(&tx, "ignored_folders", &ign)?;
    }
    tx.commit()?;
    Ok(())
}

pub fn ignored_folders(db: &Connection) -> std::collections::HashSet<String> {
    path_list_setting(db, "ignored_folders")
        .into_iter()
        .map(|p| norm_setting_key(&p))
        .collect()
}

pub fn add_ignored_folder(db: &Connection, dir: &Path) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    let mut list = path_list_setting(&tx, "ignored_folders");
    let key = norm_setting_key(dir);
    if !list.iter().any(|p| norm_setting_key(p) == key) {
        list.push(dir.to_owned());
        save_path_list_setting(&tx, "ignored_folders", &list)?;
    }
    let mut forced = path_list_setting(&tx, "forced_games");
    let prev_len = forced.len();
    forced.retain(|p| norm_setting_key(p) != key);
    if forced.len() != prev_len {
        save_path_list_setting(&tx, "forced_games", &forced)?;
    }
    tx.commit()?;
    Ok(())
}

#[test]
fn v3_to_v4_backfills_wof_skipped() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS ds_evidence(
            game TEXT PRIMARY KEY REFERENCES games(id),
            generation INTEGER NOT NULL,
            complete INTEGER NOT NULL,
            checked_at INTEGER NOT NULL,
            files_json TEXT NOT NULL
         );",
    )
    .unwrap();
    db.execute_batch(V3_SCHEMA_SQL).unwrap();
    db.execute_batch(
        "INSERT INTO games(id,root,title,aliases,status) VALUES('g1',x'0100','Alpha','[]','local');
         INSERT INTO game_cache(game,candidates_count,update_changed,managed) VALUES('g1',2,2,1);
         INSERT INTO jobs(id,game,batch,action,method,state,started)
         VALUES(1,'g1','single','Kompresi','XPRESS8K','Selesai',1700000000),
               (2,'g1','single','Kompresi','LZX','Selesai',1700000500);
         INSERT INTO events(job,at,fid,state,detail)
         VALUES(1,1700000010,'42:0:9','skipped','dense1.pak'),
               (2,1700000510,'42:0:9','skipped','dense1.pak'),
               (2,1700000520,'42:0:10','skipped','dense2.pak');",
    )
    .unwrap();

    migrate(&mut db).unwrap();
    let ver: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ver, 6);

    let all = load_all_wof_skipped(&db);
    let gmap = &all["g1"];
    assert_eq!(gmap.len(), 2);
    let e9 = &gmap[&(42, 9)];
    assert_eq!(e9.method, "LZX");
    assert!(e9.is_legacy());
    assert_eq!(e9.recorded_at, 1700000510);
    // Filetime corresponding to unix 1700000000 (before recorded_at) -> matches
    let ft_before = (1700000000i64 + 11_644_473_600) * 10_000_000;
    let ft_after = (1700000900i64 + 11_644_473_600) * 10_000_000;
    assert!(e9.matches_file(123456, ft_before, "LZX"));
    assert!(e9.matches_file(123456, ft_before, "XPRESS8K"));
    assert!(!e9.matches_file(123456, ft_after, "LZX"));

    // Exact entry checks (logical, mtime, method_rank)
    record_wof_skipped(&db, "g1", "42:0:11", 500_000, ft_before, "XPRESS4K").unwrap();
    let map = load_game_wof_skipped_map(&db, "g1");
    let e11 = &map["42:0:11"];
    assert!(!e11.is_legacy());
    assert!(e11.matches_file(500_000, ft_before, "XPRESS4K"));
    assert!(!e11.matches_file(500_000, ft_before, "LZX"));
    assert!(!e11.matches_file(500_001, ft_before, "XPRESS4K"));
    assert!(!e11.matches_file(500_000, ft_after, "XPRESS4K"));

    // game_cache counts were reconciled immediately on v3->v4 migration
    let (cand, upd): (i64, i64) = db
        .query_row(
            "SELECT candidates_count, update_changed FROM game_cache WHERE game='g1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((cand, upd), (0, 0));
}

#[test]
fn prune_stale_undiscovered_games_removes_unowned_non_games() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let app_dir = dir.path().join("Antigravity");
    let keep_dir = dir.path().join("RealGame");
    let offline_dir = dir.path().join("OfflineDriveGame");
    std::fs::create_dir_all(&app_dir).unwrap();
    std::fs::create_dir_all(&keep_dir).unwrap();
    // offline_dir intentionally does NOT exist on disk

    let mk = |id: &str, title: &str, p: PathBuf| crate::catalog::Game {
        id: id.into(),
        title: title.into(),
        aliases: vec!["Non-Launcher".into()],
        path: p,
        ..Default::default()
    };
    save_scan_batch(
        &mut db,
        &[
            mk("g_app", "Antigravity", app_dir),
            mk("g_keep", "RealGame", keep_dir),
            mk("g_off", "OfflineGame", offline_dir),
        ],
        &[],
        &[],
        1,
        false,
    )
    .unwrap();

    let mut active = std::collections::HashSet::new();
    active.insert("g_keep".to_owned());
    let removed = prune_stale_undiscovered_games(&mut db, &active).unwrap();
    assert_eq!(removed, 1);

    let left: Vec<String> = {
        let mut s = db.prepare("SELECT id FROM games ORDER BY id").unwrap();
        s.query_map([], |r| r.get(0)).unwrap().flatten().collect()
    };
    assert_eq!(left, vec!["g_keep", "g_off"]);
}

#[test]
fn custom_roots_and_overrides_in_v3_settings() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db).unwrap();
    let ver: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ver, 6);
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("KoleksiA");
    let b = tmp.path().join("GameB");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    add_custom_scan_root(&db, &a).unwrap();
    add_custom_scan_root(&db, &a).unwrap();
    assert_eq!(custom_scan_roots(&db).len(), 1);
    add_forced_game(&db, &b).unwrap();
    assert!(forced_games(&db).contains(&norm_setting_key(&b)));
    add_ignored_folder(&db, &b).unwrap();
    assert!(!forced_games(&db).contains(&norm_setting_key(&b)));
    assert!(ignored_folders(&db).contains(&norm_setting_key(&b)));
    remove_custom_scan_root(&db, &a).unwrap();
    assert!(custom_scan_roots(&db).is_empty());
    assert!(bool_setting(&db, "skip_precompressed_media", true));
    set_bool_setting(&db, "skip_precompressed_media", false).unwrap();
    assert!(!bool_setting(&db, "skip_precompressed_media", true));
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

#[test]
fn v4_to_v5_icon_cache_and_metadata_roundtrip() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS ds_evidence(
            game TEXT PRIMARY KEY REFERENCES games(id),
            generation INTEGER NOT NULL,
            complete INTEGER NOT NULL,
            checked_at INTEGER NOT NULL,
            files_json TEXT NOT NULL
         );",
    )
    .unwrap();
    db.execute_batch(V3_SCHEMA_SQL).unwrap();
    db.execute_batch(V4_SCHEMA_SQL).unwrap();

    migrate(&mut db).unwrap();
    let ver: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ver, 6);

    let dir = tempfile::tempdir().unwrap();
    let game_dir = dir.path().join("Moonlighter");
    std::fs::create_dir_all(&game_dir).unwrap();
    let exe = game_dir.join("Moonlighter.exe");
    let g = crate::catalog::Game {
        id: "200:0:9".into(),
        title: "Moonlighter".into(),
        platform: "Steam".into(),
        aliases: vec!["Steam".into()],
        app_id: Some("606150".into()),
        launch_exe: Some(exe.clone()),
        icon_exe: Some(exe.clone()),
        drive: "D:".into(),
        path: game_dir.clone(),
        ..Default::default()
    };
    save_scan_batch(&mut db, &[g], &[], &[], 1, false).unwrap();

    let (snap, _) = load_cached_snapshot(&db);
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].app_id.as_deref(), Some("606150"));
    assert_eq!(snap[0].launch_exe.as_deref(), Some(exe.as_path()));
    assert_eq!(snap[0].icon_exe.as_deref(), Some(exe.as_path()));

    let pixels = vec![0xABu8; 4 * 4 * 4];
    save_icon_cache_batch(
        &mut db,
        &[
            ("200:0:9".into(), 4, 4, pixels.clone()),
            ("missing_id".into(), 4, 4, pixels.clone()),
        ],
    )
    .unwrap();

    let loaded = load_cached_icons(&db);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].0, game_dir.to_string_lossy());
    match &loaded[0].1 {
        crate::icons::RawIcon::Rgba {
            width,
            height,
            data,
        } => {
            assert_eq!((*width, *height), (4, 4));
            assert_eq!(data, &pixels);
        }
        crate::icons::RawIcon::File(_) => panic!("expected cached RGBA icon"),
    }

    // Deleting the game row (after ds_evidence) cascades cleanly to icon_cache
    db.execute("DELETE FROM ds_evidence WHERE game='200:0:9'", [])
        .unwrap();
    db.execute("DELETE FROM games WHERE id='200:0:9'", [])
        .unwrap();
    assert!(load_cached_icons(&db).is_empty());
}

pub fn load(add: Option<&Path>) -> Result<Vec<PathBuf>> {
    folders(&location()?, add)
}
pub fn connect() -> Result<Connection> {
    let mut db =
        Connection::open_with_flags(location()?, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    configure_connection(&db)?;
    let ver = db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    if (0..=5).contains(&ver) {
        migrate(&mut db)?;
    } else if ver != 6 {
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
    let tx = db.unchecked_transaction()?;
    let prev: Option<String> = tx
        .query_row(
            "SELECT value FROM settings WHERE key='portable_machine'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let same = match prev {
        Some(old) if old != current_id => {
            tx.execute(
                "DELETE FROM settings WHERE key LIKE 'schedule_%' OR key='first_tray_hint'",
                [],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO settings(key,value) VALUES('portable_machine',?)",
                [current_id],
            )?;
            false
        }
        None => {
            tx.execute(
                "INSERT OR REPLACE INTO settings(key,value) VALUES('portable_machine',?)",
                [current_id],
            )?;
            true
        }
        Some(_) => true,
    };
    tx.commit()?;
    Ok(same)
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

pub fn logs_dir() -> Result<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let base = if is_portable() {
        exe_dir.ok_or("Direktori aplikasi tidak ditemukan")?
    } else {
        local
            .ok_or("LOCALAPPDATA tidak ditemukan")?
            .join("GameSqueeze")
    };
    let dir = base.join("logs");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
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
        if !b.len().is_multiple_of(2) {
            continue;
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
    migrate(&mut db).map_err(|e| match e {
        rusqlite::Error::InvalidQuery => "Versi basis data tidak didukung".to_owned(),
        other => format!("Gagal membuka basis data: {other}"),
    })?;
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

fn loc_job_action(action: &str, en: bool) -> &str {
    if !en {
        return action;
    }
    match action {
        "Kompresi" => "Compression",
        "Dekompresi" => "Decompression",
        other => other,
    }
}

fn loc_job_state(state: &str, en: bool) -> &str {
    if !en {
        return state;
    }
    match state {
        "Selesai" => "Completed",
        "Parsial" => "Partial",
        "Terhenti" => "Stopped",
        "Terputus" => "Interrupted",
        "Belum terverifikasi" => "Unverified",
        other => other,
    }
}

pub fn history(db: &Connection) -> Result<Vec<HistoryEntry>> {
    let en = crate::metrics::is_english();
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
        let act_lbl = loc_job_action(&action, en);
        parts.push(if method.is_empty() {
            act_lbl.to_owned()
        } else {
            format!("{act_lbl} {method}")
        });
        if let Some(s) = dur {
            parts.push(if en {
                format!("{s}s")
            } else {
                format!("{s} dtk")
            });
        }
        if let (Some(b), Some(a)) = (before, after) {
            let delta = i128::from(b) - i128::from(a);
            let lbl = if delta >= 0 {
                if en {
                    format!("Saved {}", crate::metrics::iec(delta as u128))
                } else {
                    format!("Hemat {}", crate::metrics::iec(delta as u128))
                }
            } else if en {
                format!("Grew {}", crate::metrics::iec(delta.unsigned_abs()))
            } else {
                format!("Bertambah {}", crate::metrics::iec(delta.unsigned_abs()))
            };
            parts.push(format!(
                "{} → {} ({lbl})",
                crate::metrics::iec(b.max(0) as u128),
                crate::metrics::iec(a.max(0) as u128)
            ));
        }
        let st_lbl = loc_job_state(&state, en);
        parts.push(if en {
            format!("{st_lbl} · {count} files")
        } else {
            format!("{st_lbl} · {count} file")
        });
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
    let en = crate::metrics::is_english();
    let (title, started, action, method, state, reason): (
        String,
        String,
        String,
        String,
        String,
        Option<String>,
    ) = db.query_row(
        "SELECT g.title, datetime(j.started,'unixepoch','localtime'), j.action, coalesce(j.method,''), j.state, j.reason
         FROM jobs j JOIN games g ON g.id=j.game WHERE j.id=?",
        [job_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    )?;
    let act_lbl = loc_job_action(&action, en);
    let st_lbl = loc_job_state(&state, en);
    let reason_line = match reason {
        Some(ref r) if !r.trim().is_empty() => {
            if en {
                format!("\nReason: {r}")
            } else {
                format!("\nAlasan: {r}")
            }
        }
        _ => String::new(),
    };
    let header = format!(
        "{title}\n{started} · {act_lbl}{} · {st_lbl}{reason_line}",
        if method.is_empty() {
            String::new()
        } else {
            format!(" {method}")
        }
    );
    // Aggregate accurate counts across ALL events of this job (never truncated by LIMIT 200),
    // and exclude skipped (WOF_NOT_BENEFICIAL) fids from failed_count.
    let (verified_count, skipped_count, failed_count): (usize, usize, usize) = db.query_row(
        "SELECT
            (SELECT count(DISTINCT fid) FROM events WHERE job=?1 AND state='verified' AND fid IS NOT NULL),
            (SELECT count(*) FROM events WHERE job=?1 AND state='skipped'),
            (SELECT count(DISTINCT s.fid) FROM events s
             WHERE s.job=?1 AND s.state='started' AND s.fid IS NOT NULL
               AND NOT EXISTS(
                   SELECT 1 FROM events done
                   WHERE done.job=?1 AND done.fid=s.fid AND done.state IN ('verified','skipped')
               ))",
        [job_id],
        |r| {
            Ok((
                usize::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                usize::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
                usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
            ))
        },
    )?;
    let mut stmt =
        db.prepare("SELECT state, detail FROM events WHERE job=? ORDER BY id ASC LIMIT 200")?;
    let mut lines = Vec::new();
    let rows = stmt.query_map([job_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for (st, det) in rows.flatten() {
        lines.push(format!("[{st}] {det}"));
    }
    let text = if en {
        format!(
            "{header}\n\nSummary: {} succeeded · {} skipped · {} failed\n\nFile breakdown ({} entries):\n{}",
            verified_count,
            skipped_count,
            failed_count,
            lines.len(),
            if lines.is_empty() {
                "No file entries.".to_owned()
            } else {
                lines.join("\n")
            }
        )
    } else {
        format!(
            "{header}\n\nRingkasan: {} sukses · {} dilewati · {} gagal\n\nRincian berkas ({} catatan):\n{}",
            verified_count,
            skipped_count,
            failed_count,
            lines.len(),
            if lines.is_empty() {
                "Tidak ada catatan berkas.".to_owned()
            } else {
                lines.join("\n")
            }
        )
    };
    Ok(JobBreakdown {
        text,
        failed_count,
        is_compress: action == "Kompresi",
    })
}

#[test]
fn history_and_detail_english_localization() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db).unwrap();
    db.execute_batch(
        "INSERT INTO games(id,root,title,aliases,status) VALUES('g1',x'01','Alpha','[]','local');
         INSERT INTO jobs(id,game,batch,action,method,state,started,ended,before_bytes,after_bytes)
         VALUES(9,'g1','b','Kompresi','LZX','Selesai',10,25,2097152,1048576);",
    )
    .unwrap();
    crate::metrics::set_english_locale(true);
    let list = history(&db).unwrap();
    assert_eq!(list[0].state, "Selesai");
    assert!(list[0].summary.contains("Compression LZX"));
    assert!(list[0].summary.contains("Saved "));
    assert!(list[0].summary.contains("Completed"));
    let det = job_detail(&db, 9).unwrap();
    assert!(det.text.contains("Summary:"));
    assert!(det.text.contains("File breakdown"));
    crate::metrics::set_english_locale(false);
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

#[cfg(test)]
mod s1_s2_regression_tests {
    use super::*;

    #[test]
    fn s1_reinstall_same_root_does_not_fail_unique_and_keeps_history() {
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut g_old = crate::catalog::Game {
            id: "100:0:1".into(),
            title: "CyberGame".into(),
            platform: "Steam".into(),
            aliases: vec!["Steam".into()],
            path: dir.path().to_owned(),
            ..Default::default()
        };
        save_scan_batch(&mut db, std::slice::from_ref(&g_old), &[], &[], 1, false).unwrap();
        // Attach a historical job to the old NTFS FileId
        db.execute(
            "INSERT INTO jobs(game,batch,action,state,started) VALUES('100:0:1','b1','Kompresi','Selesai',10)",
            [],
        )
        .unwrap();

        // Game reinstalled at the EXACT same folder path -> new NTFS FileId
        g_old.id = "100:0:2".into();
        save_scan_batch(&mut db, std::slice::from_ref(&g_old), &[], &[], 2, false).unwrap();

        // Snapshot shows only the active reinstalled row (no duplicate), while old job remains in history
        let (snap, _) = load_cached_snapshot(&db);
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].id, "100:0:2");
        assert_eq!(history(&db).unwrap().len(), 1);
    }

    #[test]
    fn s2_job_detail_excludes_skipped_and_handles_over_200_events() {
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db).unwrap();
        db.execute_batch(
            "INSERT INTO games(id,root,title,aliases,status) VALUES('g1',x'0100','BigGame','[]','local');
             INSERT INTO jobs(id,game,batch,action,method,state,started) VALUES(1,'g1','b','Kompresi','LZX','Selesai',100);",
        )
        .unwrap();
        // Insert 150 verified files (300 events > LIMIT 200) + 2 skipped files + 1 truly failed file
        for i in 0..150 {
            let fid = format!("1:0:{i}");
            db.execute(
                "INSERT INTO events(job,at,fid,state,detail) VALUES(1,100,?,'started','a.pak'),(1,101,?,'verified','a.pak')",
                rusqlite::params![fid, fid],
            )
            .unwrap();
        }
        for i in 200..202 {
            let fid = format!("1:0:{i}");
            db.execute(
                "INSERT INTO events(job,at,fid,state,detail) VALUES(1,100,?,'started','dense.pak'),(1,101,?,'skipped','dense.pak')",
                rusqlite::params![fid, fid],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO events(job,at,fid,state,detail) VALUES(1,100,'1:0:999','started','locked.pak')",
            [],
        )
        .unwrap();

        let breakdown = job_detail(&db, 1).unwrap();
        assert_eq!(breakdown.failed_count, 1);
        assert!(
            breakdown.text.contains("150 sukses · 2 dilewati · 1 gagal")
                || breakdown
                    .text
                    .contains("150 succeeded · 2 skipped · 1 failed")
        );
    }

    #[test]
    fn s3_norm_setting_key_strips_trailing_backslash() {
        let a = norm_setting_key(Path::new(r"Z:\NoSuchDir\Game\"));
        let b = norm_setting_key(Path::new(r"z:\nosuchdir\game"));
        assert_eq!(a, b);
    }
}
