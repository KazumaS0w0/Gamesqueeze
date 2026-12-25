use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[test]
fn manual_folder() {
    let temp = tempfile::tempdir().unwrap();
    let game = temp.path().join("遊戲");
    fs::create_dir(&game).unwrap();
    let file = game.join("base.pak");
    fs::write(&file, b"fixture").unwrap();
    assert!(manual(&file, &[]).is_err());
    assert!(manual(temp.path().ancestors().last().unwrap(), &[]).is_err());
    let canonical = game.canonicalize().unwrap();
    assert_eq!(manual(&game, &[]).unwrap(), canonical);
    assert!(manual(&game, std::slice::from_ref(&canonical)).is_err());
    assert!(manual(temp.path(), &[canonical]).is_err());
}

pub fn manual(p: &Path, roots: &[PathBuf]) -> Result<PathBuf, String> {
    if !p.is_absolute() || p.file_name().is_none() {
        return Err("Pilih satu folder, bukan seluruh drive".into());
    }
    let meta = p.symlink_metadata().map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
        return Err("Pilih folder game, bukan file atau tautan".into());
    }
    let dir = p.canonicalize().map_err(|e| e.to_string())?;
    crate::engine::check_root(&dir).map_err(|e| e.to_string())?;
    let key = PathBuf::from(dir.to_string_lossy().to_lowercase());
    for root in roots {
        let other = PathBuf::from(root.to_string_lossy().to_lowercase());
        if key == other {
            return Err("Folder ini sudah ada di Library".into());
        }
        if key.starts_with(&other) || other.starts_with(&key) {
            return Err("Folder bertumpang tindih dengan game di Library".into());
        }
    }
    Ok(dir)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WofEntry {
    pub rel: PathBuf,
    pub fid: String,
    pub logical: u64,
    pub mtime: i64,
    pub method: &'static str,
}

#[derive(Default, Debug, Clone)]
pub struct Game {
    pub id: String,
    pub title: String,
    pub platform: String,
    pub aliases: Vec<String>,
    pub app_id: Option<String>,
    pub build: Option<String>,
    pub drive: String,
    pub size: u128,
    pub allocated: u128,
    pub saved: u128,
    pub wof_logical: u128,
    pub wof_files: Vec<WofEntry>,
    pub managed: bool,
    pub restore: bool,
    pub update_info: crate::updates::UpdateInfo,
    pub ds: crate::direct_storage::Evidence,
    pub recent_jobs: Vec<String>,
    pub offline: bool,
    pub block_reason: Option<String>,
    pub samples: Vec<(u64, PathBuf)>,
    pub candidate_list: Vec<crate::estimate::Candidate>,
    pub estimate: Option<u128>,
    pub covered: u128,
    pub eligible: u128,
    pub candidates: usize,
    pub wof: usize,
    pub hints: Vec<String>,
    pub incomplete: bool,
    pub path: PathBuf,
}

fn dir_volume_and_id(path: &Path) -> Option<(u32, String)> {
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
    };
    let dir = fs::File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(dir.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    Some((
        info.dwVolumeSerialNumber,
        format!(
            "{}:{}:{}",
            info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
        ),
    ))
}

#[allow(dead_code)]
pub fn dir_identity(path: &Path) -> Option<String> {
    dir_volume_and_id(path).map(|(_, id)| id)
}

fn format_fid(vol_serial: u32, file_id: i64) -> String {
    let raw = file_id as u64;
    let hi = (raw >> 32) as u32;
    let lo = (raw & 0xFFFF_FFFF) as u32;
    format!("{vol_serial}:{hi}:{lo}")
}

struct FastDirEntry {
    name: OsString,
    attributes: u32,
    eof: u64,
    alloc: u64,
    mtime: i64,
    file_id: i64,
}

enum DirReadOutcome {
    Entries(Vec<FastDirEntry>),
    UnsupportedFs,
    Failed,
}

/// Enumerate an entire NTFS directory in 64 KiB batches via FileIdBothDirectoryInfo.
/// Returns attributes, logical size, default-stream allocation size, mtime, and 64-bit FileId
/// without opening any child file (avoiding per-file CreateFileW and AV minifilter hooks).
fn read_dir_fast(dir: &Path, buf: &mut [u64]) -> DirReadOutcome {
    use windows_sys::Win32::{
        Foundation::{
            ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES,
            ERROR_NOT_SUPPORTED, GetLastError,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, FileIdBothDirectoryInfo, GetFileInformationByHandleEx,
        },
    };
    let Ok(handle) = fs::File::options()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)
    else {
        return DirReadOutcome::Failed;
    };
    // Guard against TOCTOU junction swap on directory handle itself.
    if handle
        .metadata()
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    {
        return DirReadOutcome::Failed;
    }

    let mut entries = Vec::new();
    let buf_bytes = std::mem::size_of_val(buf);
    let min_entry_size = std::mem::size_of::<FILE_ID_BOTH_DIR_INFO>();
    let name_field_off = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    let mut first_batch = true;

    loop {
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle.as_raw_handle(),
                FileIdBothDirectoryInfo,
                buf.as_mut_ptr().cast(),
                buf_bytes as u32,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NO_MORE_FILES {
                return DirReadOutcome::Entries(entries);
            }
            if first_batch
                && matches!(
                    err,
                    ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION
                )
            {
                return DirReadOutcome::UnsupportedFs;
            }
            return DirReadOutcome::Failed;
        }
        first_batch = false;

        let base = buf.as_ptr().cast::<u8>();
        let mut offset = 0usize;
        while offset + min_entry_size <= buf_bytes {
            // Buffer is 8-byte aligned and NTFS aligns NextEntryOffset to 8 bytes;
            // use read_unaligned defensively.
            let info = unsafe {
                std::ptr::read_unaligned(base.add(offset).cast::<FILE_ID_BOTH_DIR_INFO>())
            };
            let name_bytes = info.FileNameLength as usize;
            if name_bytes.is_multiple_of(2)
                && offset
                    .checked_add(name_field_off)
                    .and_then(|v| v.checked_add(name_bytes))
                    .is_some_and(|end| end <= buf_bytes)
            {
                let units = name_bytes / 2;
                let wide = unsafe {
                    std::slice::from_raw_parts(
                        base.add(offset + name_field_off).cast::<u16>(),
                        units,
                    )
                };
                if wide != [b'.' as u16] && wide != [b'.' as u16, b'.' as u16] {
                    entries.push(FastDirEntry {
                        name: OsString::from_wide(wide),
                        attributes: info.FileAttributes,
                        eof: u64::try_from(info.EndOfFile).unwrap_or(0),
                        alloc: u64::try_from(info.AllocationSize).unwrap_or(0),
                        mtime: info.LastWriteTime,
                        file_id: info.FileId,
                    });
                }
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            let Some(next) = offset.checked_add(info.NextEntryOffset as usize) else {
                break;
            };
            if next <= offset || next >= buf_bytes {
                break;
            }
            offset = next;
        }
    }
}

pub fn merge_alias(games: &mut Vec<Game>, mut incoming: Game) {
    if !incoming.id.is_empty()
        && let Some(existing) = games.iter_mut().find(|g| g.id == incoming.id)
    {
        if !existing.aliases.contains(&incoming.platform) {
            existing.aliases.push(incoming.platform.clone());
            existing.platform = existing.aliases.join(" + ");
        }
        if existing.build.is_none() {
            existing.build = incoming.build;
        }
        if existing.app_id.is_none() {
            existing.app_id = incoming.app_id;
        }
        return;
    }
    if incoming.aliases.is_empty() && !incoming.platform.is_empty() {
        incoming.aliases.push(incoming.platform.clone());
    }
    games.push(incoming);
}

#[test]
fn h01_evidence() {
    let base = std::env::temp_dir().join(format!("gs-test-{}", std::process::id()));
    fs::create_dir(&base).unwrap();
    let bin = base.join("BIN");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("DStorage.dll"), b"foo").unwrap();
    fs::write(bin.join("dstorage.dll.bak"), b"b").unwrap();
    let g = inspect(&base);
    fs::remove_dir_all(base).unwrap();
    assert_eq!(g.hints, [r"BIN\DStorage.dll"]);
    assert_eq!(g.size, 4);
    assert!(!g.incomplete);
}

#[cfg(test)]
pub fn inspect(path: &Path) -> Game {
    inspect_with_exclusions(path, &[])
}

pub fn inspect_with_exclusions(path: &Path, excluded: &[String]) -> Game {
    inspect_with_exclusions_cancel(path, excluded, None)
}

pub fn inspect_with_exclusions_cancel(
    path: &Path,
    excluded: &[String],
    cancel: Option<&AtomicBool>,
) -> Game {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_SPARSE_FILE,
    };

    let (vol_serial, id) =
        dir_volume_and_id(path).unwrap_or_else(|| (0, path.to_string_lossy().into_owned()));
    let mut g = Game {
        id,
        path: path.to_owned(),
        drive: path
            .components()
            .next()
            .map(|v| {
                v.as_os_str()
                    .to_string_lossy()
                    .trim_start_matches(r"\\?\")
                    .to_owned()
            })
            .unwrap_or_default(),
        ..Default::default()
    };
    let check_path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    if let Err(err) = crate::engine::check_root(&check_path) {
        g.block_reason = Some(err.to_string());
    }

    let mut seen_fids: HashSet<i64> = HashSet::new();
    let mut stack: Vec<(PathBuf, PathBuf)> = vec![(path.to_owned(), PathBuf::new())];
    let mut dir_buf = vec![0u64; 8192]; // 64 KiB aligned buffer reused across directories

    while let Some((dir, rel_dir)) = stack.pop() {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            g.incomplete = true;
            return g;
        }
        let entries = match read_dir_fast(&dir, &mut dir_buf) {
            DirReadOutcome::Entries(list) => list,
            DirReadOutcome::UnsupportedFs => {
                // Non-NTFS fallback (e.g. exFAT/FAT32): use std::fs::read_dir without File::open
                match fs::read_dir(&dir) {
                    Ok(rd) => {
                        let mut fallback = Vec::new();
                        for item in rd {
                            let Ok(e) = item else {
                                g.incomplete = true;
                                continue;
                            };
                            let Ok(m) = e.path().symlink_metadata() else {
                                g.incomplete = true;
                                continue;
                            };
                            fallback.push(FastDirEntry {
                                name: e.file_name(),
                                attributes: m.file_attributes(),
                                eof: m.len(),
                                alloc: m.len(),
                                mtime: m.last_write_time() as i64,
                                file_id: 0,
                            });
                        }
                        fallback
                    }
                    Err(_) => {
                        g.incomplete = true;
                        continue;
                    }
                }
            }
            DirReadOutcome::Failed => {
                g.incomplete = true;
                continue;
            }
        };

        for entry in entries {
            let full = dir.join(&entry.name);
            let rel = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&entry.name)
            } else {
                rel_dir.join(&entry.name)
            };
            let attr = entry.attributes;
            let is_dir = (attr & FILE_ATTRIBUTE_DIRECTORY) != 0;

            if is_dir {
                if (attr & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_SPARSE_FILE)) != 0 {
                    g.incomplete = true;
                    continue;
                }
                stack.push((full, rel));
                continue;
            }

            // Hardlink deduplication via NTFS FileId without opening any file.
            if entry.file_id != 0 && !seen_fids.insert(entry.file_id) {
                continue;
            }

            // Explicit reparse/sparse attribute on a file (junction/symlink/sparse/unmasked WOF)
            if (attr & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_SPARSE_FILE)) != 0 {
                if (attr & FILE_ATTRIBUTE_OFFLINE) == 0
                    && let Ok(Some(method)) = crate::compact::probe(&full)
                {
                    let fid = if entry.file_id != 0 {
                        format_fid(vol_serial, entry.file_id)
                    } else {
                        String::new()
                    };
                    g.record_wof(&full, entry.eof, rel, fid, entry.mtime, method);
                    g.size += u128::from(entry.eof);
                    continue;
                }
                g.incomplete = true;
                continue;
            }

            // DirectStorage hint check (before size/eligibility filters, matching h01_evidence)
            if entry.name.to_str().is_some_and(|n| {
                ["dstorage.dll", "dstoragecore.dll"]
                    .iter()
                    .any(|h| n.eq_ignore_ascii_case(h))
            }) {
                g.hints.push(rel.display().to_string());
            }

            g.size += u128::from(entry.eof);

            // Offline cloud files: count logical size only, never probe or trigger hydration.
            if (attr & FILE_ATTRIBUTE_OFFLINE) != 0 {
                g.allocated += u128::from(entry.eof);
                continue;
            }

            // Zero-syscall WOF pre-filter: on NTFS, every WOF FILE external-backing file
            // stores compressed bytes in `:WofCompressedData:$DATA` with default stream
            // `AllocationSize == 0 < EndOfFile`, whereas plain files always have `alloc >= eof`.
            let maybe_wof = entry.alloc < entry.eof;
            let is_eligible = crate::engine::ordinary(attr)
                && crate::engine::eligible_with_exclusions(&rel, entry.eof, excluded);

            if maybe_wof {
                match crate::compact::probe(&full) {
                    Ok(Some(method)) => {
                        let fid = if entry.file_id != 0 {
                            format_fid(vol_serial, entry.file_id)
                        } else {
                            String::new()
                        };
                        g.record_wof(&full, entry.eof, rel, fid, entry.mtime, method);
                    }
                    Ok(None) => {
                        g.allocated += u128::from(entry.eof);
                        if is_eligible {
                            g.record_candidate(full, rel, entry.eof, entry.mtime);
                        }
                    }
                    Err(_) => {
                        if is_eligible {
                            g.incomplete = true;
                        } else {
                            g.allocated += u128::from(entry.eof);
                        }
                    }
                }
            } else {
                g.allocated += u128::from(entry.eof);
                if is_eligible {
                    g.record_candidate(full, rel, entry.eof, entry.mtime);
                }
            }
        }
    }
    g
}

impl Game {
    fn record_candidate(&mut self, path: PathBuf, rel: PathBuf, logical: u64, mtime: i64) {
        self.eligible += u128::from(logical);
        self.candidates += 1;
        if logical >= 1_048_576
            && (self.samples.len() < 8 || logical > self.samples.last().map_or(0, |x| x.0))
        {
            self.samples.push((logical, path.clone()));
            self.samples.sort_unstable_by(|a, b| b.cmp(a));
            self.samples.truncate(8);
        }
        self.candidate_list.push(crate::estimate::Candidate {
            path,
            rel: rel.display().to_string(),
            logical,
            mtime,
            wof: false,
        });
    }

    fn record_wof(
        &mut self,
        p: &Path,
        logical: u64,
        rel: PathBuf,
        fid: String,
        mtime: i64,
        method: &'static str,
    ) {
        self.wof += 1;
        self.wof_logical += u128::from(logical);
        let alloc = crate::compact::allocation(p);
        if let Some(a) = alloc {
            self.allocated += u128::from(a);
        }
        if let Some(s) = crate::metrics::saved(logical, alloc, true) {
            self.saved += u128::from(s);
        } else {
            self.incomplete = true;
        }
        self.wof_files.push(WofEntry {
            rel,
            fid,
            logical,
            mtime,
            method,
        });
    }
}

#[test]
fn b08_identity() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("SharedGame");
    fs::create_dir(&dir).unwrap();
    let mut a = inspect(&dir);
    a.title = "Shared".into();
    a.platform = "Steam".into();
    let mut b = inspect(&dir);
    b.title = "Shared".into();
    b.platform = "Manual".into();
    let mut list = Vec::new();
    merge_alias(&mut list, a);
    merge_alias(&mut list, b);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].platform, "Steam + Manual");
}

#[test]
fn b09_walk() {
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("a.pak");
    let b = t.path().join("b.pak");
    fs::write(&a, vec![1u8; 70000]).unwrap();
    fs::hard_link(&a, &b).unwrap();
    let g = inspect(t.path());
    assert_eq!(g.size, 70000);
    assert_eq!(g.candidates, 1);
}

#[test]
fn b09_fid_matches_handle() {
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("check.pak");
    fs::write(&p, vec![2u8; 70000]).unwrap();
    let (vol, _) = dir_volume_and_id(t.path()).unwrap();
    let mut buf = vec![0u64; 1024];
    let DirReadOutcome::Entries(entries) = read_dir_fast(t.path(), &mut buf) else {
        panic!("expected NTFS FileIdBothDirectoryInfo");
    };
    let fast_fid = format_fid(vol, entries[0].file_id);
    let f = fs::File::open(&p).unwrap();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    assert_ne!(
        unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) },
        0
    );
    let handle_fid = format!(
        "{}:{}:{}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    );
    assert_eq!(fast_fid, handle_fid);
}

#[test]
#[ignore = "NTFS"]
fn os_estimate() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("main.pak");
    let bytes = vec![33; 2097152];
    fs::write(&p, &bytes).unwrap();
    let mut g = inspect(t.path());
    g.analyze();
    assert_eq!(g.covered, 2097152);
    assert!(g.estimate.is_some_and(|n| n > 0 && n < g.size));
    assert_eq!(crate::compact::probe(&p).unwrap(), None);
    assert_eq!(fs::read(&p).unwrap(), bytes);
}

#[test]
#[ignore = "NTFS"]
fn os_scan_perf_and_accuracy() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    // Create 1,200 plain assets + 1 hardlink + 1 WOF asset + 1 DirectStorage hint
    let plain_dir = root.join("assets");
    fs::create_dir(&plain_dir).unwrap();
    let data70 = vec![5u8; 70_000];
    for i in 0..1200 {
        fs::write(plain_dir.join(format!("chunk_{i:04}.pak")), &data70).unwrap();
    }
    fs::hard_link(plain_dir.join("chunk_0000.pak"), plain_dir.join("dup.pak")).unwrap();
    let wof_file = root.join("compressed.pak");
    fs::write(&wof_file, vec![77u8; 1 << 20]).unwrap();
    {
        let f = fs::File::options()
            .read(true)
            .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
            .open(&wof_file)
            .unwrap();
        crate::engine::apply_wof_handle(&f, Some("XPRESS8K")).unwrap();
    }
    fs::write(root.join("dstorage.dll"), b"stub").unwrap();

    let start = std::time::Instant::now();
    let g = inspect(&root);
    let elapsed_ms = start.elapsed().as_millis();
    assert_eq!(g.candidates, 1200);
    assert_eq!(g.wof, 1);
    assert_eq!(g.wof_files.len(), 1);
    assert_eq!(g.wof_files[0].method, "XPRESS8K");
    assert!(g.saved > 0 && g.saved < (1 << 20));
    assert_eq!(g.hints, ["dstorage.dll"]);
    assert_eq!(g.size, 1200u128 * 70_000 + (1 << 20) + 4);
    assert!(!g.incomplete);
    println!("os_scan_perf_and_accuracy: 1202 files scanned in {elapsed_ms} ms");
}

impl Game {
    pub fn health(&self) -> crate::health::Health {
        crate::health::classify(
            self.offline || self.block_reason.is_some(),
            false,
            self.update_info.has_candidates(),
            self.wof,
            self.candidates,
            self.incomplete,
        )
    }

    pub fn ready_ignoring_ds(&self) -> bool {
        !self.offline
            && self.block_reason.is_none()
            && self.candidates > 0
            && !self.incomplete
            && self.path.to_str().is_some()
    }

    pub fn ready(&self) -> bool {
        self.ready_ignoring_ds() && self.hints.is_empty() && self.ds.doc.is_none()
    }

    #[cfg(test)]
    pub fn analyze(&mut self) {
        self.analyze_with("XPRESS8K", &std::sync::atomic::AtomicBool::new(false));
    }

    pub fn analyze_with(&mut self, method: &'static str, cancel: &std::sync::atomic::AtomicBool) {
        self.covered = 0;
        self.estimate = None;
        if !self.ready() {
            return;
        }
        if let Some(res) = crate::estimate::analyze_candidates(&self.candidate_list, method, cancel)
        {
            self.covered = res.covered;
            self.estimate = Some(res.potential);
        }
    }
}
