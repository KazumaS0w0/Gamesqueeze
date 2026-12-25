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

pub fn load(add: Option<&Path>) -> Result<Vec<PathBuf>> {
    let root =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA tidak ditemukan")?)
            .join("GameSqueeze");
    std::fs::create_dir_all(&root)?;
    folders(&root.join("library.db"), add)
}
fn folders(file: &Path, add: Option<&Path>) -> Result<Vec<PathBuf>> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let mut db = Connection::open(file)?;
    db.execute_batch("PRAGMA foreign_keys=ON")?;
    let tx = db.transaction()?;
    match tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? {
        0 => tx.execute_batch(include_str!("schema.sql"))?,
        1 => (),
        _ => return Err("Versi basis data tidak didukung".into()),
    }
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
