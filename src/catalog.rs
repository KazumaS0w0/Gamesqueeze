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
    pub title: String,
    pub platform: String,
    pub drive: String,
    pub size: u128,
    pub saved: u128,
    pub managed: bool,
    pub restore: bool,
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

pub fn inspect(path: &Path) -> Game {
    let mut g = Game {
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
            g.size += m.len() as u128;
            if crate::engine::ordinary(m.file_attributes())
                && p.strip_prefix(path)
                    .is_ok_and(|r| crate::engine::eligible(r, m.len()))
            {
                match crate::compact::probe(&p) {
                    Ok(None) => {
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
        if let Some(s) = crate::metrics::saved(logical, crate::compact::allocation(p), true) {
            self.saved += u128::from(s);
        } else {
            self.incomplete = true;
        }
    }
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
    pub fn ready(&self) -> bool {
        self.candidates > 0
            && !self.incomplete
            && self.hints.is_empty()
            && self.path.to_str().is_some()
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
