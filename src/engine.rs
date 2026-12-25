use crate::compact::{MODES, probe};
use std::{
    fs::{self, File},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Storage::FileSystem::*,
    System::{IO::DeviceIoControl, Ioctl::FSCTL_DELETE_EXTERNAL_BACKING},
};
#[test]
#[ignore = "NTFS local only"]
fn os_handle() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("world.pak");
    let data = vec![88; 1024 * 1024];
    fs::write(&p, &data).unwrap();
    for m in MODES {
        for mode in [Some(m), None] {
            let f = File::options()
                .read(true)
                .write(false)
                .share_mode(FILE_SHARE_READ)
                .open(&p)
                .unwrap();
            change(&f, mode).unwrap();
            drop(f);
            assert_eq!(probe(&p).unwrap(), mode);
            assert_eq!(fs::read(&p).unwrap(), data);
        }
    }
}

pub(crate) fn apply_wof_handle(file: &File, method: Option<&str>) -> io::Result<()> {
    change(file, method)
}

fn change(file: &File, method: Option<&str>) -> io::Result<()> {
    // The checked file stays open throughout synchronous Windows I/O.
    let h = file.as_raw_handle();
    if let Some(m) = method {
        let alg = MODES
            .iter()
            .position(|v| *v == m)
            .ok_or(io::Error::other("Metode tidak valid"))? as u32;
        let hr =
            unsafe { WofSetFileDataLocation(h, WOF_PROVIDER_FILE, (&alg as *const u32).cast(), 4) };
        if hr < 0 {
            return Err(io::Error::other(format!("WOF {hr:x}")));
        }
    } else {
        let mut n = 0;
        if unsafe {
            DeviceIoControl(
                h,
                FSCTL_DELETE_EXTERNAL_BACKING,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut n,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[test]
fn candidates() {
    for p in [
        "mods/world.pak",
        "SaveGames/level.pak",
        "data.sav",
        "logs/data.pak",
        "../secret.pak",
        "file.exe",
        "cache/foo.pak",
        "AntiCheat/a.pak",
    ] {
        assert!(!eligible(Path::new(p), 65536))
    }
    assert!(!eligible(Path::new("a.pak"), 65535));
    assert!(eligible(Path::new("Data/A.PAK"), 65536));
}
#[test]
#[ignore = "NTFS local only"]
fn os_review() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("assets.pak");
    let data = vec![8; 1 << 20];
    fs::write(&p, &data).unwrap();
    fs::write(t.path().join("user.sav"), &data).unwrap();
    let g = crate::catalog::inspect(t.path());
    assert_eq!(g.eligible, 1048576);
    assert_eq!(g.candidates, 1);
    assert_eq!(g.wof, 0);
    change(&File::open(&p).unwrap(), Some("LZX")).unwrap();
    let g = crate::catalog::inspect(t.path());
    assert_eq!(g.candidates, 0);
    assert_eq!(g.wof, 1);
    assert_eq!(g.size, 2097152);
    assert_eq!(fs::read(p).unwrap(), data);
}

pub fn parse_exclusions(raw: &str) -> Vec<String> {
    raw.split([',', ';', ' '])
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn load_exclusions(db: &Connection) -> Vec<String> {
    use rusqlite::OptionalExtension;
    db.query_row(
        "SELECT value FROM settings WHERE key='excluded_exts'",
        [],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .map(|s| parse_exclusions(&s))
    .unwrap_or_default()
}

pub fn save_exclusions(db: &Connection, raw: &str) -> rusqlite::Result<String> {
    let norm = parse_exclusions(raw).join(",");
    db.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES('excluded_exts',?)",
        [&norm],
    )?;
    Ok(norm)
}

pub fn eligible_with_exclusions(rel: &Path, len: u64, excluded: &[String]) -> bool {
    if !eligible(rel, len) {
        return false;
    }
    if let Some(ext) = rel.extension().and_then(|x| x.to_str())
        && excluded.iter().any(|e| ext.eq_ignore_ascii_case(e))
    {
        return false;
    }
    true
}

#[test]
fn j13_exclude() {
    let ex = parse_exclusions(".pak, VPK");
    assert!(!eligible_with_exclusions(Path::new("a.pak"), 65536, &ex));
    assert!(!eligible_with_exclusions(Path::new("a.vpk"), 65536, &ex));
    assert!(eligible_with_exclusions(Path::new("a.ucas"), 65536, &ex));
    // Never relaxes built-in guards
    assert!(!eligible_with_exclusions(
        Path::new("mods/a.ucas"),
        65536,
        &[]
    ));
}

pub fn prepare_retry_failed_job(db: &Connection, job_id: i64) -> Result<Plan> {
    use std::os::windows::ffi::OsStringExt;
    let (game_id, root_bytes, action, method_opt): (String, Vec<u8>, String, Option<String>) = db
        .query_row(
            "SELECT j.game, g.root, j.action, j.method FROM jobs j JOIN games g ON g.id=j.game WHERE j.id=?",
            [job_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
    if !root_bytes.len().is_multiple_of(2) {
        return Err("Path game rusak".into());
    }
    let words: Vec<u16> = root_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|x| u16::from_le_bytes([x[0], x[1]]))
        .collect();
    let root = PathBuf::from(std::ffi::OsString::from_wide(&words));
    let key = check_root(&root)?;
    if key != game_id {
        return Err("Identitas folder game berubah".into());
    }
    idle(&root)?;
    let method = if action == "Kompresi" {
        let m = method_opt.as_deref().unwrap_or("XPRESS8K");
        Some(
            MODES
                .iter()
                .copied()
                .find(|v| *v == m)
                .unwrap_or("XPRESS8K"),
        )
    } else {
        None
    };
    let mut stmt = db.prepare(
        "SELECT DISTINCT s.fid, s.detail FROM events s
         WHERE s.job=? AND s.state='started'
         AND NOT EXISTS(SELECT 1 FROM events v WHERE v.job=s.job AND v.fid=s.fid AND v.state='verified')",
    )?;
    let mut items = Vec::new();
    let mut rows = stmt.query([job_id])?;
    while let Some(row) = rows.next()? {
        let fid: Option<String> = row.get(0)?;
        let rel_str: String = row.get(1)?;
        let rel = Path::new(&rel_str);
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let full = root.join(rel);
        if let Ok((_, item)) = checked(&full)
            && fid.as_deref().is_none_or(|f| f == item.id)
            && ((method.is_some() && item.before.is_none())
                || (method.is_none() && item.before.is_some()))
        {
            items.push(item);
        }
    }
    if items.is_empty() {
        return Err("Tidak ada berkas gagal yang masih memenuhi syarat untuk dicoba lagi".into());
    }
    items.sort_by(|a, b| a.path.cmp(&b.path));
    if method.is_none() {
        let sizes: Vec<u64> = items.iter().map(|i| i.len).collect();
        available(&root, &sizes)?;
    }
    Ok(Plan {
        root,
        key,
        method,
        allow_ds: true,
        items,
    })
}

pub fn prepare_undo_job(db: &Connection, job_id: i64) -> Result<Plan> {
    use std::os::windows::ffi::OsStringExt;
    let (game_id, root_bytes, action): (String, Vec<u8>, String) = db.query_row(
        "SELECT j.game, g.root, j.action FROM jobs j JOIN games g ON g.id=j.game WHERE j.id=?",
        [job_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if action != "Kompresi" {
        return Err("Hanya pekerjaan kompresi yang bisa dipulihkan".into());
    }
    if !root_bytes.len().is_multiple_of(2) {
        return Err("Path game rusak".into());
    }
    let words: Vec<u16> = root_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|x| u16::from_le_bytes([x[0], x[1]]))
        .collect();
    let root = PathBuf::from(std::ffi::OsString::from_wide(&words));
    let key = check_root(&root)?;
    if key != game_id {
        return Err("Identitas folder game berubah".into());
    }
    idle(&root)?;
    let mut stmt = db.prepare(
        "SELECT DISTINCT e.fid, f.rel, f.logical, f.mtime, f.method
         FROM events e JOIN files f ON f.game=? AND f.fid=e.fid
         WHERE e.job=? AND e.state='verified' AND f.owned=1",
    )?;
    let mut items = Vec::new();
    let mut rows = stmt.query(params![key, job_id])?;
    while let Some(row) = rows.next()? {
        let fid: String = row.get(0)?;
        let rel_bytes: Vec<u8> = row.get(1)?;
        let logical: i64 = row.get(2)?;
        let mtime: i64 = row.get(3)?;
        let method: Option<String> = row.get(4)?;
        if !rel_bytes.len().is_multiple_of(2) {
            continue;
        }
        let rel_words: Vec<u16> = rel_bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .collect();
        let rel = PathBuf::from(std::ffi::OsString::from_wide(&rel_words));
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let full = root.join(&rel);
        if let Ok((_, item)) = checked(&full)
            && item.id == fid
            && i64::try_from(item.len).ok() == Some(logical)
            && item.time == mtime
            && item.before.is_some()
            && item.before == method.as_deref()
        {
            items.push(item);
        }
    }
    if items.is_empty() {
        return Err("Tidak ada file dari pekerjaan ini yang masih cocok untuk dipulihkan".into());
    }
    items.sort_by(|a, b| a.path.cmp(&b.path));
    let sizes: Vec<u64> = items.iter().map(|i| i.len).collect();
    available(&root, &sizes)?;
    Ok(Plan {
        root,
        key,
        method: None,
        allow_ds: true,
        items,
    })
}

const EXCLUDED_NAMES: [&str; 13] = [
    "save",
    "mod",
    "cache",
    "log",
    "anticheat",
    "anti-cheat",
    "battleye",
    "easyanticheat",
    "config",
    "profile",
    "crash",
    "dump",
    "shader",
];
const EXCLUDED_EXTS: [&str; 34] = [
    "exe", "dll", "sys", "drv", "ocx", "cpl", "scr", "com", "bat", "cmd", "ps1", "vbs", "msi",
    "pdb", "ini", "cfg", "sav", "save", "log", "tmp", "bak", "lock", "lck", "db", "sqlite", "json",
    "xml", "yaml", "yml", "toml", "txt", "md", "lnk", "url",
];

/// Allocation-free ASCII check for whether a single directory or file name segment is excluded.
pub fn segment_excluded(name: &std::ffi::OsStr) -> bool {
    let Some(s) = name.to_str() else {
        return true;
    };
    if s.contains([':', '*', '?']) {
        return true;
    }
    let bytes = s.as_bytes();
    if bytes.is_ascii() {
        EXCLUDED_NAMES.iter().any(|needle| {
            let nb = needle.as_bytes();
            bytes.len() >= nb.len() && bytes.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
        })
    } else {
        let n = s.to_lowercase();
        EXCLUDED_NAMES.iter().any(|key| n.contains(key))
    }
}

/// Fast file eligibility check when parent directories have already been checked via `dir_excluded`.
pub fn file_eligible_fast(
    file_name: &std::ffi::OsStr,
    len: u64,
    dir_excluded: bool,
    excluded: &[String],
) -> bool {
    if dir_excluded || len < 65536 || segment_excluded(file_name) {
        return false;
    }
    if let Some(ext) = Path::new(file_name).extension().and_then(|x| x.to_str()) {
        if EXCLUDED_EXTS.iter().any(|v| ext.eq_ignore_ascii_case(v)) {
            return false;
        }
        if excluded.iter().any(|e| ext.eq_ignore_ascii_case(e)) {
            return false;
        }
    }
    true
}

pub fn eligible(rel: &Path, len: u64) -> bool {
    if len < 65536 {
        return false;
    }
    let components_ok = rel.components().all(|part| {
        matches!(part, std::path::Component::Normal(_)) && !segment_excluded(part.as_os_str())
    });
    if !components_ok {
        return false;
    }
    let ext_blocked = rel
        .extension()
        .and_then(|x| x.to_str())
        .is_some_and(|ext| EXCLUDED_EXTS.iter().any(|v| ext.eq_ignore_ascii_case(v)));
    !ext_blocked
}

#[test]
fn fast_eligible_parity() {
    let ex = parse_exclusions("bik, mp4");
    for (dir, file, len) in [
        ("Data/Assets", "world.pak", 1 << 20),
        ("Data/Assets", "world.bik", 1 << 20),
        ("Data/Assets", "tiny.pak", 1024),
        ("SaveGames/slot1", "world.pak", 1 << 20),
        ("EasyAntiCheat", "data.bin", 1 << 20),
        ("Engine/Shaders", "mesh.bin", 1 << 20),
        ("Bin", "game.exe", 1 << 20),
        ("遊戲", "データ.ucas", 1 << 20),
        ("Data", "x:ads.pak", 1 << 20),
    ] {
        let rel = Path::new(dir).join(file);
        let dir_excluded = Path::new(dir).components().any(|c| {
            !matches!(c, std::path::Component::Normal(_)) || segment_excluded(c.as_os_str())
        });
        assert_eq!(
            file_eligible_fast(std::ffi::OsStr::new(file), len, dir_excluded, &ex),
            eligible_with_exclusions(&rel, len, &ex),
            "mismatch on {}",
            rel.display()
        );
    }
}

#[test]
fn c04_attributes() {
    assert!(eligible(Path::new("data.pak"), 1 << 20));
    assert!(eligible(Path::new("content/textures.rpf"), 1 << 20));
    assert!(eligible(Path::new("movies/intro.bk2"), 1 << 20));
    for blocked in [
        "user.sav",
        "EasyAntiCheat/data.bin",
        "mods/custom.dat",
        "logs/run.bin",
        "cache/tex.bin",
        "settings.ini",
        "game.exe",
        "engine.dll",
        "x:ads.pak",
    ] {
        assert!(
            !eligible(Path::new(blocked), 1 << 20),
            "should reject {blocked}"
        );
    }
    assert!(!ordinary(FILE_ATTRIBUTE_HIDDEN));
    assert!(!ordinary(FILE_ATTRIBUTE_SYSTEM));
    assert!(!ordinary(FILE_ATTRIBUTE_ENCRYPTED));
    assert!(!ordinary(FILE_ATTRIBUTE_SPARSE_FILE));
    assert!(!ordinary(FILE_ATTRIBUTE_COMPRESSED));
    assert!(!ordinary(FILE_ATTRIBUTE_READONLY));
    assert!(ordinary(FILE_ATTRIBUTE_ARCHIVE));
}

#[test]
fn c02_boundary() {
    for bad in [
        Path::new(r"\\server\share\game"),
        Path::new(r"C:\"),
        Path::new(r"C:\Windows"),
        Path::new(r"C:\Windows\System32"),
        Path::new(r"\\.\PhysicalDrive0"),
    ] {
        assert!(check_root(bad).is_err(), "should reject {}", bad.display());
    }
    assert!(!eligible(Path::new(r"..\B\data.pak"), 1 << 20));
    assert!(!eligible(Path::new("x:ads"), 1 << 20));
    assert!(!eligible(Path::new("*.pak"), 1 << 20));
}
pub fn ordinary(attrs: u32) -> bool {
    attrs
        & (FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_ENCRYPTED
            | FILE_ATTRIBUTE_COMPRESSED
            | FILE_ATTRIBUTE_SPARSE_FILE
            | FILE_ATTRIBUTE_READONLY
            | FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_OFFLINE)
        == 0
}

use rusqlite::{Connection, params};
use std::{
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::PathBuf,
    sync::atomic::{AtomicU8, Ordering},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[test]
#[ignore = "NTFS local only"]
fn os_lifecycle() {
    let t = tempfile::tempdir().unwrap();
    let root1 = t.path().join("GameOne");
    let root2 = t.path().join("GameTwo");
    fs::create_dir(&root1).unwrap();
    fs::create_dir(&root2).unwrap();
    let root1 = root1.canonicalize().unwrap();
    let root2 = root2.canonicalize().unwrap();
    let p1 = root1.join("assets.pak");
    let other1 = root1.join("external.pak");
    let p2 = root2.join("world.pak");
    let data = vec![8u8; 1 << 20];
    let patched = vec![42u8; 1 << 20];
    fs::write(&p1, &data).unwrap();
    fs::write(&other1, &data).unwrap();
    fs::write(&p2, &data).unwrap();
    change(&File::open(&other1).unwrap(), Some("LZX")).unwrap();
    let mut db = Connection::open_in_memory().unwrap();
    crate::store::migrate(&mut db).unwrap();
    let control = AtomicU8::new(0);
    // Compress both games
    let plan1 = prepare(&db, &root1, Some("XPRESS8K")).unwrap();
    let plan2 = prepare(&db, &root2, Some("XPRESS8K")).unwrap();
    assert_eq!(plan1.items.len(), 1);
    assert_eq!(plan2.items.len(), 1);
    assert_eq!(run(&mut db, plan1, &control, |_, _| {}).unwrap(), 1);
    assert_eq!(run(&mut db, plan2, &control, |_, _| {}).unwrap(), 1);
    assert_eq!(probe(&p1).unwrap(), Some("XPRESS8K"));
    assert_eq!(probe(&p2).unwrap(), Some("XPRESS8K"));
    let p2_mtime = p2.metadata().unwrap().modified().unwrap();

    // Simulate patch replacing p1 with plain post-patch content
    fs::write(&p1, &patched).unwrap();
    assert_eq!(probe(&p1).unwrap(), None);
    let delta = prepare(&db, &root1, Some("XPRESS8K")).unwrap();
    assert_eq!(delta.items.len(), 1);
    assert!(prepare(&db, &root2, Some("XPRESS8K")).is_err());
    assert_eq!(run(&mut db, delta, &control, |_, _| {}).unwrap(), 1);
    assert_eq!(probe(&p1).unwrap(), Some("XPRESS8K"));
    // GameTwo untouched
    assert_eq!(p2.metadata().unwrap().modified().unwrap(), p2_mtime);

    // Restore GameOne -> matches post-patch content, external WOF untouched
    let undo = prepare(&db, &root1, None).unwrap();
    assert_eq!(undo.items.len(), 1);
    run(&mut db, undo, &control, |_, _| {}).unwrap();
    assert_eq!(probe(&p1).unwrap(), None);
    assert_eq!(fs::read(&p1).unwrap(), patched);
    assert_eq!(probe(&other1).unwrap(), Some("LZX"));

    // Stale plan rejected if file changes after preview
    let stale = prepare(&db, &root1, Some("LZX")).unwrap();
    fs::write(&p1, b"updated").unwrap();
    assert!(run(&mut db, stale, &control, |_, _| {}).is_err());
    assert_eq!(fs::read(&p1).unwrap(), b"updated");
}

#[derive(PartialEq)]
struct Item {
    path: PathBuf,
    id: String,
    len: u64,
    time: i64,
    before: Option<&'static str>,
}
pub struct Plan {
    root: PathBuf,
    key: String,
    method: Option<&'static str>,
    allow_ds: bool,
    items: Vec<Item>,
}
impl Plan {
    pub fn title(&self) -> String {
        self.root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    pub fn count(&self) -> usize {
        self.items.len()
    }
    pub fn total(&self) -> u128 {
        self.items.iter().map(|x| x.len as u128).sum()
    }
}
fn bytes(p: &Path) -> Vec<u8> {
    p.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}
fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}
fn identity(f: &File) -> Result<String> {
    let mut b = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut b) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    if b.nNumberOfLinks != 1 && !f.metadata()?.is_dir() {
        return Err("Hardlink tidak diizinkan".into());
    }
    Ok(format!(
        "{}:{}:{}",
        b.dwVolumeSerialNumber, b.nFileIndexHigh, b.nFileIndexLow
    ))
}
/// Precomputed protected roots & local NTFS drive cache used only for read-only scan
/// validation (write operations in `prepare()`/`run_guarded()` still call full `check_root()`).
pub(crate) struct ScanRootValidator {
    protected: Vec<PathBuf>,
    ntfs_drives: std::sync::Mutex<std::collections::HashMap<String, bool>>,
}

impl ScanRootValidator {
    pub fn new() -> Self {
        let protected = ["USERPROFILE", "WINDIR", "ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(std::env::var_os)
            .filter_map(|v| PathBuf::from(v).canonicalize().ok())
            .collect();
        Self {
            protected,
            ntfs_drives: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// Validate a canonicalized root path without redundant env canonicalization or repeated
    /// `GetVolumeInformationW` calls per game on the same drive.
    pub fn check_canonical(&self, p: &Path) -> std::result::Result<(), &'static str> {
        let s = p.to_str().ok_or("Path tidak didukung")?.to_lowercase();
        if !s.starts_with(r"\\?\")
            || s.as_bytes().get(5) != Some(&b':')
            || p.file_name().is_none()
            || p.components().any(|c| {
                matches!(
                    c.as_os_str().to_string_lossy().to_lowercase().as_str(),
                    "windows"
                        | "windowsapps"
                        | "system volume information"
                        | "$recycle.bin"
                        | "system32"
                )
            })
            || matches!(
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_lowercase()
                    .as_str(),
                "users"
                    | "steamapps"
                    | "common"
                    | "steam"
                    | "epic games"
                    | "program files"
                    | "program files (x86)"
                    | "games"
                    | "programdata"
            )
        {
            return Err("Pilih folder satu game pada drive lokal");
        }
        if self.protected.iter().any(|dir| dir.starts_with(p)) {
            return Err("Folder dilindungi");
        }
        let drive_root = p.ancestors().last().ok_or("Drive salah")?;
        let key = drive_root.to_string_lossy().to_ascii_uppercase();
        if let Some(&ok) = self.ntfs_drives.lock().unwrap().get(&key) {
            return if ok {
                Ok(())
            } else {
                Err("Butuh drive NTFS lokal")
            };
        }
        let drive_w = wide(drive_root);
        let mut fmt = [0u16; 32];
        let null = std::ptr::null_mut();
        let is_ntfs = unsafe { GetDriveTypeW(drive_w.as_ptr()) } == 3
            && unsafe {
                GetVolumeInformationW(
                    drive_w.as_ptr(),
                    null,
                    0,
                    null.cast(),
                    null.cast(),
                    null.cast(),
                    fmt.as_mut_ptr(),
                    32,
                )
            } != 0
            && fmt[..5] == [78, 84, 70, 83, 0];
        self.ntfs_drives.lock().unwrap().insert(key, is_ntfs);
        if is_ntfs {
            Ok(())
        } else {
            Err("Butuh drive NTFS lokal")
        }
    }
}

pub(crate) fn check_root(p: &Path) -> Result<String> {
    let s = p.to_str().ok_or("Path tidak didukung")?.to_lowercase();
    if !s.starts_with(r"\\?\")
        || s.as_bytes().get(5) != Some(&b':')
        || p.file_name().is_none()
        || p.canonicalize()? != p
        || p.components().any(|c| {
            matches!(
                c.as_os_str().to_string_lossy().to_lowercase().as_str(),
                "windows"
                    | "windowsapps"
                    | "system volume information"
                    | "$recycle.bin"
                    | "system32"
            )
        })
        || matches!(
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .to_lowercase()
                .as_str(),
            "users"
                | "steamapps"
                | "common"
                | "steam"
                | "epic games"
                | "program files"
                | "program files (x86)"
                | "games"
                | "programdata"
        )
    {
        return Err("Pilih folder satu game pada drive lokal".into());
    }
    for name in ["USERPROFILE", "WINDIR", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(v) = std::env::var_os(name)
            && let Ok(dir) = PathBuf::from(v).canonicalize()
            && dir.starts_with(p)
        {
            return Err("Folder dilindungi".into());
        }
    }
    let drive = wide(p.ancestors().last().ok_or("Drive salah")?);
    let mut fmt = [0u16; 32];
    let null = std::ptr::null_mut();
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3
        || unsafe {
            GetVolumeInformationW(
                drive.as_ptr(),
                null,
                0,
                null.cast(),
                null.cast(),
                null.cast(),
                fmt.as_mut_ptr(),
                32,
            )
        } == 0
        || fmt[..5] != [78, 84, 70, 83, 0]
    {
        return Err("Butuh drive NTFS lokal".into());
    }
    let dir = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(p)?;
    identity(&dir)
}
fn checked(path: &Path) -> Result<(File, Item)> {
    // A writable open can itself detach WOF. Use a read handle denying delete/write sharing.
    let f = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let mut target = vec![0u16; 32768];
    let n = unsafe { GetFinalPathNameByHandleW(f.as_raw_handle(), target.as_mut_ptr(), 32768, 0) }
        as usize;
    if n == 0 || n >= target.len() || target[..=n] != wide(path) {
        return Err("Target berubah".into());
    }
    let m = f.metadata()?;
    let before = probe(path)?;
    if !m.is_file() || before.is_none() && !ordinary(m.file_attributes()) {
        return Err("Atribut tidak aman".into());
    }
    let item = Item {
        path: path.into(),
        id: identity(&f)?,
        len: m.len(),
        time: m.last_write_time() as i64,
        before,
    };
    Ok((f, item))
}
fn cluster_size(root: &Path) -> Option<u64> {
    let drive = wide(root.ancestors().last()?);
    let (mut spc, mut bps, mut fc, mut tc) = (0u32, 0u32, 0u32, 0u32);
    let ok = unsafe { GetDiskFreeSpaceW(drive.as_ptr(), &mut spc, &mut bps, &mut fc, &mut tc) };
    if ok == 0 || spc == 0 || bps == 0 {
        return None;
    }
    u64::from(spc).checked_mul(u64::from(bps))
}

fn check_space(
    free: u64,
    sizes: &[u64],
    cluster: u64,
    drive: &str,
) -> std::result::Result<(), String> {
    if cluster == 0 {
        return Err("Ukuran cluster tidak valid".into());
    }
    let mut need: u128 = 512 << 20;
    let cl = u128::from(cluster);
    for &len in sizes {
        let aligned = u128::from(len)
            .checked_add(cl - 1)
            .map(|v| (v / cl) * cl)
            .ok_or_else(|| "Perhitungan ruang meluap".to_owned())?;
        need = need
            .checked_add(aligned)
            .ok_or_else(|| "Perhitungan ruang meluap".to_owned())?;
    }
    if u128::from(free) < need {
        let short = need - u128::from(free);
        return Err(format!(
            "Kurang {} di {}",
            crate::metrics::iec(short),
            if drive.is_empty() {
                "drive target"
            } else {
                drive
            }
        ));
    }
    Ok(())
}

#[test]
fn d14_space() {
    let reserve = 512u64 << 20;
    assert!(check_space(reserve + 8192, &[4097], 4096, "D:").is_ok());
    let err = check_space(reserve + 8191, &[4097], 4096, "D:").unwrap_err();
    assert!(err.contains("Kurang 1 B di D:"), "got: {err}");
    assert!(check_space(u64::MAX, &[u64::MAX], 0, "D:").is_err());
}

fn drive_label(root: &Path) -> String {
    root.components()
        .next()
        .map(|v| {
            v.as_os_str()
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_owned()
        })
        .unwrap_or_default()
}

fn available(root: &Path, sizes: &[u64]) -> Result<()> {
    let mut free = 0;
    if unsafe {
        GetDiskFreeSpaceExW(
            wide(root).as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err("Ruang kosong tidak terukur".into());
    }
    let cluster = cluster_size(root).unwrap_or(65536);
    check_space(free, sizes, cluster, &drive_label(root)).map_err(Into::into)
}
pub fn prepare(db: &Connection, root: &Path, method: Option<&'static str>) -> Result<Plan> {
    prepare_with_ds(db, root, method, false)
}

pub fn prepare_with_ds(
    db: &Connection,
    root: &Path,
    method: Option<&'static str>,
    allow_ds: bool,
) -> Result<Plan> {
    let key = check_root(root)?;
    idle(root)?;
    let excluded = load_exclusions(db);
    let mut dirs = vec![root.to_owned()];
    let mut items = vec![];
    while let Some(dir) = dirs.pop() {
        for ent in fs::read_dir(dir)? {
            let path = ent?.path();
            let rel = path.strip_prefix(root)?;
            let m = fs::symlink_metadata(&path)?;
            let attr = m.file_attributes();
            if m.is_dir() {
                if attr & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return Err("Junction tidak didukung".into());
                }
                dirs.push(path);
                continue;
            }
            if method.is_some()
                && !allow_ds
                && path.file_name().is_some_and(|n| {
                    n.eq_ignore_ascii_case("dstorage.dll")
                        || n.eq_ignore_ascii_case("dstoragecore.dll")
                })
            {
                return Err("Indikasi DirectStorage: kompresi ditunda".into());
            }
            if method.is_some() {
                if !eligible_with_exclusions(rel, m.len(), &excluded) || !ordinary(attr) {
                    continue;
                }
            } else if !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE game=? AND rel=? AND owned=1)",
                params![key, bytes(rel)],
                |r| r.get::<_, bool>(0),
            )? {
                continue;
            }
            let (_, item) = checked(&path)?;
            if method.is_some()&&item.before.is_none()||method.is_none()&&item.before.is_some()&&db.query_row("SELECT EXISTS(SELECT 1 FROM files WHERE game=? AND fid=? AND rel=? AND owned=1 AND logical=? AND mtime=? AND method=?)",params![key,item.id,bytes(rel),i64::try_from(item.len)?,item.time,item.before],|r|r.get::<_,bool>(0))?{items.push(item)}
        }
    }
    items.sort_by(|a, b| a.path.cmp(&b.path));
    if items.is_empty() {
        return Err("Tidak ada aset yang memenuhi syarat".into());
    }
    if method.is_none() {
        let sizes: Vec<u64> = items.iter().map(|i| i.len).collect();
        available(root, &sizes)?;
    }
    Ok(Plan {
        root: root.into(),
        key,
        method,
        allow_ds,
        items,
    })
}
#[cfg(test)]
fn run(
    db: &mut Connection,
    plan: Plan,
    control: &AtomicU8,
    progress: impl Fn(usize, usize),
) -> Result<usize> {
    run_guarded(db, plan, control, &mut || Ok(()), |n, t, _| progress(n, t))
}
fn run_guarded(
    db: &mut Connection,
    plan: Plan,
    control: &AtomicU8,
    gate: &mut dyn FnMut() -> Result<()>,
    progress: impl Fn(usize, usize, i64),
) -> Result<usize> {
    let Plan {
        root,
        key,
        method,
        allow_ds,
        items,
    } = plan;
    gate()?;
    let current = prepare_with_ds(db, &root, method, allow_ds)?;
    if current.key != key || current.items != items {
        return Err("Game berubah. Pindai ulang.".into());
    }
    db.execute(
        "INSERT OR IGNORE INTO games(id,root,title,aliases,status) VALUES(?,?,?,'[]','local')",
        params![
            key,
            bytes(&root),
            root.file_name().unwrap().to_string_lossy()
        ],
    )?;
    let drv = drive_label(&root);
    db.execute(
        "INSERT INTO jobs(game,batch,action,drive_label,method,state,started) VALUES(?,'single',?,?,?,'planned',unixepoch())",
        params![
            key,
            if method.is_some() {
                "Kompresi"
            } else {
                "Dekompresi"
            },
            drv,
            method
        ],
    )?;
    let job = db.last_insert_rowid();
    db.execute("UPDATE jobs SET state='started' WHERE id=?", [job])?;
    let game_title = root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let action_lbl = if method.is_some() {
        "Kompresi"
    } else {
        "Dekompresi"
    };
    crate::applog::info(
        crate::applog::Category::Engine,
        Some(&game_title),
        format!(
            "Job #{job} dimulai: {action_lbl} {} ({} file)",
            method.unwrap_or("WOF"),
            items.len()
        ),
    );
    let mut skipped = false;
    let mut failed_rel: Option<String> = None;
    let result = (|| -> Result<usize> {
        let mut totals = Some((0i64, 0i64));
        let mut done_count = 0usize;
        for (idx, item) in items.iter().enumerate() {
            gate()?;
            while control.load(Ordering::Acquire) == 1 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                gate()?;
            }
            match control.load(Ordering::Acquire) {
                2 => return Err("Dibatalkan setelah file aktif".into()),
                3 => {
                    control.store(0, Ordering::Release);
                    skipped = true;
                    break;
                }
                _ => (),
            }
            idle(&root)?;
            if method.is_none() {
                let rem: Vec<u64> = items[idx..].iter().map(|i| i.len).collect();
                available(&root, &rem)?;
            }
            let rel = item.path.strip_prefix(&root)?;
            let rel_str = rel.to_string_lossy().into_owned();
            failed_rel = Some(rel_str.clone());
            let (f, now) = checked(&item.path)?;
            if &now != item || check_root(&root)? != key {
                return Err("Identitas berubah".into());
            }
            db.execute(
                "INSERT INTO events(job,at,fid,state,detail) VALUES(?,unixepoch(),?,'started',?)",
                params![job, item.id, rel_str],
            )?;
            let before = crate::compact::allocation(&item.path);
            change(&f, method)?;
            let after = f.metadata()?;
            if after.len() != item.len || identity(&f)? != item.id || probe(&item.path)? != method {
                return Err("Verifikasi WOF gagal".into());
            }
            failed_rel = None;
            let after_alloc = crate::compact::allocation(&item.path);
            let file_delta = match (before, after_alloc) {
                (Some(b), Some(a)) => i64::try_from(b)
                    .ok()
                    .and_then(|bi| i64::try_from(a).ok().map(|ai| bi - ai))
                    .unwrap_or(0),
                _ => 0,
            };
            totals = totals.and_then(|(a, b)| {
                Some((
                    a.checked_add(i64::try_from(before?).ok()?)?,
                    b.checked_add(i64::try_from(after_alloc?).ok()?)?,
                ))
            });
            let baseline = method.map(|m| {
                crate::updates::make_baseline(&item.id, item.len, after.last_write_time() as i64, m)
            });
            let tx = db.transaction()?;
            tx.execute(
                "UPDATE jobs SET before_bytes=?,after_bytes=? WHERE id=?",
                params![totals.map(|v| v.0), totals.map(|v| v.1), job],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO files(game,fid,rel,logical,mtime,provider,method,owned,baseline,generation) VALUES(?,?,?,?,?,?,?,?,?,0)",
                params![
                    key,
                    item.id,
                    bytes(rel),
                    i64::try_from(item.len)?,
                    after.last_write_time() as i64,
                    if method.is_some() { "FILE" } else { "plain" },
                    method,
                    method.is_some(),
                    baseline
                ],
            )?;
            tx.execute(
                "INSERT INTO events(job,at,fid,state,detail) VALUES(?,unixepoch(),?,'verified',?)",
                params![job, item.id, rel.to_string_lossy()],
            )?;
            tx.commit()?;
            done_count += 1;
            progress(idx + 1, items.len(), file_delta);
        }
        if !skipped && method.is_some() {
            let _ = crate::updates::record_baseline_build(db, &key);
        }
        Ok(done_count)
    })();
    let (state, reason) = if skipped {
        (
            "Parsial",
            Some("Dilewati pengguna setelah file aktif".to_owned()),
        )
    } else if result.is_ok() {
        ("Selesai", None)
    } else {
        ("Terhenti", result.as_ref().err().map(|e| e.to_string()))
    };
    db.execute(
        "UPDATE jobs SET ended=unixepoch(),state=?,reason=? WHERE id=?",
        params![state, reason, job],
    )?;
    if skipped {
        crate::applog::warn(
            crate::applog::Category::Engine,
            Some("JOB_SKIP"),
            Some(&game_title),
            format!("Job #{job} dilewati pengguna (parsial)"),
            reason,
        );
    } else if let Ok(done) = &result {
        crate::applog::ok(
            crate::applog::Category::Engine,
            Some(&game_title),
            format!("Job #{job} selesai: {action_lbl} {done} file terverifikasi"),
            None,
        );
    } else if let Err(e) = &result {
        let msg = e.to_string();
        if msg.contains("Dibatalkan") {
            crate::applog::warn(
                crate::applog::Category::Engine,
                Some("JOB_CANCEL"),
                Some(&game_title),
                format!("Job #{job} dibatalkan setelah file aktif"),
                Some(msg),
            );
        } else {
            let detail = match failed_rel {
                Some(rel) => format!("file={rel} · error={msg} · root={}", root.display()),
                None => format!("error={msg} · root={}", root.display()),
            };
            crate::applog::error(
                crate::applog::Category::Engine,
                Some("WOF_JOB_ERR"),
                Some(&game_title),
                format!("Job #{job} ({action_lbl}) terhenti: {msg}"),
                Some(detail),
            );
        }
    }
    result
}

#[test]
fn busy_process() {
    let exe = std::env::current_exe().unwrap().canonicalize().unwrap();
    assert!(idle(exe.parent().unwrap()).is_err());
}
#[test]
#[ignore = "NTFS and disposable child process"]
fn os_gaming_resume() {
    use std::process::{Command, Stdio};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let other = root.join("Other");
    fs::create_dir(&other).unwrap();
    let exe = other.join("fixture.exe");
    fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let mut child = Command::new(exe)
        .args(["--exact", "engine::gaming_fixture", "--ignored"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let signal = AtomicU8::new(0);
    let mut events = vec![];
    let result = wait_for_games(&signal, &[other], &mut |paused| {
        events.push(paused);
        if paused {
            drop(child.stdin.take());
            assert!(child.wait().unwrap().success());
        }
        if events.len() > 2 {
            signal.store(2, Ordering::Release);
        }
    });
    drop(child.stdin.take());
    child.wait().unwrap();
    result.unwrap();
    assert_eq!(events, [true, false]);
}
#[test]
#[ignore = "child only"]
fn gaming_fixture() {
    if std::env::current_exe().unwrap().file_name().unwrap() == "fixture.exe" {
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}
#[test]
fn gaming_boundary() {
    let active = std::env::current_exe().unwrap().canonicalize().unwrap();
    let empty = tempfile::tempdir().unwrap();
    let roots = vec![empty.path().to_owned(), active.parent().unwrap().to_owned()];
    let signal = AtomicU8::new(0);
    let mut events = vec![];
    let result = wait_for_games(&signal, &roots, &mut |paused| {
        events.push(paused);
        signal.store(2, Ordering::Release);
    });
    assert_eq!(events, [true]);
    assert!(result.is_err());
}
pub fn wait_for_games(
    signal: &AtomicU8,
    roots: &[PathBuf],
    report: &mut dyn FnMut(bool),
) -> Result<()> {
    if roots.is_empty() {
        return Ok(());
    }
    let mut waiting = false;
    loop {
        match signal.load(Ordering::Acquire) {
            2 => return Err("Antrean dibatalkan".into()),
            1 => {
                std::thread::sleep(std::time::Duration::from_millis(100));
                continue;
            }
            _ => (),
        }
        if !playing(roots.iter().map(PathBuf::as_path))? {
            if waiting {
                report(false);
            }
            return Ok(());
        }
        if !waiting {
            waiting = true;
            report(true);
        }
        for _ in 0..10 {
            if signal.load(Ordering::Acquire) != 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}
#[test]
#[ignore = "NTFS"]
fn os_cancel() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    for n in ["a.pak", "b.pak"] {
        fs::write(root.join(n), vec![1; 1048576]).unwrap()
    }
    let c = AtomicU8::new(0);
    let plan = prepare(&db, &root, Some("LZX")).unwrap();
    assert!(run(&mut db, plan, &c, |_, _| c.store(2, Ordering::Release)).is_err());
    assert_eq!(probe(&root.join("a.pak")).unwrap(), Some("LZX"));
    assert_eq!(probe(&root.join("b.pak")).unwrap(), None);
}

pub fn any_game_running(roots: &[PathBuf]) -> Option<bool> {
    if roots.is_empty() {
        return Some(false);
    }
    playing(roots.iter().map(PathBuf::as_path)).ok()
}

#[test]
fn k02_any_game_running() {
    assert_eq!(any_game_running(&[]), Some(false));
    let exe = std::env::current_exe().unwrap().canonicalize().unwrap();
    let parent = exe.parent().unwrap().to_path_buf();
    assert_eq!(any_game_running(&[parent]), Some(true));
}

fn idle(root: &Path) -> Result<()> {
    if crate::discovery::steam_patching(root) {
        let title = root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        crate::applog::warn(
            crate::applog::Category::Engine,
            Some("STEAM_PATCH"),
            Some(&title),
            "Operasi ditunda: Steam sedang memperbarui atau mengunduh game ini",
            Some(root.display().to_string()),
        );
        return Err("Steam sedang memperbarui atau mengunduh game ini".into());
    }
    if playing([root])? {
        let title = root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        crate::applog::warn(
            crate::applog::Category::Engine,
            Some("GAME_RUNNING"),
            Some(&title),
            "Operasi ditunda: proses game sedang berjalan",
            Some(root.display().to_string()),
        );
        return Err("Tutup game sebelum melanjutkan".into());
    }
    Ok(())
}
fn playing<'a>(roots: impl IntoIterator<Item = &'a Path>) -> Result<bool> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{Diagnostics::ToolHelp::*, Threading::*},
    };
    let prefixes = roots
        .into_iter()
        .map(|root| {
            format!("{}\\", root.display())
                .trim_start_matches(r"\\?\")
                .to_lowercase()
        })
        .collect::<Vec<_>>();
    // All owned handles are closed before leaving the snapshot walk.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error().into());
        }
        let mut proc = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snap, &mut proc);
        let mut busy = more == 0;
        let mut buf = vec![0u16; 32768];
        while more != 0 {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, proc.th32ProcessID);
            if !h.is_null() {
                let mut n = buf.len() as u32;
                let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
                CloseHandle(h);
                if ok != 0 && {
                    let path = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
                    prefixes.iter().any(|prefix| path.starts_with(prefix))
                } {
                    busy = true;
                    break;
                }
            }
            more = Process32NextW(snap, &mut proc);
        }
        CloseHandle(snap);
        Ok(busy)
    }
}
#[test]
#[ignore = "NTFS"]
fn os_batch() {
    let t = tempfile::tempdir().unwrap();
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    let mut plans = vec![];
    for game in ["Alpha", "Beta"] {
        let dir = t.path().join(game);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("base.pak"), vec![3; 1048576]).unwrap();
        plans.push(prepare(&db, &dir.canonicalize().unwrap(), Some("XPRESS8K")).unwrap());
    }
    let c = AtomicU8::new(0);
    let latest = std::cell::Cell::new(0u128);
    assert_eq!(
        batch(&mut db, plans, &c, || Ok(()), |_, n, _, _| latest.set(n)).unwrap(),
        2
    );
    assert_eq!(latest.get(), 2 * 1048576);
    for game in ["Alpha", "Beta"] {
        let dir = t.path().join(game).canonicalize().unwrap();
        assert_eq!(probe(&dir.join("base.pak")).unwrap(), Some("XPRESS8K"));
        assert_eq!(managed(&db, &dir).unwrap(), (true, true));
        let delta:Option<i64>=db.query_row("SELECT before_bytes-after_bytes FROM jobs WHERE action='Kompresi' ORDER BY id DESC LIMIT 1",[],|r|r.get(0)).unwrap();
        assert!(delta.is_some_and(|n| n > 0));
        let restore = prepare(&db, &dir, None).unwrap();
        run(&mut db, restore, &c, |_, _| {}).unwrap();
        assert_eq!(managed(&db, &dir).unwrap(), (false, false));
    }
}
pub fn batch(
    db: &mut Connection,
    plans: impl IntoIterator<Item = Plan>,
    ctrl: &AtomicU8,
    mut gate: impl FnMut() -> Result<()>,
    notify: impl Fn(usize, u128, usize, i128),
) -> Result<usize> {
    let bytes = std::cell::Cell::new(0u128);
    let saved_total = std::cell::Cell::new(0i128);
    let mut done = 0;
    let mut failures = Vec::new();
    for (index, plan) in plans.into_iter().enumerate() {
        if ctrl.load(Ordering::Acquire) == 2 {
            return Err("Antrean dibatalkan".into());
        }
        let title = plan.title();
        let lengths: Vec<_> = plan.items.iter().map(|item| u128::from(item.len)).collect();
        notify(done, bytes.get(), index, saved_total.get());
        match run_guarded(db, plan, ctrl, &mut gate, |n, _, delta| {
            bytes.set(bytes.get() + lengths[n - 1]);
            saved_total.set(saved_total.get() + i128::from(delta));
            notify(done + n, bytes.get(), index, saved_total.get())
        }) {
            Ok(n) => done += n,
            Err(e) if ctrl.load(Ordering::Acquire) == 2 => return Err(e),
            Err(e) => failures.push(format!("{title}: {e}")),
        }
    }
    if !failures.is_empty() {
        return Err(format!("Parsial · {}", failures.join(" | ")).into());
    }
    Ok(done)
}
/// O(1) in-memory owned/restorable check matching SQLite `files(owned=1)` against the
/// WOF entries already discovered during the current `catalog::inspect` walk (0 extra disk I/O).
/// Actual compression/decompression still performs full handle validation in `prepare()`.
pub fn managed_from_walk(
    db: &Connection,
    game_id: &str,
    wof_files: &[crate::catalog::WofEntry],
) -> Result<(bool, bool)> {
    use std::collections::HashMap;
    use std::os::windows::ffi::OsStringExt;
    let owned = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM files WHERE game=? AND owned=1)",
        [game_id],
        |r| r.get::<_, bool>(0),
    )?;
    if !owned {
        return Ok((false, false));
    }
    if wof_files.is_empty() {
        return Ok((true, false));
    }
    let by_fid: HashMap<&str, &crate::catalog::WofEntry> = wof_files
        .iter()
        .filter(|w| !w.fid.is_empty())
        .map(|w| (w.fid.as_str(), w))
        .collect();
    let mut stmt =
        db.prepare("SELECT rel,fid,logical,mtime,method FROM files WHERE game=? AND owned=1")?;
    let mut rows = stmt.query([game_id])?;
    while let Some(row) = rows.next()? {
        let b: Vec<u8> = row.get(0)?;
        let (chunks, tail) = b.as_chunks::<2>();
        if !tail.is_empty() {
            continue;
        }
        let words = chunks
            .iter()
            .map(|a| u16::from_le_bytes(*a))
            .collect::<Vec<_>>();
        let rel = PathBuf::from(std::ffi::OsString::from_wide(&words));
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let fid: String = row.get(1)?;
        let logical: i64 = row.get(2)?;
        let mtime: i64 = row.get(3)?;
        let method: Option<String> = row.get(4)?;
        if let Some(entry) = by_fid.get(fid.as_str())
            && entry.rel == rel
            && i64::try_from(entry.logical).ok() == Some(logical)
            && entry.mtime == mtime
            && method.as_deref() == Some(entry.method)
        {
            return Ok((true, true));
        }
    }
    Ok((true, false))
}

#[test]
fn managed_walk_parity() {
    let mut db = Connection::open_in_memory().unwrap();
    crate::store::migrate(&mut db).unwrap();
    db.execute_batch(
        "INSERT INTO games(id,root,title,aliases,status) VALUES('g1',x'0100','Alpha','[]','local');",
    )
    .unwrap();
    assert_eq!(managed_from_walk(&db, "g1", &[]).unwrap(), (false, false));
    let rel_bytes = bytes(Path::new("assets\\a.pak"));
    db.execute(
        "INSERT INTO files(game,fid,rel,logical,mtime,provider,method,owned,generation) VALUES('g1','1:0:9',?,1048576,42,'FILE','XPRESS8K',1,0)",
        [rel_bytes],
    )
    .unwrap();
    let entry = crate::catalog::WofEntry {
        rel: PathBuf::from("assets\\a.pak"),
        fid: "1:0:9".into(),
        logical: 1_048_576,
        mtime: 42,
        method: "XPRESS8K",
    };
    assert_eq!(
        managed_from_walk(&db, "g1", std::slice::from_ref(&entry)).unwrap(),
        (true, true)
    );
    let mut modified = entry;
    modified.mtime = 99;
    assert_eq!(
        managed_from_walk(&db, "g1", &[modified]).unwrap(),
        (true, false)
    );
}

#[allow(dead_code)]
pub fn managed(db: &Connection, root: &Path) -> Result<(bool, bool)> {
    let key = check_root(root)?;
    let owned = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM files WHERE game=? AND owned=1)",
        [&key],
        |r| r.get::<_, bool>(0),
    )?;
    if !owned {
        return Ok((false, false));
    }
    let mut stmt =
        db.prepare("SELECT rel,fid,logical,mtime,method FROM files WHERE game=? AND owned=1")?;
    let mut rows = stmt.query([key])?;
    use std::os::windows::ffi::OsStringExt;
    while let Some(row) = rows.next()? {
        let b: Vec<u8> = row.get(0)?;
        let (chunks, tail) = b.as_chunks::<2>();
        if !tail.is_empty() {
            continue;
        }
        let words = chunks
            .iter()
            .map(|a| u16::from_le_bytes(*a))
            .collect::<Vec<_>>();
        let rel = PathBuf::from(std::ffi::OsString::from_wide(&words));
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        if let Ok((_, item)) = checked(&root.join(rel))
            && item.id == row.get::<_, String>(1)?
            && i64::try_from(item.len)? == row.get::<_, i64>(2)?
            && item.time == row.get::<_, i64>(3)?
            && item.before == Some(row.get::<_, String>(4)?.as_str())
        {
            return Ok((true, true));
        }
    }
    Ok((true, false))
}
