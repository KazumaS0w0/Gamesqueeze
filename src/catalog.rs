use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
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

pub fn dir_identity(path: &Path) -> Option<String> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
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
    Some(format!(
        "{}:{}:{}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

fn file_id(path: &Path) -> Option<(String, u32)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let f = fs::File::open(path).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    Some((
        format!(
            "{}:{}:{}",
            info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
        ),
        info.nNumberOfLinks,
    ))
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
    let mut g = Game {
        id: dir_identity(path).unwrap_or_else(|| path.to_string_lossy().into_owned()),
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
    let mut seen_fids = std::collections::HashSet::new();
    let mut stack = vec![path.to_owned()];
    while let Some(p) = stack.pop() {
        let Ok(m) = fs::symlink_metadata(&p) else {
            g.incomplete = true;
            continue;
        };
        if m.file_attributes() & 0x400 != 0 || m.file_attributes() & 0x200 != 0 {
            if !m.is_dir() && matches!(crate::compact::probe(&p), Ok(Some(_))) {
                g.record_wof(&p, m.len());
                g.size += m.len() as u128;
                continue;
            }
            g.incomplete = true;
            continue;
        }
        if m.is_dir() {
            match fs::read_dir(p) {
                Ok(entries) => {
                    for e in entries {
                        match e {
                            Ok(f) => stack.push(f.path()),
                            Err(_) => g.incomplete = true,
                        }
                    }
                }
                Err(_) => g.incomplete = true,
            }
        } else if m.is_file() {
            if let Some((fid, links)) = file_id(&p)
                && links > 1
                && !seen_fids.insert(fid)
            {
                continue;
            }
            g.size += m.len() as u128;
            if crate::engine::ordinary(m.file_attributes())
                && p.strip_prefix(path)
                    .is_ok_and(|r| crate::engine::eligible_with_exclusions(r, m.len(), excluded))
            {
                match crate::compact::probe(&p) {
                    Ok(None) => {
                        g.allocated += u128::from(m.len());
                        g.eligible += m.len() as u128;
                        let rel = p.strip_prefix(path).unwrap_or(&p).display().to_string();
                        g.candidate_list.push(crate::estimate::Candidate {
                            path: p.clone(),
                            rel,
                            logical: m.len(),
                            mtime: m.last_write_time() as i64,
                            wof: false,
                        });
                        if m.len() >= 1048576 {
                            g.samples.push((m.len(), p.clone()));
                            g.samples.sort_unstable_by(|a, b| b.cmp(a));
                            g.samples.truncate(8);
                        }
                        g.candidates += 1
                    }
                    Ok(Some(_)) => g.record_wof(&p, m.len()),
                    Err(_) => g.incomplete = true,
                }
            } else {
                g.allocated += u128::from(m.len());
            }
            if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                ["dstorage.dll", "dstoragecore.dll"]
                    .iter()
                    .any(|h| n.eq_ignore_ascii_case(h))
            }) {
                g.hints
                    .push(p.strip_prefix(path).unwrap_or(&p).display().to_string());
            }
        }
    }
    g
}
impl Game {
    fn record_wof(&mut self, p: &Path, logical: u64) {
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
