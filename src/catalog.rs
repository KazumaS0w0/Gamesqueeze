use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
#[derive(Default, Debug)]
pub struct Game {
    pub title: String,
    pub platform: String,
    pub drive: String,
    pub size: u128,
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
                g.wof += 1;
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
                        g.candidates += 1
                    }
                    Ok(Some(_)) => g.wof += 1,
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
