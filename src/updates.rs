use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateInfo {
    pub changed_files: usize,
    pub old_build: Option<String>,
    pub new_build: Option<String>,
    pub last_method: Option<String>,
    pub build_only: bool,
}

impl UpdateInfo {
    pub fn has_candidates(&self) -> bool {
        self.changed_files > 0
    }
}

pub fn make_baseline(fid: &str, logical: u64, mtime: i64, method: &str) -> String {
    format!("{fid}|{logical}|{mtime}|FILE|{method}")
}

/// Inspect a managed game against its stored baseline without overwriting the baseline.
pub fn detect(
    db: &Connection,
    game_id: &str,
    current_build: Option<&str>,
    plain_candidates: usize,
) -> rusqlite::Result<UpdateInfo> {
    let baseline_build: Option<String> = db
        .query_row(
            "SELECT baseline_build FROM games WHERE id=?",
            [game_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let has_baseline: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM files WHERE game=? AND baseline IS NOT NULL)",
        [game_id],
        |r| r.get(0),
    )?;
    if !has_baseline {
        return Ok(UpdateInfo::default());
    }
    let last_method: Option<String> = db
        .query_row(
            "SELECT method FROM files WHERE game=? AND baseline IS NOT NULL AND method IS NOT NULL LIMIT 1",
            [game_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let build_changed = match (baseline_build.as_deref(), current_build) {
        (Some(old), Some(new)) => old != new,
        _ => false,
    };
    Ok(UpdateInfo {
        changed_files: plain_candidates,
        old_build: baseline_build,
        new_build: current_build.map(str::to_owned),
        last_method,
        build_only: plain_candidates == 0 && build_changed,
    })
}

pub fn last_method(db: &Connection, game_id: &str) -> Option<&'static str> {
    let raw: Option<String> = db
        .query_row(
            "SELECT method FROM files WHERE game=? AND baseline IS NOT NULL AND method IS NOT NULL LIMIT 1",
            [game_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    raw.as_deref()
        .and_then(|s| crate::compact::MODES.iter().copied().find(|m| *m == s))
}

pub fn record_baseline_build(db: &Connection, game_id: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE games SET baseline_build=build WHERE id=?",
        params![game_id],
    )?;
    Ok(())
}

pub fn should_alert_change(
    db: &Connection,
    opt_in: bool,
    game_id: &str,
    fingerprint: &str,
) -> rusqlite::Result<bool> {
    if !opt_in || fingerprint.is_empty() {
        return Ok(false);
    }
    let key = format!("alert:{game_id}");
    let prev: Option<String> = db
        .query_row("SELECT value FROM settings WHERE key=?", [&key], |r| {
            r.get(0)
        })
        .optional()?;
    if prev.as_deref() == Some(fingerprint) {
        return Ok(false);
    }
    db.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES(?,?)",
        params![key, fingerprint],
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k03_alert() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        assert!(!should_alert_change(&db, false, "g1", "fp1").unwrap());
        assert!(should_alert_change(&db, true, "g1", "fp1").unwrap());
        assert!(!should_alert_change(&db, true, "g1", "fp1").unwrap());
        assert!(should_alert_change(&db, true, "g1", "fp2").unwrap());
    }

    #[test]
    fn d10_baseline() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch(
            "INSERT INTO games(id,root,title,aliases,build,baseline_build,status)
             VALUES('g1',x'01','Alpha','[]','100','100','local');
             INSERT INTO files(game,fid,rel,logical,mtime,provider,method,owned,baseline,generation)
             VALUES('g1','f1',x'01',1048576,10,'FILE','XPRESS8K',1,'f1|1048576|10|FILE|XPRESS8K',1);",
        )
        .unwrap();
        let info = detect(&db, "g1", Some("100"), 0).unwrap();
        assert!(!info.has_candidates());
        assert!(!info.build_only);
        assert_eq!(info.last_method.as_deref(), Some("XPRESS8K"));
    }

    #[test]
    fn d11_patch() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch(
            "INSERT INTO games(id,root,title,aliases,build,baseline_build,status)
             VALUES('g1',x'01','Alpha','[]','101','100','local');
             INSERT INTO files(game,fid,rel,logical,mtime,provider,method,owned,baseline,generation)
             VALUES('g1','f1',x'01',1048576,10,'FILE','LZX',1,'f1|1048576|10|FILE|LZX',1);",
        )
        .unwrap();
        let patched = detect(&db, "g1", Some("101"), 2).unwrap();
        assert!(patched.has_candidates());
        assert_eq!(patched.changed_files, 2);
        assert_eq!(patched.old_build.as_deref(), Some("100"));
        assert_eq!(patched.new_build.as_deref(), Some("101"));
        assert_eq!(patched.last_method.as_deref(), Some("LZX"));
        let build_only = detect(&db, "g1", Some("101"), 0).unwrap();
        assert!(!build_only.has_candidates());
        assert!(build_only.build_only);
        // Intentional decompression clears baseline -> no update candidate
        db.execute(
            "UPDATE files SET owned=0, baseline=NULL WHERE game='g1'",
            [],
        )
        .unwrap();
        let after_restore = detect(&db, "g1", Some("101"), 2).unwrap();
        assert!(!after_restore.has_candidates());
    }
}
