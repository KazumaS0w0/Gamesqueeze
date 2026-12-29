use std::collections::HashSet;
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
            let mut cleaned = path.replace('/', "\\");
            while cleaned.ends_with('\\') && cleaned.len() > 3 {
                cleaned.pop();
            }
            let root = PathBuf::from(&cleaned);
            let root_norm = cleaned.trim_end_matches('\\');
            if local_path(&root)
                && !roots.iter().any(|r| {
                    r.to_string_lossy()
                        .trim_end_matches('\\')
                        .eq_ignore_ascii_case(root_norm)
                })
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
    pub launch_exe: Option<PathBuf>,
    pub engine_hint: String,
}

pub fn steam_root() -> Option<PathBuf> {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\Valve\Steam")
        .and_then(|key| key.get_value::<String, _>("SteamPath"))
        .ok()
        .map(|s| PathBuf::from(s.replace('/', "\\")))
        .filter(|p| local_path(p))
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
        // Active patching/download/staging/verify bits only:
        // UpdateRunning(0x100) | UpdateStarted(0x400) | Uninstalling(0x800) | BackupRunning(0x1000)
        // | Reconfiguring(0x10000) | Validating(0x20000) | AddingFiles(0x40000)
        // | Preallocating(0x80000) | Downloading(0x100000) | Staging(0x200000) | Committing(0x400000).
        // Deliberately excludes UpdateRequired(0x2) and UpdatePaused(0x200).
        const ACTIVE_PATCH_MASK: u32 = 0x007F_1D00;
        let active_flag = field(state, "StateFlags")
            .and_then(|v| v.parse::<u32>().ok())
            .is_some_and(|flags| (flags & ACTIVE_PATCH_MASK) != 0);
        if active_flag {
            return true;
        }
        return field(state, "appid")
            .is_some_and(|app_id| apps.join("downloading").join(app_id).exists());
    }
    false
}

pub fn epic_patching(root: &Path) -> bool {
    let pending = root.join(".egstore").join("Pending");
    fs::read_dir(&pending)
        .ok()
        .is_some_and(|mut rd| rd.next().is_some())
}

#[derive(Clone, Debug)]
struct UninstallEntry {
    key_name: String,
    system_component: bool,
    display_name: String,
    publisher: String,
    install_location: String,
    display_version: Option<String>,
    display_icon: Option<String>,
}

/// Reusable per-scan cache of fixed local drive letters and Windows Uninstall registry entries
/// so a full discovery pass enumerates drives and the 3 Uninstall hives only once.
pub struct ScanContext {
    fixed_drives: Vec<u8>,
    uninstall_entries: Vec<UninstallEntry>,
}

impl ScanContext {
    pub fn new() -> Self {
        Self {
            fixed_drives: collect_fixed_drives(),
            uninstall_entries: collect_uninstall_entries(),
        }
    }
}

impl Default for ScanContext {
    fn default() -> Self {
        Self::new()
    }
}

fn collect_fixed_drives() -> Vec<u8> {
    (b'C'..=b'Z')
        .filter(|&letter| is_fixed_drive(letter as char))
        .collect()
}

fn collect_uninstall_entries() -> Vec<UninstallEntry> {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    };
    let hives = [
        (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            RegKey::predef(HKEY_CURRENT_USER),
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];
    let mut entries = Vec::new();
    for (hive, sub) in hives {
        let Ok(root) = hive.open_subkey(sub) else {
            continue;
        };
        for key_name in root.enum_keys().flatten() {
            let Ok(k) = root.open_subkey(&key_name) else {
                continue;
            };
            let display_name = k.get_value::<String, _>("DisplayName").unwrap_or_default();
            if display_name.trim().is_empty() || is_launcher_itself(&display_name) {
                continue;
            }
            let loc = k
                .get_value::<String, _>("InstallLocation")
                .or_else(|_| k.get_value::<String, _>("InstallPath"))
                .ok();
            let Some(install_location) = loc else {
                continue;
            };
            let system_component = k.get_value::<u32, _>("SystemComponent").ok() == Some(1);
            let publisher = k.get_value::<String, _>("Publisher").unwrap_or_default();
            let display_version = k
                .get_value::<String, _>("DisplayVersion")
                .ok()
                .filter(|s| !s.trim().is_empty());
            let display_icon = k.get_value::<String, _>("DisplayIcon").ok();
            entries.push(UninstallEntry {
                key_name,
                system_component,
                display_name,
                publisher,
                install_location,
                display_version,
                display_icon,
            });
        }
    }
    entries
}

fn safe_relative_exe(folder: &Path, raw_rel: &str) -> Option<PathBuf> {
    let trimmed = raw_rel.trim();
    if trimmed.is_empty() {
        return None;
    }
    let rel = PathBuf::from(trimmed.replace('/', "\\"));
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        })
    {
        return None;
    }
    let joined = folder.join(rel);
    joined.is_file().then_some(joined)
}

fn is_icon_index(s: &str) -> bool {
    let s = s.trim();
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn parse_display_icon_exe(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    let unquoted = if trimmed.starts_with('"')
        && trimmed.ends_with('"')
        && trimmed.len() >= 2
        && !trimmed[1..trimmed.len() - 1].contains('"')
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    let path_str = match unquoted.rsplit_once(',') {
        Some((head, tail)) if is_icon_index(tail) => head.trim().trim_matches('"'),
        _ => unquoted.trim().trim_matches('"'),
    };
    if path_str.is_empty() {
        return None;
    }
    let p = PathBuf::from(path_str);
    let is_exe = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let is_helper = p
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(crate::icons::is_helper_exe);
    (is_exe && !is_helper && p.is_file()).then_some(p)
}

/// Read launcher metadata only using a shared `ScanContext`.
pub fn discover_with_context(ctx: &ScanContext) -> Vec<DiscoveredGame> {
    let steam = steam_root();
    let program_data = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .or_else(|| {
            let fallback = PathBuf::from(r"C:\ProgramData");
            fallback.is_dir().then_some(fallback)
        });
    let mut games = scan(steam.as_deref(), program_data.as_deref());
    let mut seen: HashSet<String> = games.iter().map(|g| norm_path_key(&g.path)).collect();
    for extra in discover_extra_epic(program_data.as_deref(), &ctx.fixed_drives) {
        let key = norm_path_key(&extra.path);
        if seen.insert(key) {
            games.push(extra);
        }
    }
    for extra in discover_extra_launchers(ctx) {
        let key = norm_path_key(&extra.path);
        if seen.insert(key) {
            games.push(extra);
        }
    }
    games
}

pub fn norm_path_key(p: &Path) -> String {
    p.canonicalize()
        .unwrap_or_else(|_| p.to_owned())
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase()
}

fn is_launcher_itself(title: &str) -> bool {
    let t = title.trim().to_ascii_lowercase();
    matches!(
        t.as_str(),
        "battle.net"
            | "riot client"
            | "riot vanguard"
            | "rockstar games launcher"
            | "rockstar games social club"
            | "hoyoplay"
            | "ubisoft connect"
            | "ubisoft connect pc"
            | "ea app"
            | "origin"
            | "gog galaxy"
            | "epic games launcher"
            | "epic online services"
            | "steam"
    ) || t.contains("redistributable")
        || t.contains("launcher")
        || t.contains("anticheat")
        || t.starts_with("unreal engine ")
        || t == "unreal engine"
}

fn epic_manifest_dirs_from_registry() -> Vec<PathBuf> {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    };
    let mut dirs = Vec::new();
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for sub in [
        r"SOFTWARE\WOW6432Node\Epic Games\EpicGamesLauncher",
        r"SOFTWARE\Epic Games\EpicGamesLauncher",
    ] {
        if let Ok(k) = hklm.open_subkey(sub)
            && let Ok(raw) = k.get_value::<String, _>("AppDataPath")
        {
            let base = PathBuf::from(raw.trim().trim_matches('"').replace('/', "\\"));
            let mdir = base.join("Manifests");
            if local_path(&mdir) && mdir.is_dir() {
                dirs.push(mdir);
            }
        }
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(k) = hkcu.open_subkey(r"Software\Epic Games\EOS")
        && let Ok(raw) = k.get_value::<String, _>("ModSdkMetadataDir")
    {
        let mdir = PathBuf::from(raw.trim().trim_matches('"').replace('/', "\\"));
        if local_path(&mdir) && mdir.is_dir() {
            dirs.push(mdir);
        }
    }
    dirs
}

fn epic_launcher_installed(dat_path: &Path) -> Vec<DiscoveredGame> {
    let Ok(text) = fs::read_to_string(dat_path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
    else {
        return Vec::new();
    };
    let Some(list) = val.get("InstallationList").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in list {
        let Some(raw_loc) = item.get("InstallLocation").and_then(|v| v.as_str()) else {
            continue;
        };
        let folder = PathBuf::from(
            raw_loc
                .trim()
                .trim_matches('"')
                .replace('/', "\\")
                .trim_end_matches('\\'),
        );
        if !local_path(&folder) || !folder.is_dir() {
            continue;
        }
        let app_id = item
            .get("AppName")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_owned();
        if app_id.starts_with("UE_") {
            continue;
        }
        let title = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| app_id.clone());
        if title.is_empty() || is_launcher_itself(&title) {
            continue;
        }
        let build = item
            .get("AppVersion")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        out.push(DiscoveredGame {
            path: folder,
            title,
            platform: "Epic".into(),
            app_id,
            build,
            launch_exe: None,
            engine_hint: String::new(),
        });
    }
    out
}

fn epic_legendary_installed(json_path: &Path) -> Vec<DiscoveredGame> {
    let Ok(text) = fs::read_to_string(json_path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
    else {
        return Vec::new();
    };
    let Some(map) = val.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (app_id, item) in map {
        let Some(raw_loc) = item.get("install_path").and_then(|v| v.as_str()) else {
            continue;
        };
        let folder = PathBuf::from(
            raw_loc
                .trim()
                .trim_matches('"')
                .replace('/', "\\")
                .trim_end_matches('\\'),
        );
        if !local_path(&folder) || !folder.is_dir() {
            continue;
        }
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| folder.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| app_id.clone());
        if title.is_empty() || is_launcher_itself(&title) {
            continue;
        }
        let build = item
            .get("version")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        let launch_exe = item
            .get("executable")
            .and_then(|v| v.as_str())
            .and_then(|rel| safe_relative_exe(&folder, rel));
        out.push(DiscoveredGame {
            path: folder,
            title,
            platform: "Epic".into(),
            app_id: app_id.clone(),
            build,
            launch_exe,
            engine_hint: String::new(),
        });
    }
    out
}

fn scan_epic_folder_root(epic_root: &Path, out: &mut Vec<DiscoveredGame>) {
    let Ok(rd) = fs::read_dir(epic_root) else {
        return;
    };
    for entry in rd.flatten() {
        if !entry
            .file_type()
            .is_ok_and(|t| t.is_dir() && !t.is_symlink())
        {
            continue;
        }
        let dir = entry.path();
        if !local_path(&dir) {
            continue;
        }
        let title = entry.file_name().to_string_lossy().into_owned();
        if title.trim().is_empty()
            || is_launcher_itself(&title)
            || title.starts_with("UE_")
            || title.eq_ignore_ascii_case("Launcher")
            || title.eq_ignore_ascii_case("DirectXRedist")
        {
            continue;
        }
        let has_egstore = dir.join(".egstore").is_dir();
        let cls = crate::game_detect::classify_folder(&dir, false);
        if has_egstore || cls.verdict == crate::game_detect::Verdict::Game {
            out.push(DiscoveredGame {
                path: dir,
                title,
                platform: "Epic".into(),
                app_id: String::new(),
                build: None,
                launch_exe: cls.main_exe,
                engine_hint: cls.engine,
            });
        }
    }
}

fn discover_extra_epic(program_data: Option<&Path>, drives: &[u8]) -> Vec<DiscoveredGame> {
    let mut out = Vec::new();
    let mut seen_dirs = HashSet::new();
    if let Some(pd) = program_data.filter(|p| local_path(p)) {
        seen_dirs.insert(norm_path_key(
            &pd.join(r"Epic\EpicGamesLauncher\Data\Manifests"),
        ));
    }
    // 1. Registry-pointed Epic Manifests directories (custom AppDataPath / ModSdkMetadataDir)
    for mdir in epic_manifest_dirs_from_registry() {
        if seen_dirs.insert(norm_path_key(&mdir)) {
            out.extend(manifests(&mdir, "", ".item").filter_map(|p| epic_game(&p)));
        }
    }
    // 2. LauncherInstalled.dat (secondary official Epic metadata store)
    if let Some(pd) = program_data {
        let dat = pd.join(r"Epic\UnrealEngineLauncher\LauncherInstalled.dat");
        if dat.is_file() {
            out.extend(epic_launcher_installed(&dat));
        }
    }
    // 3. Heroic / Legendary Epic launcher installs
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        let heroic = appdata.join(r"heroic\legendaryConfig\legendary\installed.json");
        if heroic.is_file() {
            out.extend(epic_legendary_installed(&heroic));
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        let legendary = profile.join(r".config\legendary\installed.json");
        if legendary.is_file() {
            out.extend(epic_legendary_installed(&legendary));
        }
    }
    // 4. Standard Epic Games install directories across all fixed local drives (.egstore / classified)
    const EPIC_SUBS: [&str; 4] = [
        "Epic Games",
        r"Program Files\Epic Games",
        r"Program Files (x86)\Epic Games",
        r"Games\Epic Games",
    ];
    for &letter in drives {
        for sub in EPIC_SUBS {
            let root = PathBuf::from(format!("{}:\\{sub}", letter as char));
            if root.is_dir() {
                scan_epic_folder_root(&root, &mut out);
            }
        }
    }
    out
}

fn discover_extra_launchers(ctx: &ScanContext) -> Vec<DiscoveredGame> {
    let mut out = Vec::new();
    discover_gog(&mut out);
    discover_ubisoft(&mut out);
    discover_ea(&mut out);
    discover_uninstall_launchers(&ctx.uninstall_entries, &mut out);
    discover_xbox_drives(&ctx.fixed_drives, &mut out);
    out
}

fn discover_gog(out: &mut Vec<DiscoveredGame>) {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for sub in [
        r"SOFTWARE\WOW6432Node\GOG.com\Games",
        r"SOFTWARE\GOG.com\Games",
    ] {
        let Ok(root) = hklm.open_subkey(sub) else {
            continue;
        };
        for name in root.enum_keys().flatten() {
            let Ok(k) = root.open_subkey(&name) else {
                continue;
            };
            let Ok(path_s) = k.get_value::<String, _>("path") else {
                continue;
            };
            let folder = PathBuf::from(path_s.trim().trim_matches('"'));
            if !local_path(&folder) || !folder.is_dir() {
                continue;
            }
            let title = k
                .get_value::<String, _>("gameName")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| folder.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| name.clone());
            let build = k
                .get_value::<String, _>("buildId")
                .ok()
                .or_else(|| k.get_value::<String, _>("ver").ok())
                .filter(|s| !s.trim().is_empty());
            let launch_exe = k
                .get_value::<String, _>("exe")
                .ok()
                .map(|s| PathBuf::from(s.trim().trim_matches('"')))
                .filter(|p| p.is_file());
            out.push(DiscoveredGame {
                path: folder,
                title,
                platform: "GOG".into(),
                app_id: name,
                build,
                launch_exe,
                engine_hint: String::new(),
            });
        }
    }
}

fn discover_ubisoft(out: &mut Vec<DiscoveredGame>) {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for sub in [
        r"SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs",
        r"SOFTWARE\Ubisoft\Launcher\Installs",
    ] {
        let Ok(root) = hklm.open_subkey(sub) else {
            continue;
        };
        for id in root.enum_keys().flatten() {
            let Ok(k) = root.open_subkey(&id) else {
                continue;
            };
            let Ok(dir_s) = k.get_value::<String, _>("InstallDir") else {
                continue;
            };
            let folder = PathBuf::from(dir_s.trim().trim_matches('"').replace('/', "\\"));
            if !local_path(&folder) || !folder.is_dir() {
                continue;
            }
            let title = folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("Ubisoft {id}"));
            if is_launcher_itself(&title) {
                continue;
            }
            out.push(DiscoveredGame {
                path: folder,
                title,
                platform: "Ubisoft".into(),
                app_id: id,
                build: None,
                launch_exe: None,
                engine_hint: String::new(),
            });
        }
    }
}

fn discover_ea(out: &mut Vec<DiscoveredGame>) {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for sub in [
        r"SOFTWARE\WOW6432Node\EA Games",
        r"SOFTWARE\EA Games",
        r"SOFTWARE\WOW6432Node\Electronic Arts",
        r"SOFTWARE\Electronic Arts",
    ] {
        let Ok(root) = hklm.open_subkey(sub) else {
            continue;
        };
        for name in root.enum_keys().flatten() {
            let Ok(k) = root.open_subkey(&name) else {
                continue;
            };
            let dir_s = k
                .get_value::<String, _>("Install Dir")
                .or_else(|_| k.get_value::<String, _>("InstallDir"))
                .ok();
            let Some(dir_s) = dir_s else {
                continue;
            };
            let folder = PathBuf::from(dir_s.trim().trim_matches('"').trim_end_matches('\\'));
            if !local_path(&folder) || !folder.is_dir() || is_launcher_itself(&name) {
                continue;
            }
            let title = k
                .get_value::<String, _>("DisplayName")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| name.clone());
            if is_launcher_itself(&title) {
                continue;
            }
            out.push(DiscoveredGame {
                path: folder,
                title,
                platform: "EA".into(),
                app_id: name,
                build: None,
                launch_exe: None,
                engine_hint: String::new(),
            });
        }
    }
}

fn discover_uninstall_launchers(entries: &[UninstallEntry], out: &mut Vec<DiscoveredGame>) {
    for entry in entries {
        let pub_l = entry.publisher.to_ascii_lowercase();
        let key_l = entry.key_name.to_ascii_lowercase();
        let platform = if pub_l.contains("blizzard") {
            "Battle.net"
        } else if pub_l.contains("riot games") || key_l.starts_with("riot game ") {
            "Riot"
        } else if pub_l.contains("rockstar games") {
            "Rockstar"
        } else if pub_l.contains("cognosphere")
            || pub_l.contains("mihoyo")
            || pub_l.contains("hoyoverse")
        {
            "HoYoverse"
        } else {
            continue;
        };
        let folder = PathBuf::from(
            entry
                .install_location
                .trim()
                .trim_matches('"')
                .trim_end_matches('\\'),
        );
        if !local_path(&folder) || !folder.is_dir() {
            continue;
        }
        let launch_exe = entry
            .display_icon
            .as_deref()
            .and_then(parse_display_icon_exe);
        out.push(DiscoveredGame {
            path: folder,
            title: entry.display_name.trim().to_owned(),
            platform: platform.into(),
            app_id: entry.key_name.clone(),
            build: entry.display_version.clone(),
            launch_exe,
            engine_hint: String::new(),
        });
    }
}

fn scan_xbox_root(xbox_root: &Path, out: &mut Vec<DiscoveredGame>) {
    let Ok(rd) = fs::read_dir(xbox_root) else {
        return;
    };
    for entry in rd.flatten() {
        if !entry
            .file_type()
            .is_ok_and(|t| t.is_dir() && !t.is_symlink())
        {
            continue;
        }
        let dir = entry.path();
        if !local_path(&dir) {
            continue;
        }
        // Standard unlocked XboxGames folder stores MicrosoftGame.config inside Content/ or root
        let has_cfg = [r"Content\MicrosoftGame.config", "MicrosoftGame.config"]
            .iter()
            .any(|rel| dir.join(rel).is_file());
        if !has_cfg {
            continue;
        }
        let title = entry.file_name().to_string_lossy().into_owned();
        if title.trim().is_empty() {
            continue;
        }
        out.push(DiscoveredGame {
            path: dir,
            title: title.clone(),
            platform: "Xbox".into(),
            app_id: title,
            build: None,
            launch_exe: None,
            engine_hint: String::new(),
        });
    }
}

fn discover_xbox_drives(drives: &[u8], out: &mut Vec<DiscoveredGame>) {
    for &letter in drives {
        if !is_fixed_drive(letter as char) {
            continue;
        }
        let root = PathBuf::from(format!("{}:\\XboxGames", letter as char));
        if root.is_dir() {
            scan_xbox_root(&root, out);
        }
    }
}

fn is_fixed_drive(letter: char) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;
    let wide: Vec<u16> = std::ffi::OsStr::new(&format!("{letter}:\\"))
        .encode_wide()
        .chain([0])
        .collect();
    unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_FIXED }
}

fn is_non_game_vendor(publisher: &str, display: &str) -> bool {
    let p = publisher.to_ascii_lowercase();
    if p.contains("microsoft corporation") {
        let d = display.to_ascii_lowercase();
        const MS_NON_GAME_TOKENS: [&str; 38] = [
            "office",
            "microsoft 365",
            "visual studio",
            "visual c++",
            "vc_redist",
            ".net",
            "dotnet",
            "asp.net",
            "windows",
            "edge",
            "webview",
            "teams",
            "onedrive",
            "powertoys",
            "sql server",
            "azure",
            "sdk",
            "runtime",
            "redistributable",
            "update",
            "driver",
            "vs code",
            "outlook",
            "onenote",
            "visio",
            "skype",
            "defender",
            "intune",
            "sharepoint",
            "powershell",
            "copilot",
            "clipchamp",
            "silverlight",
            "odbc",
            "ole db",
            "sysinternals",
            "directx",
            "pc health",
        ];
        return MS_NON_GAME_TOKENS.iter().any(|tok| d.contains(tok));
    }
    [
        "nvidia corporation",
        "advanced micro devices",
        "intel corporation",
        "google",
        "deepmind",
        "anthropic",
        "openai",
        "anysphere",
        "cursor",
        "codeium",
        "windsurf",
        "github",
        "docker",
        "mozilla",
        "adobe",
        "oracle",
        "python software",
        "jetbrains",
        "apple inc",
        "realtek",
        "logitech",
        "corsair",
        "razer",
        "steelseries",
        "asus",
        "micro-star",
        "gigabyte",
        "valve corporation",
        "obsidian md",
        "figma",
        "notion",
        "postman",
        "slack",
        "discord",
        "spotify",
        "telegram",
        "whatsapp",
        "zoom",
        "bytedance",
        "wondershare",
        "autodesk",
        "blackmagic",
        "videolan",
        "qt company",
        "eclipse",
        "atlassian",
        "tailscale",
        "cloudflare",
        "1password",
        "bitwarden",
        "voidtools",
    ]
    .iter()
    .any(|v| p.contains(v))
}

fn is_system_install_path(folder: &Path) -> bool {
    let s = folder.to_string_lossy().to_ascii_lowercase();
    s.contains("\\windows\\")
        || s.ends_with("\\windows")
        || s.contains("\\common files\\")
        || s.contains("\\microsoft\\")
        || s.contains("\\nvidia corporation\\")
        || s.contains("\\amd\\")
        || s.contains("\\intel\\")
        || s.contains("\\drivers\\")
        || s.contains("\\steamapps\\")
        || s.contains("\\appdata\\")
        || s.contains("\\programs\\antigravity")
        || s.contains("\\programs\\microsoft vs code")
        || s.contains("\\programs\\cursor")
        || s.contains("\\programs\\windsurf")
        || s.contains("\\chocolatey\\")
        || s.contains("\\scoop\\")
        || s.contains("\\miniconda")
        || s.contains("\\anaconda")
        || s.contains("\\.vscode\\")
        || s.contains("\\.gemini\\")
        || s.contains("\\.agents\\")
        || s.contains("\\.cargo\\")
        || s.contains("\\.rustup\\")
}

/// Automatically discover Non-Launcher / Non-Steam games on fixed local drives using a shared `ScanContext`.
pub fn discover_non_launcher_with_context(
    ctx: &ScanContext,
    strict: bool,
    forced: &HashSet<String>,
    ignored: &HashSet<String>,
    known_keys: &HashSet<String>,
) -> (
    Vec<DiscoveredGame>,
    Vec<crate::game_detect::CustomScanReport>,
) {
    let mut games = Vec::new();
    let mut reports = Vec::new();
    let mut seen: HashSet<String> = known_keys.clone();

    const COMMON_SUBS: [&str; 10] = [
        "Games",
        "Game",
        "PC Games",
        "GOG Games",
        "Non-Launcher",
        "Non-Steam",
        "Installed Games",
        "Portable Games",
        r"Program Files\Games",
        r"Program Files (x86)\Games",
    ];

    for &letter in &ctx.fixed_drives {
        for sub in COMMON_SUBS {
            let root = PathBuf::from(format!("{}:\\{sub}", letter as char));
            if !root.is_dir() {
                continue;
            }
            let rep = crate::game_detect::scan_custom_root(&root, strict, forced, ignored);
            let mut filtered_rep = crate::game_detect::CustomScanReport {
                root: root.clone(),
                ..Default::default()
            };
            for cls in rep.games {
                let key = norm_path_key(&cls.path);
                if seen.insert(key) {
                    games.push(DiscoveredGame {
                        path: cls.path.clone(),
                        title: cls.name.clone(),
                        platform: cls.platform.clone(),
                        app_id: String::new(),
                        build: None,
                        launch_exe: cls.main_exe.clone(),
                        engine_hint: cls.engine.clone(),
                    });
                    filtered_rep.games.push(cls);
                }
            }
            for cls in rep.review {
                let key = norm_path_key(&cls.path);
                if seen.insert(key) {
                    filtered_rep.review.push(cls);
                }
            }
            filtered_rep.skipped = rep.skipped;
            if !filtered_rep.games.is_empty()
                || !filtered_rep.review.is_empty()
                || !filtered_rep.skipped.is_empty()
            {
                reports.push(filtered_rep);
            }
        }
    }

    // Pass 2: Standalone games registered in Windows Uninstall registry (FitGirl, DODI, InnoSetup,
    // GOG offline, itch.io, DRM-free installers), strictly verified by `game_detect::classify_folder`.
    let mut reg_report = crate::game_detect::CustomScanReport {
        root: PathBuf::from("Registry (Auto Non-Launcher)"),
        ..Default::default()
    };
    for entry in &ctx.uninstall_entries {
        if entry.system_component {
            continue;
        }
        if is_non_game_vendor(&entry.publisher, &entry.display_name) {
            continue;
        }
        let folder = PathBuf::from(
            entry
                .install_location
                .trim()
                .trim_matches('"')
                .trim_end_matches('\\'),
        );
        if !local_path(&folder) || !folder.is_dir() || is_system_install_path(&folder) {
            continue;
        }
        let key = norm_path_key(&folder);
        if seen.contains(&key) || ignored.contains(&key) {
            continue;
        }
        let is_forced = forced.contains(&key);
        let mut cls = crate::game_detect::classify_folder(&folder, strict);
        if is_forced {
            cls.verdict = crate::game_detect::Verdict::Game;
            cls.score = 100;
            cls.signals.push("Override manual".into());
        }
        let reg_strong_game = cls.verdict == crate::game_detect::Verdict::Game
            && (is_forced
                || cls.score >= 75
                || cls.has_engine_sig
                || cls.platform != "Non-Launcher");
        if reg_strong_game {
            seen.insert(key);
            let title = entry.display_name.trim().to_owned();
            let launch_exe = entry
                .display_icon
                .as_deref()
                .and_then(parse_display_icon_exe)
                .or_else(|| cls.main_exe.clone());
            games.push(DiscoveredGame {
                path: folder,
                title: title.clone(),
                platform: cls.platform.clone(),
                app_id: String::new(),
                build: entry.display_version.clone(),
                launch_exe,
                engine_hint: cls.engine.clone(),
            });
            cls.name = title;
            reg_report.games.push(cls);
        } else if cls.verdict == crate::game_detect::Verdict::Game
            || cls.verdict == crate::game_detect::Verdict::NeedsReview
        {
            seen.insert(key);
            cls.verdict = crate::game_detect::Verdict::NeedsReview;
            cls.name = entry.display_name.trim().to_owned();
            reg_report.review.push(cls);
        }
    }
    if !reg_report.games.is_empty() || !reg_report.review.is_empty() {
        reports.push(reg_report);
    }

    (games, reports)
}

pub fn discover_custom_roots(
    roots: &[PathBuf],
    strict: bool,
    forced: &HashSet<String>,
    ignored: &HashSet<String>,
) -> (
    Vec<DiscoveredGame>,
    Vec<crate::game_detect::CustomScanReport>,
) {
    let mut games = Vec::new();
    let mut reports = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let rep = crate::game_detect::scan_custom_root(root, strict, forced, ignored);
        for cls in &rep.games {
            let key = norm_path_key(&cls.path);
            if seen.insert(key) {
                games.push(DiscoveredGame {
                    path: cls.path.clone(),
                    title: cls.name.clone(),
                    platform: cls.platform.clone(),
                    app_id: String::new(),
                    build: None,
                    launch_exe: cls.main_exe.clone(),
                    engine_hint: cls.engine.clone(),
                });
            }
        }
        reports.push(rep);
    }
    (games, reports)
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
    let build = field(state, "buildid")
        .and_then(|v| v.parse::<u64>().ok())
        .map(|v| v.to_string());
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
        build,
        launch_exe: None,
        engine_hint: String::new(),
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
    if item
        .get("bIsIncompleteInstall")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return None;
    }
    let raw_loc = item.get("InstallLocation").and_then(|v| v.as_str())?;
    let folder = PathBuf::from(
        raw_loc
            .trim()
            .trim_matches('"')
            .replace('/', "\\")
            .trim_end_matches('\\'),
    );
    let app_id = item
        .get("AppName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    if app_id.starts_with("UE_") {
        return None;
    }
    let build = item
        .get("AppVersionString")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let title = item
        .get("DisplayName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| folder.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| app_id.clone());
    if title.is_empty() || is_launcher_itself(&title) {
        return None;
    }
    let launch_exe = item
        .get("LaunchExecutable")
        .and_then(|v| v.as_str())
        .and_then(|rel| safe_relative_exe(&folder, rel));
    (local_path(&folder) && folder.is_dir()).then(|| DiscoveredGame {
        path: folder,
        title,
        platform: "Epic".into(),
        app_id,
        build,
        launch_exe,
        engine_hint: String::new(),
    })
}

/// Daftar AppID Steam kategori Software / Tool / Redistributable (bukan game).
const STEAM_SOFTWARE_APP_IDS: [&str; 31] = [
    "228980",  // Steamworks Common Redistributables
    "431960",  // Wallpaper Engine
    "1812620", // DSX
    "993090",  // Lossless Scaling
    "388080",  // Borderless Gaming
    "629520",  // Soundpad
    "250820",  // SteamVR
    "365670",  // Blender
    "431730",  // Aseprite
    "223850",  // 3DMark
    "524390",  // PCMark 10
    "464170",  // VRMark
    "227260",  // DisplayFusion
    "367670",  // Controller Companion
    "1366800", // Crosshair X
    "966610",  // FPS Monitor
    "1068820", // OVR Toolkit
    "1173510", // XSOverlay
    "1494460", // Desktop+
    "1325860", // VTube Studio
    "583010",  // VoiceAttack
    "1905180", // OBS Studio
    "400040",  // ShareX
    "1070560", // Steam Linux Runtime - Soldier
    "1391110", // Steam Linux Runtime - Sniper
    "1628350", // Steam Linux Runtime 3.0
    "1493710", // Proton Experimental
    "1887720", // Proton 7.0
    "2348590", // Proton 8.0
    "2805730", // Proton 9.0
    "363890",  // RPG Maker MV
];

fn is_steam_software_or_tool(app_id: &str, title: &str, dir: &Path) -> bool {
    if STEAM_SOFTWARE_APP_IDS.contains(&app_id) {
        return true;
    }
    let t = title.trim().to_ascii_lowercase();
    if is_launcher_itself(&t)
        || t == "steamworks common redistributables"
        || t.starts_with("proton ")
        || t == "proton"
        || t.starts_with("steam linux runtime")
        || t.ends_with(" dedicated server")
        || t.ends_with(" authoring tools")
        || t.ends_with(" creation kit")
        || t.ends_with(" mod tools")
    {
        return true;
    }
    crate::game_detect::is_background_utility_root(dir)
        || crate::game_detect::has_only_non_game_root_exes(dir)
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
                    Some(game) if game.path.is_dir() => {
                        if !is_steam_software_or_tool(&game.app_id, &game.title, &game.path) {
                            games.push(game);
                        }
                    }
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
                launch_exe: None,
                engine_hint: String::new(),
            }]
        );
    }

    #[test]
    fn epic_pending_and_xbox_scan() {
        let temp = tempfile::tempdir().unwrap();
        let epic = temp.path().join("EpicTitle");
        fs::create_dir_all(&epic).unwrap();
        assert!(!epic_patching(&epic));
        fs::create_dir_all(epic.join(".egstore").join("Pending")).unwrap();
        fs::write(
            epic.join(".egstore").join("Pending").join("chunk.tmp"),
            b"1",
        )
        .unwrap();
        assert!(epic_patching(&epic));

        let xbox = temp.path().join("XboxGames");
        let forza = xbox.join("Forza Horizon 5");
        fs::create_dir_all(forza.join("Content")).unwrap();
        fs::write(
            forza.join("Content").join("MicrosoftGame.config"),
            b"<Game/>",
        )
        .unwrap();
        let non_game = xbox.join("EmptyDir");
        fs::create_dir_all(&non_game).unwrap();
        let mut found = Vec::new();
        scan_xbox_root(&xbox, &mut found);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].platform, "Xbox");
        assert_eq!(found[0].title, "Forza Horizon 5");
    }

    #[test]
    fn epic_fallback_sources_detect_platform_epic() {
        let temp = tempfile::tempdir().unwrap();
        // 1. Manifest with forward slashes & missing AppVersionString still parses as Epic
        let data = temp.path();
        let mdir = data.join("Epic/EpicGamesLauncher/Data/Manifests");
        fs::create_dir_all(&mdir).unwrap();
        let g1 = data.join("Epic Games").join("Fortnite");
        fs::create_dir_all(g1.join(".egstore")).unwrap();
        let fwd = g1.to_string_lossy().replace('\\', "/") + "/";
        let item_json = serde_json::json!({
            "AppName": "Fortnite",
            "DisplayName": "Fortnite",
            "InstallLocation": fwd,
            "bIsIncompleteInstall": false
        });
        fs::write(mdir.join("fn.item"), item_json.to_string()).unwrap();
        let found = scan(None, Some(data));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].platform, "Epic");
        assert_eq!(found[0].title, "Fortnite");

        // 2. LauncherInstalled.dat detects Epic game even without .item manifest
        let g2 = data.join("Epic Games").join("Rocket League");
        fs::create_dir_all(g2.join(".egstore")).unwrap();
        let dat = data.join("LauncherInstalled.dat");
        let dat_json = serde_json::json!({
            "InstallationList": [
                { "InstallLocation": g2, "AppName": "Sugar", "AppVersion": "2.4" },
                { "InstallLocation": g2, "AppName": "UE_5.4", "AppVersion": "5.4" }
            ]
        });
        fs::write(&dat, dat_json.to_string()).unwrap();
        let from_dat = epic_launcher_installed(&dat);
        assert_eq!(from_dat.len(), 1);
        assert_eq!(from_dat[0].platform, "Epic");
        assert_eq!(from_dat[0].title, "Rocket League");

        // 3. Direct folder scan detects .egstore game as Epic
        let mut from_dir = Vec::new();
        scan_epic_folder_root(&data.join("Epic Games"), &mut from_dir);
        assert_eq!(from_dir.len(), 2);
        assert!(from_dir.iter().all(|g| g.platform == "Epic"));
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
                launch_exe: None,
                engine_hint: String::new(),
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

    #[test]
    fn steam_software_and_tools_excluded() {
        let temp = tempfile::tempdir().unwrap();
        let steam = temp.path().join("Steam");
        let apps = steam.join("steamapps");
        let common = apps.join("common");
        for dir in [
            "Moonlighter",
            "wallpaper_engine",
            "DSX",
            "Steamworks Shared",
            "Proton 9.0",
            "Some Dedicated Server",
            "CustomToolApp",
        ] {
            fs::create_dir_all(common.join(dir)).unwrap();
        }
        fs::write(common.join("Moonlighter").join("Moonlighter.exe"), b"MZ").unwrap();
        fs::write(common.join("CustomToolApp").join("obs64.exe"), b"MZ").unwrap();

        let manifests_data = [
            ("606150", "Moonlighter", "Moonlighter"),
            ("431960", "Wallpaper Engine", "wallpaper_engine"),
            ("1812620", "DSX", "DSX"),
            (
                "228980",
                "Steamworks Common Redistributables",
                "Steamworks Shared",
            ),
            ("999991", "Proton 9.0", "Proton 9.0"),
            (
                "999992",
                "Palworld Dedicated Server",
                "Some Dedicated Server",
            ),
            ("999993", "Some Recorder", "CustomToolApp"),
        ];
        for (id, name, dir) in manifests_data {
            fs::write(
                apps.join(format!("appmanifest_{id}.acf")),
                format!(
                    r#""AppState" {{ "appid" "{id}" "name" "{name}" "installdir" "{dir}" "buildid" "10" }}"#
                ),
            )
            .unwrap();
        }

        let found = scan(Some(&steam), None);
        assert_eq!(found.len(), 1, "unexpected software included: {found:?}");
        assert_eq!(found[0].title, "Moonlighter");
        assert_eq!(found[0].app_id, "606150");
    }

    #[test]
    fn steam_patching_state_flags_precision() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("steamapps");
        let game = apps.join("common").join("Delta");
        fs::create_dir_all(&game).unwrap();
        let acf = apps.join("appmanifest_88.acf");

        // 4 (FullyInstalled), 6 (UpdateRequired|FullyInstalled), 518 (UpdatePaused|UpdateRequired|FullyInstalled)
        for flags in [4u32, 6, 518] {
            fs::write(
                &acf,
                format!(
                    r#""AppState" {{ "appid" "88" "name" "Delta" "installdir" "Delta" "StateFlags" "{flags}" }}"#
                ),
            )
            .unwrap();
            assert!(
                !steam_patching(&game),
                "StateFlags={flags} should not block compression"
            );
        }

        // Active downloading (0x100004) & staging (0x200004) must block
        for flags in [0x0010_0004u32, 0x0020_0004u32] {
            fs::write(
                &acf,
                format!(
                    r#""AppState" {{ "appid" "88" "name" "Delta" "installdir" "Delta" "StateFlags" "{flags}" }}"#
                ),
            )
            .unwrap();
            assert!(
                steam_patching(&game),
                "StateFlags=0x{flags:x} should detect active patch"
            );
        }
    }

    #[test]
    fn launcher_and_vendor_filters_allow_real_games() {
        assert!(!is_launcher_itself("Call of Duty: Vanguard"));
        assert!(is_launcher_itself("Riot Vanguard"));
        assert!(!is_non_game_vendor("Obsidian Entertainment", "Avowed"));
        assert!(is_non_game_vendor("Obsidian MD", "Obsidian"));
        assert!(!is_non_game_vendor(
            "Microsoft Corporation",
            "Halo Infinite"
        ));
        assert!(is_non_game_vendor(
            "Microsoft Corporation",
            "Microsoft Visual C++ 2022 Redistributable"
        ));
    }

    #[test]
    fn steam_game_allows_empty_or_missing_buildid() {
        let apps = Path::new(r"C:\Steam\steamapps");
        let acf_empty = r#""AppState" { "appid" "12345" "name" "TestGame" "installdir" "TestGame" "buildid" "" }"#;
        let g1 = steam_game(apps, acf_empty).expect("empty buildid should still parse game");
        assert_eq!(g1.app_id, "12345");
        assert_eq!(g1.build, None);

        let acf_non_num = r#""AppState" { "appid" "12345" "name" "TestGame" "installdir" "TestGame" "buildid" "dev" }"#;
        let g2 =
            steam_game(apps, acf_non_num).expect("non-numeric buildid should still parse game");
        assert_eq!(g2.build, None);
    }

    #[test]
    fn display_icon_handles_commas_and_rejects_helpers() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("Game, Deluxe Edition");
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Game.exe");
        let unins = dir.join("unins000.exe");
        fs::write(&exe, b"MZ").unwrap();
        fs::write(&unins, b"MZ").unwrap();

        let with_comma_only = format!("\"{}\"", exe.display());
        assert_eq!(parse_display_icon_exe(&with_comma_only), Some(exe.clone()));

        let with_index = format!("\"{}\",0", exe.display());
        assert_eq!(parse_display_icon_exe(&with_index), Some(exe.clone()));

        let with_neg_index = format!("\"{},-101\"", exe.display());
        assert_eq!(parse_display_icon_exe(&with_neg_index), Some(exe.clone()));

        let helper_icon = format!("{},0", unins.display());
        assert_eq!(parse_display_icon_exe(&helper_icon), None);

        // safe_relative_exe rejects absolute and parent traversal paths
        assert_eq!(safe_relative_exe(&dir, "Game.exe"), Some(exe));
        assert_eq!(safe_relative_exe(&dir, r"..\Game.exe"), None);
        assert_eq!(safe_relative_exe(&dir, r"C:\Windows\explorer.exe"), None);
    }
}
