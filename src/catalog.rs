use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsString,
    fs,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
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
    pub candidate_list: Arc<Vec<crate::estimate::Candidate>>,
    pub estimate: Option<u128>,
    pub estimate_checked: bool,
    pub covered: u128,
    pub eligible: u128,
    pub candidates: usize,
    pub skipped_incompressible: usize,
    pub wof: usize,
    pub hints: Vec<String>,
    pub incomplete: bool,
    pub issues: Vec<String>,
    pub issue_count: usize,
    pub path: PathBuf,
    pub icon_exe: Option<PathBuf>,
    pub launch_exe: Option<PathBuf>,
    pub engine_hint: String,
    pub custom_root: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WalkStats {
    pub dirs: usize,
    pub files: usize,
    pub wof_cache_hits: usize,
    pub wof_cache_misses: usize,
}

pub struct InspectOutcome {
    pub game: Game,
    pub wof_delta: crate::store::WofCacheDelta,
    pub wof_skipped_delta: crate::store::WofSkippedDelta,
    pub stats: WalkStats,
}

pub(crate) fn dir_volume_and_id(path: &Path) -> Option<(u32, String)> {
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
    ctime: i64,
    file_id: i64,
}

enum DirReadOutcome {
    Entries(Vec<FastDirEntry>),
    UnsupportedFs,
    Failed,
}

/// Enumerate an entire NTFS directory in 64 KiB batches via FileIdBothDirectoryInfo.
/// Returns attributes, logical size, default-stream allocation size, mtime, ctime, and 64-bit FileId
/// without opening any child file (avoiding per-file CreateFileW and AV minifilter hooks).
fn read_dir_fast(dir: &Path, buf: &mut [u64]) -> DirReadOutcome {
    use windows_sys::Win32::{
        Foundation::{
            ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES,
            ERROR_NOT_SUPPORTED, GetLastError,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo,
            FileIdBothDirectoryInfo, GetFileInformationByHandleEx,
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
    // Guard against TOCTOU junction swap on directory handle via lightweight FileAttributeTagInfo.
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileAttributeTagInfo,
            (&raw mut tag).cast(),
            std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } != 0
        && (tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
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
                        ctime: info.ChangeTime,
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
        if existing.launch_exe.is_none() {
            existing.launch_exe = incoming.launch_exe;
        }
        if existing.icon_exe.is_none() {
            existing.icon_exe = incoming.icon_exe;
        }
        if existing.engine_hint.is_empty() && !incoming.engine_hint.is_empty() {
            existing.engine_hint = incoming.engine_hint;
        }
        existing.custom_root |= incoming.custom_root;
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
    assert!(g.issues.is_empty());
    assert_eq!(g.issue_count, 0);
}

#[test]
fn k07_partial_issue_capture() {
    let missing = std::env::temp_dir().join(format!("gs-missing-{}", std::process::id()));
    let _ = fs::remove_dir_all(&missing);
    let g = inspect(&missing);
    assert!(g.incomplete);
    assert_eq!(g.issue_count, 1);
    assert_eq!(g.issues.len(), 1);
}

#[cfg(test)]
pub fn inspect(path: &Path) -> Game {
    inspect_with_exclusions(path, &[])
}

#[cfg(test)]
pub fn inspect_with_exclusions(path: &Path, excluded: &[String]) -> Game {
    inspect_with_cache(path, excluded, None, None, None, "LZX", false, 1, None).game
}

const MAX_ISSUES_PER_GAME: usize = 10;

#[derive(Default)]
struct WalkAcc {
    size: u128,
    allocated: u128,
    saved: u128,
    wof_logical: u128,
    wof: usize,
    eligible: u128,
    candidates: usize,
    skipped_incompressible: usize,
    incomplete: bool,
    issues: Vec<String>,
    issue_count: usize,
    wof_files: Vec<WofEntry>,
    samples: Vec<(u64, PathBuf)>,
    candidate_list: Vec<crate::estimate::Candidate>,
    hints: Vec<String>,
    exes: Vec<(PathBuf, PathBuf, u64)>,
    upserts: Vec<(i64, crate::store::WofCacheEntry)>,
    seen_cache_fids: Vec<i64>,
    skipped_upgrades: Vec<crate::store::WofSkippedEntry>,
    seen_skipped_fids: Vec<String>,
    stats: WalkStats,
}

impl WalkAcc {
    fn is_known_incompressible(
        &mut self,
        vol_serial: u32,
        entry: &FastDirEntry,
        wof_skipped: Option<&HashMap<(u32, i64), crate::store::WofSkippedEntry>>,
        skip_method: &str,
    ) -> bool {
        if entry.file_id == 0 {
            return false;
        }
        let Some(cached) = wof_skipped.and_then(|m| m.get(&(vol_serial, entry.file_id))) else {
            return false;
        };
        let unchanged = if cached.is_legacy() {
            crate::store::filetime_to_unix_secs(entry.mtime)
                .is_some_and(|u| u <= cached.recorded_at)
        } else {
            u64::try_from(cached.logical).ok() == Some(entry.eof) && cached.mtime == entry.mtime
        };
        if !unchanged {
            return false;
        }
        self.seen_skipped_fids.push(cached.fid.clone());
        if cached.is_legacy() {
            self.skipped_upgrades.push(crate::store::WofSkippedEntry {
                fid: cached.fid.clone(),
                logical: i64::try_from(entry.eof).unwrap_or(i64::MAX),
                mtime: entry.mtime,
                method: cached.method,
                recorded_at: cached.recorded_at,
            });
        }
        if !cached.matches_file(entry.eof, entry.mtime, skip_method) {
            return false;
        }
        self.skipped_incompressible += 1;
        true
    }
    fn record_issue(&mut self, make_msg: impl FnOnce() -> String) {
        self.incomplete = true;
        self.issue_count += 1;
        if self.issues.len() < MAX_ISSUES_PER_GAME {
            self.issues.push(make_msg());
        }
    }

    fn record_candidate(&mut self, full: PathBuf, rel: PathBuf, logical: u64, mtime: i64) {
        self.eligible += u128::from(logical);
        self.candidates += 1;
        if logical >= 1_048_576
            && (self.samples.len() < 8 || logical > self.samples.last().map_or(0, |x| x.0))
        {
            self.samples.push((logical, full));
            self.samples.sort_unstable_by(|a, b| b.cmp(a));
            self.samples.truncate(8);
        }
        self.candidate_list.push(crate::estimate::Candidate {
            rel: rel.display().to_string(),
            logical,
            mtime,
            wof: false,
        });
    }

    fn record_wof_measured(
        &mut self,
        logical: u64,
        alloc: Option<u64>,
        rel: PathBuf,
        fid: String,
        mtime: i64,
        method: &'static str,
    ) {
        self.wof += 1;
        self.wof_logical += u128::from(logical);
        if let Some(a) = alloc {
            self.allocated += u128::from(a);
        }
        if let Some(s) = crate::metrics::saved(logical, alloc, true) {
            self.saved += u128::from(s);
        } else {
            let rel_disp = rel.display().to_string();
            self.record_issue(|| format!("Ukuran alokasi WOF tidak terbaca: {rel_disp}"));
        }
        self.wof_files.push(WofEntry {
            rel,
            fid,
            logical,
            mtime,
            method,
        });
    }

    fn merge(&mut self, mut other: WalkAcc) {
        self.size += other.size;
        self.allocated += other.allocated;
        self.saved += other.saved;
        self.wof_logical += other.wof_logical;
        self.wof += other.wof;
        self.eligible += other.eligible;
        self.candidates += other.candidates;
        self.skipped_incompressible += other.skipped_incompressible;
        self.incomplete |= other.incomplete;
        self.issue_count += other.issue_count;
        for issue in other.issues {
            if self.issues.len() >= MAX_ISSUES_PER_GAME {
                break;
            }
            self.issues.push(issue);
        }
        self.wof_files.append(&mut other.wof_files);
        self.candidate_list.append(&mut other.candidate_list);
        self.hints.append(&mut other.hints);
        for exe in other.exes {
            if self.exes.len() < 32 {
                self.exes.push(exe);
            }
        }
        self.upserts.append(&mut other.upserts);
        self.seen_cache_fids.append(&mut other.seen_cache_fids);
        self.skipped_upgrades.append(&mut other.skipped_upgrades);
        self.seen_skipped_fids.append(&mut other.seen_skipped_fids);
        self.stats.dirs += other.stats.dirs;
        self.stats.files += other.stats.files;
        self.stats.wof_cache_hits += other.stats.wof_cache_hits;
        self.stats.wof_cache_misses += other.stats.wof_cache_misses;
        for s in other.samples {
            if self.samples.len() < 8 || s.0 > self.samples.last().map_or(0, |x| x.0) {
                self.samples.push(s);
                self.samples.sort_unstable_by(|a, b| b.cmp(a));
                self.samples.truncate(8);
            }
        }
    }
}

fn read_dir_entries(
    dir: &Path,
    rel_dir: &Path,
    buf: &mut [u64],
    acc: &mut WalkAcc,
) -> Option<Vec<FastDirEntry>> {
    match read_dir_fast(dir, buf) {
        DirReadOutcome::Entries(list) => Some(list),
        DirReadOutcome::UnsupportedFs => match fs::read_dir(dir) {
            Ok(rd) => {
                let mut fallback = Vec::new();
                for item in rd {
                    let Ok(e) = item else {
                        acc.record_issue(|| {
                            format!("Entri folder tidak terbaca: {}", rel_dir.display())
                        });
                        continue;
                    };
                    let Ok(m) = e.path().symlink_metadata() else {
                        acc.record_issue(|| {
                            format!(
                                "Metadata file tidak terbaca: {}",
                                rel_dir.join(e.file_name()).display()
                            )
                        });
                        continue;
                    };
                    fallback.push(FastDirEntry {
                        name: e.file_name(),
                        attributes: m.file_attributes(),
                        eof: m.len(),
                        alloc: m.len(),
                        mtime: m.last_write_time() as i64,
                        ctime: m.last_write_time() as i64,
                        file_id: 0,
                    });
                }
                Some(fallback)
            }
            Err(e) => {
                acc.record_issue(|| {
                    let loc = if rel_dir.as_os_str().is_empty() {
                        dir.display().to_string()
                    } else {
                        rel_dir.display().to_string()
                    };
                    format!("Gagal membaca folder: {loc} ({e})")
                });
                None
            }
        },
        DirReadOutcome::Failed => {
            acc.record_issue(|| {
                let loc = if rel_dir.as_os_str().is_empty() {
                    dir.display().to_string()
                } else {
                    rel_dir.display().to_string()
                };
                format!("Folder tidak dapat dibuka atau merupakan tautan/junction: {loc}")
            });
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn process_dir_entries(
    dir: &Path,
    rel_dir: &Path,
    dir_excluded: bool,
    entries: Vec<FastDirEntry>,
    keep_mask: Option<&[bool]>,
    vol_serial: u32,
    excluded: &[String],
    wof_cache: Option<&HashMap<i64, crate::store::WofCacheEntry>>,
    wof_skipped: Option<&HashMap<(u32, i64), crate::store::WofSkippedEntry>>,
    skip_method: &str,
    acc: &mut WalkAcc,
    subdirs: &mut Vec<(PathBuf, PathBuf, bool)>,
) {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE,
    };

    let make_rel = |name: &OsString| -> PathBuf {
        if rel_dir.as_os_str().is_empty() {
            PathBuf::from(name)
        } else {
            rel_dir.join(name)
        }
    };

    for (i, entry) in entries.into_iter().enumerate() {
        let attr = entry.attributes;
        if (attr & FILE_ATTRIBUTE_DIRECTORY) != 0 {
            let child_excluded = dir_excluded || crate::engine::segment_excluded(&entry.name);
            if (attr & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_SPARSE_FILE)) != 0 {
                if !child_excluded {
                    acc.record_issue(|| {
                        format!(
                            "Folder junction/reparse dilewati: {}",
                            make_rel(&entry.name).display()
                        )
                    });
                }
                continue;
            }
            subdirs.push((dir.join(&entry.name), make_rel(&entry.name), child_excluded));
            continue;
        }

        if keep_mask.is_some_and(|m| !m[i]) {
            continue;
        }
        acc.stats.files += 1;

        // Explicit reparse/sparse attribute on a file (junction/symlink/sparse/unmasked WOF)
        if (attr & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_SPARSE_FILE)) != 0 {
            if (attr & FILE_ATTRIBUTE_OFFLINE) == 0 {
                if entry.file_id != 0
                    && let Some(cached) = wof_cache.and_then(|c| c.get(&entry.file_id))
                    && cached.logical == entry.eof
                    && cached.mtime == entry.mtime
                    && cached.ctime == entry.ctime
                {
                    acc.stats.wof_cache_hits += 1;
                    acc.seen_cache_fids.push(entry.file_id);
                    if let Some(method) = cached.method {
                        let fid = format_fid(vol_serial, entry.file_id);
                        acc.record_wof_measured(
                            entry.eof,
                            Some(cached.allocated),
                            make_rel(&entry.name),
                            fid,
                            entry.mtime,
                            method,
                        );
                        acc.size += u128::from(entry.eof);
                        continue;
                    }
                    if !dir_excluded {
                        acc.record_issue(|| {
                            format!(
                                "File reparse/sparse dilewati: {}",
                                make_rel(&entry.name).display()
                            )
                        });
                    }
                    continue;
                }
                acc.stats.wof_cache_misses += 1;
                let full = dir.join(&entry.name);
                if let Ok(Some((method, alloc))) = crate::compact::probe_and_alloc(&full) {
                    let fid = if entry.file_id != 0 {
                        if let Some(a) = alloc {
                            acc.upserts.push((
                                entry.file_id,
                                crate::store::WofCacheEntry {
                                    logical: entry.eof,
                                    mtime: entry.mtime,
                                    ctime: entry.ctime,
                                    method: Some(method),
                                    allocated: a,
                                },
                            ));
                            acc.seen_cache_fids.push(entry.file_id);
                        }
                        format_fid(vol_serial, entry.file_id)
                    } else {
                        String::new()
                    };
                    acc.record_wof_measured(
                        entry.eof,
                        alloc,
                        make_rel(&entry.name),
                        fid,
                        entry.mtime,
                        method,
                    );
                    acc.size += u128::from(entry.eof);
                    continue;
                }
            }
            if !dir_excluded {
                acc.record_issue(|| {
                    format!(
                        "File reparse/sparse dilewati: {}",
                        make_rel(&entry.name).display()
                    )
                });
            }
            continue;
        }

        // DirectStorage hint check directly on filename (ignores redist/tools/mods/excluded dirs)
        if let Some(n) = entry.name.to_str() {
            if !dir_excluded && crate::direct_storage::is_runtime_ds_path(rel_dir, n) {
                acc.hints.push(make_rel(&entry.name).display().to_string());
            } else if acc.exes.len() < 32
                && n.len() > 4
                && n[n.len() - 4..].eq_ignore_ascii_case(".exe")
            {
                let depth = rel_dir.components().count();
                if depth <= 3 && !crate::icons::is_helper_exe(&n.to_ascii_lowercase()) {
                    acc.exes
                        .push((dir.join(&entry.name), make_rel(&entry.name), entry.eof));
                }
            }
        }

        acc.size += u128::from(entry.eof);

        // Offline cloud files: count logical size only, never probe or trigger hydration.
        if (attr & FILE_ATTRIBUTE_OFFLINE) != 0 {
            acc.allocated += u128::from(entry.eof);
            continue;
        }

        // Zero-syscall WOF pre-filter: plain non-sparse NTFS files always have
        // AllocationSize >= EndOfFile; WOF FILE backing has AllocationSize < EndOfFile
        // (typically 0) and never sets FILE_ATTRIBUTE_COMPRESSED (NTFS LZNT1).
        let maybe_wof =
            entry.alloc < entry.eof && entry.eof > 0 && (attr & FILE_ATTRIBUTE_COMPRESSED) == 0;
        let is_eligible = crate::engine::ordinary(attr)
            && crate::engine::file_eligible_fast(&entry.name, entry.eof, dir_excluded, excluded);

        if maybe_wof {
            // Fast path: persistent SQLite WOF cache hit keyed by (fid, logical, mtime, ctime) -> 0 syscalls!
            if entry.file_id != 0
                && let Some(cached) = wof_cache.and_then(|c| c.get(&entry.file_id))
                && cached.logical == entry.eof
                && cached.mtime == entry.mtime
                && cached.ctime == entry.ctime
            {
                acc.stats.wof_cache_hits += 1;
                acc.seen_cache_fids.push(entry.file_id);
                if let Some(method) = cached.method {
                    let fid = format_fid(vol_serial, entry.file_id);
                    acc.record_wof_measured(
                        entry.eof,
                        Some(cached.allocated),
                        make_rel(&entry.name),
                        fid,
                        entry.mtime,
                        method,
                    );
                } else {
                    acc.allocated += u128::from(entry.eof);
                    if is_eligible
                        && !acc.is_known_incompressible(
                            vol_serial,
                            &entry,
                            wof_skipped,
                            skip_method,
                        )
                    {
                        acc.record_candidate(
                            dir.join(&entry.name),
                            make_rel(&entry.name),
                            entry.eof,
                            entry.mtime,
                        );
                    }
                }
                continue;
            }

            // Cold miss: single metadata-only FILE_READ_ATTRIBUTES handle (FSCTL_GET_EXTERNAL_BACKING + FileCompressionInfo)
            acc.stats.wof_cache_misses += 1;
            let full = dir.join(&entry.name);
            match crate::compact::probe_and_alloc(&full) {
                Ok(Some((method, alloc))) => {
                    let fid = if entry.file_id != 0 {
                        if let Some(a) = alloc {
                            acc.upserts.push((
                                entry.file_id,
                                crate::store::WofCacheEntry {
                                    logical: entry.eof,
                                    mtime: entry.mtime,
                                    ctime: entry.ctime,
                                    method: Some(method),
                                    allocated: a,
                                },
                            ));
                            acc.seen_cache_fids.push(entry.file_id);
                        }
                        format_fid(vol_serial, entry.file_id)
                    } else {
                        String::new()
                    };
                    acc.record_wof_measured(
                        entry.eof,
                        alloc,
                        make_rel(&entry.name),
                        fid,
                        entry.mtime,
                        method,
                    );
                }
                Ok(None) => {
                    if entry.file_id != 0 {
                        acc.upserts.push((
                            entry.file_id,
                            crate::store::WofCacheEntry {
                                logical: entry.eof,
                                mtime: entry.mtime,
                                ctime: entry.ctime,
                                method: None,
                                allocated: entry.eof,
                            },
                        ));
                        acc.seen_cache_fids.push(entry.file_id);
                    }
                    acc.allocated += u128::from(entry.eof);
                    if is_eligible
                        && !acc.is_known_incompressible(
                            vol_serial,
                            &entry,
                            wof_skipped,
                            skip_method,
                        )
                    {
                        acc.record_candidate(full, make_rel(&entry.name), entry.eof, entry.mtime);
                    }
                }
                Err(e) => {
                    if is_eligible {
                        acc.record_issue(|| {
                            format!(
                                "Gagal periksa WOF pada {}: {e}",
                                make_rel(&entry.name).display()
                            )
                        });
                    } else {
                        acc.allocated += u128::from(entry.eof);
                    }
                }
            }
        } else {
            acc.allocated += u128::from(entry.eof);
            if is_eligible
                && !acc.is_known_incompressible(vol_serial, &entry, wof_skipped, skip_method)
            {
                acc.record_candidate(
                    dir.join(&entry.name),
                    make_rel(&entry.name),
                    entry.eof,
                    entry.mtime,
                );
            }
        }
    }
}

fn compute_stale_cache_fids(
    incomplete: bool,
    wof_cache: Option<&HashMap<i64, crate::store::WofCacheEntry>>,
    seen_cache_fids: &[i64],
) -> Vec<i64> {
    let mut stale_fids = Vec::new();
    if !incomplete
        && let Some(prev) = wof_cache
        && !prev.is_empty()
    {
        let seen_set: HashSet<i64> = seen_cache_fids.iter().copied().collect();
        for &fid in prev.keys() {
            if !seen_set.contains(&fid) {
                stale_fids.push(fid);
            }
        }
    }
    stale_fids
}

fn compute_stale_skipped_fids(
    incomplete: bool,
    wof_skipped: Option<&HashMap<(u32, i64), crate::store::WofSkippedEntry>>,
    seen_skipped_fids: &[String],
) -> Vec<String> {
    let mut stale_skipped_fids = Vec::new();
    if !incomplete
        && let Some(prev) = wof_skipped
        && !prev.is_empty()
    {
        let seen_set: HashSet<&str> = seen_skipped_fids.iter().map(String::as_str).collect();
        for entry in prev.values() {
            if !seen_set.contains(entry.fid.as_str()) {
                stale_skipped_fids.push(entry.fid.clone());
            }
        }
    }
    stale_skipped_fids
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn inspect_with_cache(
    path: &Path,
    excluded: &[String],
    validator: Option<&crate::engine::ScanRootValidator>,
    wof_cache: Option<&HashMap<i64, crate::store::WofCacheEntry>>,
    wof_skipped: Option<&HashMap<(u32, i64), crate::store::WofSkippedEntry>>,
    skip_method: &str,
    is_hdd: bool,
    intra_threads: usize,
    cancel: Option<&AtomicBool>,
) -> InspectOutcome {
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
    if let Some(v) = validator {
        if let Err(err) = v.check_canonical(path) {
            g.block_reason = Some(err.to_owned());
        }
    } else {
        let check_path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        if let Err(err) = crate::engine::check_root(&check_path) {
            g.block_reason = Some(err.to_string());
        }
    }

    let mut acc = WalkAcc::default();
    let mut seen_fids: HashSet<i64> = HashSet::new();
    let mut queue: VecDeque<(PathBuf, PathBuf, bool)> = VecDeque::new();
    queue.push_back((path.to_owned(), PathBuf::new(), false));
    let mut dir_buf = vec![0u64; 8192]; // 64 KiB aligned buffer
    let mut local_subdirs = Vec::new();
    let use_parallel_ssd = !is_hdd && intra_threads > 1;
    let mut warm_dirs = 0usize;

    // Seed pass (or full walk for HDD / single-threaded mode).
    while let Some((dir, rel_dir, dir_excluded)) = queue.pop_front() {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            acc.incomplete = true;
            break;
        }
        acc.stats.dirs += 1;
        let Some(entries) = read_dir_entries(&dir, &rel_dir, &mut dir_buf, &mut acc) else {
            continue;
        };
        let keep_mask: Vec<bool> = entries
            .iter()
            .map(|e| {
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
                if (e.attributes & FILE_ATTRIBUTE_DIRECTORY) != 0 {
                    true
                } else {
                    e.file_id == 0 || seen_fids.insert(e.file_id)
                }
            })
            .collect();
        local_subdirs.clear();
        process_dir_entries(
            &dir,
            &rel_dir,
            dir_excluded,
            entries,
            Some(&keep_mask),
            vol_serial,
            excluded,
            wof_cache,
            wof_skipped,
            skip_method,
            &mut acc,
            &mut local_subdirs,
        );
        for sub in local_subdirs.drain(..) {
            queue.push_back(sub);
        }
        warm_dirs += 1;
        if use_parallel_ssd && queue.len() >= intra_threads * 2 && warm_dirs >= 2 {
            break;
        }
    }

    // Intra-game parallel subtree walk on SSD when a game has plenty of remaining subdirectories.
    if use_parallel_ssd && !queue.is_empty() {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            acc.incomplete = true;
        } else {
            struct SharedQueue {
                q: VecDeque<(PathBuf, PathBuf, bool)>,
                active: usize,
            }
            struct ActiveGuard<'a> {
                sq: &'a Mutex<SharedQueue>,
                cv: &'a Condvar,
                disarmed: bool,
            }
            impl Drop for ActiveGuard<'_> {
                fn drop(&mut self) {
                    if !self.disarmed {
                        let mut st = self.sq.lock().unwrap_or_else(|e| e.into_inner());
                        st.active = st.active.saturating_sub(1);
                        self.cv.notify_all();
                    }
                }
            }
            let sq = Mutex::new(SharedQueue {
                q: queue,
                active: 0,
            });
            let cv = Condvar::new();
            let shared_fids = Mutex::new(seen_fids);
            let merged = Mutex::new(acc);
            let was_cancelled = AtomicBool::new(false);

            std::thread::scope(|scope| {
                for _ in 0..intra_threads {
                    scope.spawn(|| {
                        let mut buf = vec![0u64; 8192];
                        let mut local = WalkAcc::default();
                        let mut subs = Vec::new();
                        let mut mask = Vec::new();
                        loop {
                            let task = {
                                let mut st = sq.lock().unwrap_or_else(|e| e.into_inner());
                                loop {
                                    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                                        was_cancelled.store(true, Ordering::Release);
                                        cv.notify_all();
                                        break None;
                                    }
                                    if let Some(item) = st.q.pop_front() {
                                        st.active += 1;
                                        break Some(item);
                                    }
                                    if st.active == 0 {
                                        break None;
                                    }
                                    st = cv.wait(st).unwrap_or_else(|e| e.into_inner());
                                }
                            };
                            let Some((dir, rel_dir, dir_excluded)) = task else {
                                break;
                            };
                            let mut active_guard = ActiveGuard {
                                sq: &sq,
                                cv: &cv,
                                disarmed: false,
                            };
                            local.stats.dirs += 1;
                            if let Some(entries) =
                                read_dir_entries(&dir, &rel_dir, &mut buf, &mut local)
                            {
                                // Batch FileId deduplication ONCE per directory (zero per-file lock contention).
                                mask.clear();
                                mask.reserve(entries.len());
                                {
                                    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
                                    let mut fids =
                                        shared_fids.lock().unwrap_or_else(|e| e.into_inner());
                                    for e in &entries {
                                        if (e.attributes & FILE_ATTRIBUTE_DIRECTORY) != 0 {
                                            mask.push(true);
                                        } else {
                                            mask.push(e.file_id == 0 || fids.insert(e.file_id));
                                        }
                                    }
                                }
                                subs.clear();
                                process_dir_entries(
                                    &dir,
                                    &rel_dir,
                                    dir_excluded,
                                    entries,
                                    Some(&mask),
                                    vol_serial,
                                    excluded,
                                    wof_cache,
                                    wof_skipped,
                                    skip_method,
                                    &mut local,
                                    &mut subs,
                                );
                            }
                            let mut st = sq.lock().unwrap_or_else(|e| e.into_inner());
                            let added = !subs.is_empty();
                            for sub in subs.drain(..) {
                                st.q.push_back(sub);
                            }
                            st.active = st.active.saturating_sub(1);
                            active_guard.disarmed = true;
                            if added
                                || (st.q.is_empty() && st.active == 0)
                                || was_cancelled.load(Ordering::Acquire)
                            {
                                cv.notify_all();
                            }
                        }
                        if was_cancelled.load(Ordering::Acquire) {
                            local.incomplete = true;
                        }
                        merged
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .merge(local);
                    });
                }
            });
            acc = merged.into_inner().unwrap_or_else(|e| e.into_inner());
            if was_cancelled.load(Ordering::Acquire) {
                acc.incomplete = true;
            }
        }
    }

    // Compute stale wof_cache and wof_skipped fids whenever the walk completed cleanly.
    let stale_fids = compute_stale_cache_fids(acc.incomplete, wof_cache, &acc.seen_cache_fids);
    let stale_skipped_fids =
        compute_stale_skipped_fids(acc.incomplete, wof_skipped, &acc.seen_skipped_fids);

    acc.hints.sort();
    g.size = acc.size;
    g.allocated = acc.allocated;
    g.saved = acc.saved;
    g.wof_logical = acc.wof_logical;
    g.wof = acc.wof;
    g.eligible = acc.eligible;
    g.candidates = acc.candidates;
    g.skipped_incompressible = acc.skipped_incompressible;
    g.incomplete = acc.incomplete;
    g.issues = acc.issues;
    g.issue_count = acc.issue_count;
    g.wof_files = acc.wof_files;
    g.samples = acc.samples;
    g.candidate_list = Arc::new(acc.candidate_list);
    g.hints = acc.hints;
    g.icon_exe = crate::icons::pick_best_exe(&acc.exes);

    InspectOutcome {
        game: g,
        wof_delta: crate::store::WofCacheDelta {
            upserts: acc.upserts,
            stale_fids,
        },
        wof_skipped_delta: crate::store::WofSkippedDelta {
            upserts: acc.skipped_upgrades,
            stale_fids: stale_skipped_fids,
        },
        stats: acc.stats,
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

    pub fn is_direct_storage(&self) -> bool {
        !self.hints.is_empty() || self.ds.doc.is_some()
    }

    pub fn ready_ignoring_ds(&self) -> bool {
        !self.offline
            && self.block_reason.is_none()
            && self.candidates > 0
            && self.path.to_str().is_some()
    }

    pub fn ready(&self) -> bool {
        self.ready_ignoring_ds() && !self.is_direct_storage()
    }

    #[cfg(test)]
    pub fn analyze(&mut self) {
        self.analyze_with("XPRESS8K", 8, &std::sync::atomic::AtomicBool::new(false));
    }

    #[cfg(test)]
    pub fn analyze_with(
        &mut self,
        method: &'static str,
        max_samples: usize,
        cancel: &std::sync::atomic::AtomicBool,
    ) {
        self.covered = 0;
        self.estimate = None;
        if !self.ready() {
            return;
        }
        if let Some(res) = crate::estimate::analyze_candidates(
            &self.path,
            &self.candidate_list,
            method,
            max_samples,
            cancel,
        ) {
            self.covered = res.covered;
            self.estimate = Some(res.potential);
        }
    }
}

#[test]
#[ignore = "NTFS"]
fn os_wof_single_handle_and_cache() {
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    // Create 60 WOF files across 6 subdirs to test both intra-game SSD parallel walk & WOF cache
    let payload: Vec<u8> = (0..(128 * 1024))
        .map(|i| ((i / 17) ^ (i % 29)) as u8)
        .collect();
    let mut wof_paths = Vec::new();
    for d in 0..6 {
        let sub = root.join(format!("dir_{d}"));
        fs::create_dir(&sub).unwrap();
        for f in 0..10 {
            let p = sub.join(format!("asset_{f:02}.pak"));
            fs::write(&p, &payload).unwrap();
            let fh = fs::File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&p)
                .unwrap();
            crate::engine::apply_wof_handle(&fh, Some("XPRESS8K")).unwrap();
            wof_paths.push(p);
        }
    }

    // Verify single-handle probe_and_alloc matches legacy probe + allocation byte-for-byte
    let first = &wof_paths[0];
    let (m_fast, a_fast) = crate::compact::probe_and_alloc(first).unwrap().unwrap();
    assert_eq!(m_fast, crate::compact::probe(first).unwrap().unwrap());
    assert_eq!(a_fast, crate::compact::allocation(first));

    // Pass 1 (cold): all 60 WOF files probed, cache populated
    let mut db = rusqlite::Connection::open_in_memory().unwrap();
    crate::store::migrate(&mut db).unwrap();
    let cold = inspect_with_cache(&root, &[], None, None, None, "XPRESS8K", false, 4, None);
    assert_eq!(cold.game.wof, 60);
    assert_eq!(cold.stats.wof_cache_hits, 0);
    assert_eq!(cold.stats.wof_cache_misses, 60);
    assert_eq!(cold.wof_delta.upserts.len(), 60);
    assert!(!cold.game.incomplete);

    let gid = cold.game.id.clone();
    crate::store::save_scan_batch(
        &mut db,
        std::slice::from_ref(&cold.game),
        &[(gid.clone(), cold.wof_delta)],
        &[],
        1,
        false,
    )
    .unwrap();

    // Pass 2 (warm): 100% cache hit, 0 WOF probe misses, identical metrics!
    let cache = crate::store::load_all_wof_cache(&db);
    let warm = inspect_with_cache(
        &root,
        &[],
        None,
        cache.get(&gid),
        None,
        "XPRESS8K",
        false,
        4,
        None,
    );
    assert_eq!(warm.game.wof, 60);
    assert_eq!(warm.game.saved, cold.game.saved);
    assert_eq!(warm.game.allocated, cold.game.allocated);
    assert_eq!(warm.stats.wof_cache_hits, 60);
    assert_eq!(warm.stats.wof_cache_misses, 0);
    assert!(warm.wof_delta.upserts.is_empty());
    assert!(warm.wof_delta.stale_fids.is_empty());

    // Pass 3: decompress 1 file -> ChangeTime + AllocationSize change immediately invalidates it
    std::thread::sleep(std::time::Duration::from_millis(25));
    {
        let fh = fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(first)
            .unwrap();
        crate::engine::apply_wof_handle(&fh, None).unwrap();
    }
    let after = inspect_with_cache(
        &root,
        &[],
        None,
        cache.get(&gid),
        None,
        "XPRESS8K",
        false,
        4,
        None,
    );
    assert_eq!(after.game.wof, 59);
    assert_eq!(after.game.candidates, 1);
    assert_eq!(after.stats.wof_cache_hits, 59);
    assert_eq!(after.stats.wof_cache_misses, 0);
    assert_eq!(after.wof_delta.stale_fids.len(), 1);
}

#[test]
fn ds_game_with_partial_flag_remains_overridable() {
    let g = Game {
        title: "Forza Horizon 5".into(),
        path: PathBuf::from(r"C:\XboxGames\Forza Horizon 5"),
        candidates: 42,
        incomplete: true,
        hints: vec![r"Content\dstorage.dll".into()],
        ..Default::default()
    };
    assert!(
        !g.ready(),
        "DS/partial game must stay out of auto safe-all batch"
    );
    assert!(
        g.ready_ignoring_ds(),
        "DS game with candidates must stay manually compressible via 2-tap override"
    );
    let blocked = Game {
        block_reason: Some("Overlap".into()),
        ..g
    };
    assert!(!blocked.ready_ignoring_ds());
}

#[test]
fn non_ds_partial_game_not_misdiagnosed_as_ds() {
    let g = Game {
        title: "Normal Steam Game".into(),
        path: PathBuf::from(r"D:\SteamLibrary\steamapps\common\NormalGame"),
        candidates: 120,
        incomplete: true,
        hints: Vec::new(),
        ..Default::default()
    };
    assert!(!g.is_direct_storage());
    assert!(g.ready());
    assert!(g.ready_ignoring_ds());
    assert!(!(g.ready_ignoring_ds() && g.is_direct_storage()));
}

#[test]
fn wof_skipped_excludes_incompressible_until_modified() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    let p = root.join("dense.pak");
    fs::write(&p, vec![99u8; 80_000]).unwrap();
    let (vol, _) = dir_volume_and_id(&root).unwrap();
    let mut buf = vec![0u64; 1024];
    let DirReadOutcome::Entries(entries) = read_dir_fast(&root, &mut buf) else {
        panic!("expected NTFS directory enumeration");
    };
    let e = &entries[0];
    let fid = format_fid(vol, e.file_id);
    let mut skipped = HashMap::new();
    skipped.insert(
        (vol, e.file_id),
        crate::store::WofSkippedEntry {
            fid: fid.clone(),
            logical: e.eof as i64,
            mtime: e.mtime,
            method: "LZX",
            recorded_at: 1_700_000_000,
        },
    );

    // Unchanged dense file is excluded from candidates
    let out1 = inspect_with_cache(
        &root,
        &[],
        None,
        None,
        Some(&skipped),
        "LZX",
        false,
        1,
        None,
    );
    assert_eq!(out1.game.candidates, 0);
    assert_eq!(out1.game.skipped_incompressible, 1);
    assert!(out1.wof_skipped_delta.stale_fids.is_empty());

    // Modifying the file (size/mtime change) immediately invalidates the skip & surfaces candidate
    std::thread::sleep(std::time::Duration::from_millis(25));
    fs::write(&p, vec![42u8; 90_000]).unwrap();
    let out2 = inspect_with_cache(
        &root,
        &[],
        None,
        None,
        Some(&skipped),
        "LZX",
        false,
        1,
        None,
    );
    assert_eq!(out2.game.candidates, 1);
    assert_eq!(out2.game.skipped_incompressible, 0);
    assert_eq!(out2.wof_skipped_delta.stale_fids, vec![fid]);
}

#[test]
fn cancelled_walk_marks_incomplete_and_preserves_cache() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    for d in 0..6 {
        let sub = root.join(format!("sub_{d}"));
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("asset.pak"), vec![7u8; 70_000]).unwrap();
    }
    let mut prev_cache = HashMap::new();
    prev_cache.insert(
        42_001,
        crate::store::WofCacheEntry {
            logical: 70_000,
            mtime: 100,
            ctime: 100,
            method: Some("LZX"),
            allocated: 30_000,
        },
    );
    let mut prev_skipped = HashMap::new();
    prev_skipped.insert(
        (1, 42_002),
        crate::store::WofSkippedEntry {
            fid: "1:0:42002".into(),
            logical: 70_000,
            mtime: 100,
            method: "LZX",
            recorded_at: 1_700_000_000,
        },
    );

    let cancel = AtomicBool::new(true);
    for threads in [1usize, 2usize] {
        let out = inspect_with_cache(
            &root,
            &[],
            None,
            Some(&prev_cache),
            Some(&prev_skipped),
            "LZX",
            false,
            threads,
            Some(&cancel),
        );
        assert!(
            out.game.incomplete,
            "threads={threads} must mark incomplete"
        );
        assert!(out.wof_delta.stale_fids.is_empty());
        assert!(out.wof_skipped_delta.stale_fids.is_empty());
    }
    assert!(compute_stale_cache_fids(true, Some(&prev_cache), &[]).is_empty());
    assert!(compute_stale_skipped_fids(true, Some(&prev_skipped), &[]).is_empty());
}

#[test]
fn stale_fid_pruned_when_old_file_replaced_by_new_file() {
    // 1 old fid removed while 1 new fid is added -> seen.len() == prev.len(), old fid must still prune
    let mut prev_cache = HashMap::new();
    prev_cache.insert(
        101,
        crate::store::WofCacheEntry {
            logical: 100_000,
            mtime: 10,
            ctime: 10,
            method: Some("LZX"),
            allocated: 50_000,
        },
    );
    let stale_cache = compute_stale_cache_fids(false, Some(&prev_cache), &[202]);
    assert_eq!(stale_cache, vec![101]);

    let mut prev_skipped = HashMap::new();
    prev_skipped.insert(
        (1, 101),
        crate::store::WofSkippedEntry {
            fid: "1:0:101".into(),
            logical: 100_000,
            mtime: 10,
            method: "LZX",
            recorded_at: 1_700_000_000,
        },
    );
    let stale_skip = compute_stale_skipped_fids(false, Some(&prev_skipped), &["1:0:202".into()]);
    assert_eq!(stale_skip, vec!["1:0:101".to_owned()]);
}
