use std::path::{Path, PathBuf};

use keyvalues_parser::Obj;
use std::fs;
use std::path::{Component, Prefix};

fn local_path(path: &Path) -> bool {
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && parts.next() == Some(Component::RootDir)
        && path.file_name().is_some()
        && parts.all(|part| matches!(part, Component::Normal(s) if !s.to_string_lossy().contains([':', '*', '?'])))
}

fn field<'a>(obj: &'a Obj<'_>, key: &str) -> Option<&'a str> {
    obj.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))?
        .1
        .first()?
        .get_str()
        .filter(|v| !v.trim().is_empty())
}

fn steam_roots(primary: &Path) -> Vec<PathBuf> {
    let mut roots = vec![primary.to_owned()];
    let Ok(text) = fs::read_to_string(primary.join("steamapps/libraryfolders.vdf")) else {
        return roots;
    };
    let Ok(vdf) = keyvalues_parser::parse(text.trim_start_matches('\u{feff}')) else {
        return roots;
    };
    let Some(obj) = vdf
        .value
        .get_obj()
        .filter(|_| vdf.key.eq_ignore_ascii_case("libraryfolders"))
    else {
        return roots;
    };
    for (key, values) in obj.iter() {
        if key.parse::<u32>().is_err() {
            continue;
        }
        for value in values {
            let Some(path) = value.get_str().or_else(|| field(value.get_obj()?, "path")) else {
                continue;
            };
            let root = PathBuf::from(path.replace('/', "\\"));
            if local_path(&root)
                && !roots
                    .iter()
                    .any(|r| r.as_os_str().eq_ignore_ascii_case(root.as_os_str()) || r == &root)
            {
                roots.push(root);
            }
        }
    }
    roots
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredGame {
    pub path: PathBuf,
    pub title: String,
    pub platform: String,
    pub app_id: String,
    pub build: Option<String>,
}

pub fn steam_patching(root: &Path) -> bool {
    let Some(common) = root.parent() else {
        return false;
    };
    if !common
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("common"))
    {
        return false;
    }
    let Some(apps) = common.parent() else {
        return false;
    };
    let Some(folder_name) = root.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    for file in manifests(apps, "appmanifest_", ".acf") {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let Ok(vdf) = keyvalues_parser::parse(text.trim_start_matches('\u{feff}')) else {
            continue;
        };
        let Some(state) = vdf
            .value
            .get_obj()
            .filter(|_| vdf.key.eq_ignore_ascii_case("AppState"))
        else {
            continue;
        };
        let Some(dir) = field(state, "installdir") else {
            continue;
        };
        if !dir.eq_ignore_ascii_case(folder_name) {
            continue;
        }
        if let Some(flags) = field(state, "StateFlags").and_then(|v| v.parse::<u32>().ok()) {
            // 4 = FullyInstalled; bits >= 256 (0x100) represent active Update/Download/Staging/Verify
            if (flags & 0x3FF00) != 0 || flags != 4 {
                return true;
            }
        }
        if let Some(app_id) = field(state, "appid")
            && apps.join("downloading").join(app_id).exists()
        {
            return true;
        }
    }
    false
}

/// Read launcher metadata only. Returned paths are not authorization to modify files.
pub fn discover() -> Vec<DiscoveredGame> {
    let steam = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\Valve\Steam")
        .and_then(|key| key.get_value::<String, _>("SteamPath"))
        .ok()
        .map(|s| PathBuf::from(s.replace('/', "\\")));
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from);
    scan(steam.as_deref(), program_data.as_deref())
}

fn manifests(dir: &Path, prefix: &str, extension: &str) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(move |entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            (name.starts_with(prefix)
                && name.ends_with(extension)
                && entry.file_type().ok()?.is_file())
            .then(|| entry.path())
        })
}

fn steam_game(apps: &Path, text: &str) -> Option<DiscoveredGame> {
    let vdf = keyvalues_parser::parse(text.trim_start_matches('\u{feff}')).ok()?;
    let state = vdf
        .value
        .get_obj()
        .filter(|_| vdf.key.eq_ignore_ascii_case("AppState"))?;
    let app_id = field(state, "appid")?.parse::<u32>().ok()?.to_string();
    let build = field(state, "buildid")?.parse::<u64>().ok()?.to_string();
    let title = field(state, "name")?;
    let dir = field(state, "installdir")?;
    if dir.contains(['/', '\\', ':', '?', '*']) || dir.ends_with(['.', ' ']) {
        return None;
    }
    Some(DiscoveredGame {
        path: apps.join("common").join(dir),
        title: title.into(),
        platform: "Steam".into(),
        app_id,
        build: Some(build),
    })
}

fn epic_game(file: &Path) -> Option<DiscoveredGame> {
    let Ok(text) = fs::read_to_string(file) else {
        crate::applog::warn(
            crate::applog::Category::Scan,
            Some("EPIC_ITEM"),
            Some("Epic"),
            "Gagal membaca file manifes Epic",
            Some(file.display().to_string()),
        );
        return None;
    };
    let Ok(item) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
    else {
        crate::applog::warn(
            crate::applog::Category::Scan,
            Some("EPIC_ITEM"),
            Some("Epic"),
            "Manifes Epic tidak valid (JSON rusak), dilewati",
            Some(file.display().to_string()),
        );
        return None;
    };
    if let Some(flag) = item.get("bIsIncompleteInstall")
        && flag.as_bool()?
    {
        return None;
    }
    let app_id = item["AppName"].as_str()?.to_owned();
    let build = item["AppVersionString"].as_str()?.to_owned();
    let title = item["DisplayName"].as_str()?.trim();
    let folder = PathBuf::from(item["InstallLocation"].as_str()?);
    (!title.is_empty() && local_path(&folder) && folder.is_dir()).then(|| DiscoveredGame {
        path: folder,
        title: title.into(),
        platform: "Epic".into(),
        app_id,
        build: Some(build),
    })
}

fn scan(steam: Option<&Path>, program_data: Option<&Path>) -> Vec<DiscoveredGame> {
    let mut games = Vec::new();
    if let Some(primary) = steam.filter(|p| local_path(p)) {
        for root in steam_roots(primary) {
            let apps = root.join("steamapps");
            for file in manifests(&apps, "appmanifest_", ".acf") {
                match fs::read_to_string(&file)
                    .ok()
                    .and_then(|text| steam_game(&apps, &text))
                {
                    Some(game) if game.path.is_dir() => games.push(game),
                    Some(_) => (),
                    None => crate::applog::warn(
                        crate::applog::Category::Scan,
                        Some("STEAM_ACF"),
                        Some("Steam"),
                        "Manifes Steam tidak valid, dilewati",
                        Some(file.display().to_string()),
                    ),
                }
            }
        }
    }
    if let Some(data) = program_data.filter(|p| local_path(p)) {
        let dir = data.join("Epic/EpicGamesLauncher/Data/Manifests");
        games.extend(manifests(&dir, "", ".item").filter_map(|path| epic_game(&path)));
    }
    games
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn d03_steam_patch() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("steamapps");
        let game = apps.join("common").join("Alpha");
        fs::create_dir_all(&game).unwrap();
        let acf = apps.join("appmanifest_77.acf");
        fs::write(
            &acf,
            r#""AppState" { "appid" "77" "name" "Alpha" "installdir" "Alpha" "buildid" "10" "StateFlags" "4" }"#,
        )
        .unwrap();
        assert!(!steam_patching(&game));
        fs::write(
            &acf,
            r#""AppState" { "appid" "77" "name" "Alpha" "installdir" "Alpha" "buildid" "10" "StateFlags" "1026" }"#,
        )
        .unwrap();
        assert!(steam_patching(&game));
        fs::write(
            &acf,
            r#""AppState" { "appid" "77" "name" "Alpha" "installdir" "Alpha" "buildid" "10" "StateFlags" "4" }"#,
        )
        .unwrap();
        fs::create_dir_all(apps.join("downloading").join("77")).unwrap();
        assert!(steam_patching(&game));
    }

    #[test]
    fn b06_epic() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path();
        assert!(scan(None, Some(data)).is_empty());
        let dir = data.join("Epic/EpicGamesLauncher/Data/Manifests");
        fs::create_dir_all(&dir).unwrap();
        let game = data.join("Étoile");
        fs::create_dir(&game).unwrap();
        fs::write(dir.join("broken.item"), "{").unwrap();
        for (file, location, incomplete) in [
            ("valid.item", game.clone(), false),
            ("missing.item", data.join("gone"), false),
            ("partial.item", game.clone(), true),
            ("backup.item.bak", game.clone(), false),
            ("escape.item", game.join(".."), false),
        ] {
            let json = serde_json::json!({"AppName":"Stars", "DisplayName":"Étoile", "InstallLocation":location,"AppVersionString":"v1", "bIsIncompleteInstall":incomplete});
            fs::write(dir.join(file), format!("\u{feff}{json}")).unwrap();
        }
        assert_eq!(
            scan(None, Some(data)),
            [DiscoveredGame {
                path: game,
                title: "Étoile".into(),
                platform: "Epic".into(),
                app_id: "Stars".into(),
                build: Some("v1".into()),
            }]
        );
    }

    #[test]
    fn b05_steamgame() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let apps = root.join("steamapps");
        let extra = root.join("Extra");
        let second = extra.join("steamapps");
        let game = second.join("common/Space");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(&apps).unwrap();
        fs::write(
            apps.join("libraryfolders.vdf"),
            format!(
                r#""libraryfolders" {{ "1" {{ "path" "{}" }} }}"#,
                extra.to_str().unwrap().replace('\\', r"\\")
            ),
        )
        .unwrap();
        fs::write(apps.join("appmanifest_1.acf"), "broken {").unwrap();
        for (id, dir) in [
            (2, "Space"),
            (3, "Missing"),
            (4, ".."),
            (5, "../common/Space"),
        ] {
            fs::write(second.join(format!("appmanifest_{id}.acf")),format!(r#""AppState" {{ "appid" "{id}" "name" "Bintang ★" "installdir" "{dir}" "buildid" "99" }}"#)).unwrap();
        }
        assert_eq!(
            scan(Some(root), None),
            [DiscoveredGame {
                path: game,
                title: "Bintang ★".into(),
                platform: "Steam".into(),
                app_id: "2".into(),
                build: Some("99".into()),
            }]
        );
    }

    #[test]
    fn b04_steamroots() {
        let temp = tempfile::tempdir().unwrap();
        let primary = temp.path().join("Steam");
        let extra = temp.path().join("Other Library");
        fs::create_dir_all(primary.join("steamapps")).unwrap();
        let vdf = primary.join("steamapps/libraryfolders.vdf");
        let escaped = extra.to_str().unwrap().replace('\\', r"\\");
        for entry in [
            format!(r#"{{ "path" "{escaped}" "apps" {{}} }}"#),
            format!(r#""{escaped}""#),
        ] {
            fs::write(
                &vdf,
                format!(
                    r#""LibraryFolders" {{ "0" {{ "path" "{}" }} "1" {entry} "2" {entry} }}"#,
                    primary
                        .to_str()
                        .unwrap()
                        .replace('\\', r"\\")
                        .to_lowercase()
                ),
            )
            .unwrap();
            assert_eq!(steam_roots(&primary), [primary.clone(), extra.clone()]);
        }
    }
}
