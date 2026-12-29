use std::{
    collections::{HashSet, VecDeque},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Game,
    NeedsReview,
    NotGame,
}

#[derive(Clone, Debug)]
pub struct Classification {
    pub path: PathBuf,
    pub name: String,
    pub verdict: Verdict,
    pub score: i32,
    pub has_engine_sig: bool,
    pub engine: String,
    pub platform: String,
    pub signals: Vec<String>,
    pub reject_reason: Option<String>,
    pub kind_label: String,
    pub approx_bytes: u64,
    pub main_exe: Option<PathBuf>,
}

const SYSTEM_DIR_NAMES: [&str; 21] = [
    "windows",
    "windowsapps",
    "$recycle.bin",
    "system volume information",
    "appdata",
    "programdata",
    "drivers",
    "_commonredist",
    "commonredist",
    "directx",
    "vcredist",
    "redist",
    "__pycache__",
    "node_modules",
    ".git",
    "steamlibrary",
    "perflogs",
    "recovery",
    "msocache",
    "common files",
    "temp",
];

const COLLECTION_DIR_NAMES: [&str; 25] = [
    "games",
    "game",
    "pc games",
    "my games",
    "gog games",
    "epic games",
    "non-launcher",
    "nonlauncher",
    "non-steam",
    "nonsteam",
    "portable games",
    "portable",
    "installed games",
    "repacks",
    "repack",
    "koleksi",
    "koleksi game",
    "program files",
    "program files (x86)",
    "steamapps",
    "common",
    "xboxgames",
    "origin games",
    "ea games",
    "ubisoft",
];

const INTERNAL_GAME_SUBDIRS: [&str; 46] = [
    "bin",
    "binaries",
    "win64",
    "win32",
    "x64",
    "x86",
    "x86_64",
    "engine",
    "content",
    "data",
    "game",
    "assets",
    "resources",
    "media",
    "mods",
    "plugins",
    "r6",
    "red4ext",
    "archive",
    "pc",
    "retail",
    "system",
    "system64",
    "client",
    "shipping",
    "monobleedingedge",
    "il2cpp_data",
    "www",
    "js",
    "audio",
    "movies",
    "videos",
    "textures",
    "shaders",
    "sound",
    "sounds",
    "music",
    "localization",
    "locales",
    "lang",
    "languages",
    "config",
    "configs",
    "saves",
    "docs",
    "support",
];

const NON_GAME_EXES: &[(&str, &str)] = &[
    ("antigravity.exe", "IDE / AI coding agent (Antigravity)"),
    ("code.exe", "Editor kode Electron (VS Code)"),
    (
        "code - insiders.exe",
        "Editor kode Electron (VS Code Insiders)",
    ),
    ("vscodium.exe", "Editor kode Electron (VSCodium)"),
    ("cursor.exe", "Editor kode Electron (Cursor)"),
    ("windsurf.exe", "Editor kode Electron (Windsurf)"),
    ("trae.exe", "Editor kode Electron (Trae)"),
    ("kiro.exe", "Editor kode Electron (Kiro)"),
    ("zed.exe", "Editor kode (Zed)"),
    ("claude.exe", "Aplikasi AI desktop (Claude)"),
    ("chatgpt.exe", "Aplikasi AI desktop (ChatGPT)"),
    ("lm studio.exe", "Aplikasi AI lokal (LM Studio)"),
    ("ollama app.exe", "Aplikasi AI lokal (Ollama)"),
    ("obsidian.exe", "Aplikasi catatan Electron (Obsidian)"),
    ("githubdesktop.exe", "Klien Git Electron (GitHub Desktop)"),
    ("studio64.exe", "IDE pemrograman (Android Studio)"),
    ("webstorm64.exe", "IDE pemrograman (WebStorm)"),
    ("rider64.exe", "IDE pemrograman (Rider)"),
    ("clion64.exe", "IDE pemrograman (CLion)"),
    ("goland64.exe", "IDE pemrograman (GoLand)"),
    ("dbeaver.exe", "Aplikasi database (DBeaver)"),
    ("obs64.exe", "Aplikasi perekam / streaming (OBS)"),
    ("obs32.exe", "Aplikasi perekam / streaming (OBS)"),
    ("blender.exe", "Software 3D / modeling (Blender)"),
    ("vlc.exe", "Pemutar media (VLC)"),
    ("mpv.exe", "Pemutar media (mpv)"),
    ("stremio.exe", "Pemutar streaming (Stremio)"),
    ("ffmpeg.exe", "Utilitas konversi media (FFmpeg)"),
    ("handbrake.exe", "Utilitas konversi video (HandBrake)"),
    ("capcut.exe", "Aplikasi video editing (CapCut)"),
    ("photoshop.exe", "Aplikasi desain (Photoshop)"),
    ("illustrator.exe", "Aplikasi desain (Illustrator)"),
    ("afterfx.exe", "Aplikasi video editing (After Effects)"),
    ("premiere.exe", "Aplikasi video editing (Premiere)"),
    ("resolve.exe", "Aplikasi video editing (DaVinci Resolve)"),
    ("gimp-2.10.exe", "Aplikasi desain (GIMP)"),
    ("gimp-3.0.exe", "Aplikasi desain (GIMP)"),
    ("inkscape.exe", "Aplikasi desain vektor (Inkscape)"),
    ("krita.exe", "Aplikasi lukis digital (Krita)"),
    ("audacity.exe", "Aplikasi editor audio (Audacity)"),
    ("fl64.exe", "Aplikasi produksi musik (FL Studio)"),
    ("7zfm.exe", "Aplikasi arsip (7-Zip)"),
    ("winrar.exe", "Aplikasi arsip (WinRAR)"),
    ("chrome.exe", "Browser web (Chrome)"),
    ("msedge.exe", "Browser web (Edge)"),
    ("firefox.exe", "Browser web (Firefox)"),
    ("brave.exe", "Browser web (Brave)"),
    ("opera.exe", "Browser web (Opera)"),
    ("discord.exe", "Aplikasi chat Electron (Discord)"),
    ("spotify.exe", "Aplikasi musik (Spotify)"),
    ("telegram.exe", "Aplikasi pesan (Telegram)"),
    ("whatsapp.exe", "Aplikasi pesan (WhatsApp)"),
    ("slack.exe", "Aplikasi komunikasi (Slack)"),
    ("notion.exe", "Aplikasi catatan (Notion)"),
    ("zoom.exe", "Aplikasi konferensi video (Zoom)"),
    ("teams.exe", "Aplikasi rapat (Microsoft Teams)"),
    ("ms-teams.exe", "Aplikasi rapat (Microsoft Teams)"),
    ("figma.exe", "Aplikasi desain UI (Figma)"),
    ("postman.exe", "Aplikasi penguji API (Postman)"),
    ("python.exe", "Toolchain pemrograman (Python)"),
    ("node.exe", "Toolchain pemrograman (Node.js)"),
    ("rustc.exe", "Toolchain pemrograman (Rust)"),
    ("git.exe", "Toolchain pemrograman (Git)"),
    ("devenv.exe", "IDE pemrograman (Visual Studio)"),
    ("idea64.exe", "IDE pemrograman (IntelliJ IDEA)"),
    ("pycharm64.exe", "IDE pemrograman (PyCharm)"),
    ("notepad++.exe", "Editor teks (Notepad++)"),
    ("sublime_text.exe", "Editor teks (Sublime Text)"),
    ("wezterm-gui.exe", "Emulator terminal (WezTerm)"),
    ("alacritty.exe", "Emulator terminal (Alacritty)"),
    ("warp.exe", "Emulator terminal (Warp)"),
    ("powertoys.exe", "Utilitas sistem (PowerToys)"),
    ("sharex.exe", "Utilitas tangkapan layar (ShareX)"),
    ("parsec.exe", "Remote desktop (Parsec)"),
    ("moonlight.exe", "Game streaming client (Moonlight)"),
    ("sunshine.exe", "Game streaming host (Sunshine)"),
    ("wallpaper32.exe", "Utilitas wallpaper (Wallpaper Engine)"),
    ("wallpaper64.exe", "Utilitas wallpaper (Wallpaper Engine)"),
    ("lively.exe", "Utilitas wallpaper (Lively Wallpaper)"),
    ("rainmeter.exe", "Utilitas desktop (Rainmeter)"),
    ("anki.exe", "Aplikasi belajar (Anki)"),
    ("calibre.exe", "Aplikasi e-book (Calibre)"),
    ("bitwarden.exe", "Pengelola sandi (Bitwarden)"),
    ("1password.exe", "Pengelola sandi (1Password)"),
    ("tailscale.exe", "Jaringan VPN (Tailscale)"),
    ("wireguard.exe", "Jaringan VPN (WireGuard)"),
    ("idman.exe", "Aplikasi unduhan (IDM)"),
    ("qbittorrent.exe", "Aplikasi unduhan (qBittorrent)"),
    ("soffice.exe", "Aplikasi perkantoran (LibreOffice)"),
    ("winword.exe", "Aplikasi perkantoran (Word)"),
    ("excel.exe", "Aplikasi perkantoran (Excel)"),
    ("powerpnt.exe", "Aplikasi perkantoran (PowerPoint)"),
    ("acrobat.exe", "Pembaca PDF (Adobe Acrobat)"),
    ("acrord32.exe", "Pembaca PDF (Adobe Reader)"),
    ("docker desktop.exe", "Kontainerisasi (Docker Desktop)"),
    ("virtualbox.exe", "Mesin virtual (VirtualBox)"),
    ("vmware.exe", "Mesin virtual (VMware)"),
    ("msiafterburner.exe", "Utilitas hardware (MSI Afterburner)"),
    ("hwinfo64.exe", "Utilitas hardware (HWiNFO)"),
    ("cpuz.exe", "Utilitas hardware (CPU-Z)"),
    ("gpuz.exe", "Utilitas hardware (GPU-Z)"),
    ("everything.exe", "Utilitas pencarian file (Everything)"),
    ("winscp.exe", "Klien transfer file (WinSCP)"),
    ("filezilla.exe", "Klien FTP (FileZilla)"),
    ("anydesk.exe", "Akses jarak jauh (AnyDesk)"),
    ("teamviewer.exe", "Akses jarak jauh (TeamViewer)"),
    ("wireshark.exe", "Analisis jaringan (Wireshark)"),
    ("steam.exe", "Launcher game (Steam)"),
    ("epicgameslauncher.exe", "Launcher game (Epic Games)"),
    ("galaxyclient.exe", "Launcher game (GOG Galaxy)"),
    ("upc.exe", "Launcher game (Ubisoft Connect)"),
    ("ubisoftconnect.exe", "Launcher game (Ubisoft Connect)"),
    ("eadesktop.exe", "Launcher game (EA App)"),
    ("battle.net.exe", "Launcher game (Battle.net)"),
    ("riotclientservices.exe", "Launcher game (Riot Client)"),
    (
        "playnite.desktopapp.exe",
        "Pengelola library game (Playnite)",
    ),
    ("gamesqueeze.exe", "Utilitas kompresi (GameSqueeze)"),
    ("dsx.exe", "Utilitas controller (DSX)"),
    (
        "losslessscaling.exe",
        "Utilitas upscaling (Lossless Scaling)",
    ),
    (
        "borderlessgaming.exe",
        "Utilitas jendela (Borderless Gaming)",
    ),
    ("soundpad.exe", "Utilitas audio (Soundpad)"),
    (
        "controllercompanion.exe",
        "Utilitas controller (Controller Companion)",
    ),
    ("crosshairx.exe", "Utilitas overlay (Crosshair X)"),
    ("fpsmonitor.exe", "Utilitas monitoring (FPS Monitor)"),
    ("ovrtoolkit.exe", "Utilitas VR overlay (OVR Toolkit)"),
    ("xsoverlay.exe", "Utilitas VR overlay (XSOverlay)"),
    ("desktop+.exe", "Utilitas VR desktop (Desktop+)"),
    ("vtubestudio.exe", "Aplikasi VTuber (VTube Studio)"),
    ("voiceattack.exe", "Utilitas perintah suara (VoiceAttack)"),
    ("displayfusion.exe", "Utilitas monitor (DisplayFusion)"),
    ("aseprite.exe", "Aplikasi pixel art (Aseprite)"),
    ("3dmark.exe", "Aplikasi benchmark (3DMark)"),
    ("pcmark10.exe", "Aplikasi benchmark (PCMark 10)"),
    ("vrmark.exe", "Aplikasi benchmark (VRMark)"),
    ("rpgmv.exe", "Engine pembuatan game (RPG Maker MV)"),
    ("rpgmz.exe", "Engine pembuatan game (RPG Maker MZ)"),
    ("godot.exe", "Engine pembuatan game (Godot)"),
];

/// Folder installdir untuk utilitas/software background (termasuk dari Steam)
/// agar folder beserta seluruh subprocess pembantunya (mis. `wallpaper_engine\bin\winrtutil64.exe`)
/// tidak masuk Library game dan tidak memicu penundaan gaming lintas-game.
const BACKGROUND_UTILITY_DIRS: [&str; 24] = [
    "wallpaper_engine",
    "wallpaper engine",
    "wallpaper alive",
    "lively wallpaper",
    "dsx",
    "lossless scaling",
    "borderless gaming",
    "soundpad",
    "steamworks shared",
    "controller companion",
    "crosshair x",
    "fps monitor",
    "steamvr",
    "ovr toolkit",
    "xsoverlay",
    "desktop+",
    "vtube studio",
    "voiceattack",
    "displayfusion",
    "sharex",
    "obs studio",
    "blender",
    "aseprite",
    "3dmark",
];

/// Mengembalikan `true` jika nama file `.exe` termasuk software/utilitas non-game.
pub fn is_non_game_exe(exe_path: &Path) -> bool {
    let Some(name) = exe_path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let low = name.to_ascii_lowercase();
    NON_GAME_EXES.iter().any(|(exe, _)| *exe == low)
}

/// Mengembalikan `true` jika folder root adalah utilitas background / software non-game
/// (bukan game aktif) berdasarkan nama foldernya.
pub fn is_background_utility_root(root: &Path) -> bool {
    let Some(name) = root.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let low = name.trim().to_ascii_lowercase();
    BACKGROUND_UTILITY_DIRS.iter().any(|&dir| dir == low)
}

/// Pemeriksaan cepat (read-only, hanya level teratas + 1 level subfolder umum):
/// mengembalikan `true` jika folder memiliki `.exe` dan SEMUA `.exe` utamanya termasuk `NON_GAME_EXES`.
pub fn has_only_non_game_root_exes(dir: &Path) -> bool {
    const COMMON_EXE_SUBDIRS: [&str; 10] = [
        "binaries", "bin", "x64", "x86", "x86_64", "win64", "win32", "game", "shipping", "retail",
    ];
    let mut dirs_to_check = vec![dir.to_owned()];
    let mut found_exe = false;
    let mut idx = 0usize;
    while idx < dirs_to_check.len() {
        let cur = dirs_to_check[idx].clone();
        let is_root = idx == 0;
        idx += 1;
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let low = name.to_ascii_lowercase();
            if ft.is_dir() {
                if is_root && COMMON_EXE_SUBDIRS.contains(&low.as_str()) {
                    dirs_to_check.push(path);
                }
                continue;
            }
            if !ft.is_file() || !low.ends_with(".exe") {
                continue;
            }
            if low.contains("unins")
                || low.contains("crash")
                || low.contains("redist")
                || low.contains("setup")
            {
                continue;
            }
            found_exe = true;
            if !is_non_game_exe(&path) {
                return false;
            }
        }
    }
    found_exe
}

fn is_chromium_pak(rel_dir: &Path, fl: &str) -> bool {
    if !fl.ends_with(".pak") {
        return false;
    }
    if matches!(
        fl,
        "resources.pak"
            | "chrome_100_percent.pak"
            | "chrome_200_percent.pak"
            | "cef.pak"
            | "cef_100_percent.pak"
            | "cef_200_percent.pak"
            | "cef_extensions.pak"
            | "devtools_resources.pak"
            | "headless_lib_data.pak"
            | "nw_100_percent.pak"
            | "nw_200_percent.pak"
    ) {
        return true;
    }
    rel_dir.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("locales"))
    })
}

const MEDIA_EXTS: [&str; 13] = [
    "mkv", "mp4", "avi", "mov", "wmv", "mp3", "flac", "wav", "m4a", "pdf", "docx", "xlsx", "pptx",
];

const ARCHIVE_JUNK_EXTS: [&str; 5] = ["zip", "rar", "7z", "iso", "tar"];

const GAME_ASSET_EXTS: [&str; 43] = [
    "pak", "ucas", "utoc", "vpk", "wad", "bsa", "ba2", "esm", "rpf", "forge", "pck", "bank", "bnk",
    "bik", "bk2", "upk", "uasset", "assets", "bundle", "cpk", "mpq", "bdt", "bhd", "dcx", "xnb",
    "cas", "sb", "toc", "arc", "rpa", "xp3", "wem", "fsb", "usm", "sarc", "big", "vbf", "sdfdata",
    "dxbc", "cso", "fpk", "gpk", "sga",
];

const PE_GAME_IMPORTS: [&str; 28] = [
    "d3d12.dll",
    "d3d11.dll",
    "d3d10.dll",
    "d3d10_1.dll",
    "d3d9.dll",
    "dxgi.dll",
    "vulkan-1.dll",
    "opengl32.dll",
    "d3dcompiler_47.dll",
    "d3dcompiler_43.dll",
    "xinput1_4.dll",
    "xinput1_3.dll",
    "xinput9_1_0.dll",
    "dinput8.dll",
    "xaudio2_9.dll",
    "xaudio2_8.dll",
    "xaudio2_7.dll",
    "dsound.dll",
    "sdl2.dll",
    "sdl3.dll",
    "openal32.dll",
    "steam_api64.dll",
    "steam_api.dll",
    "bink2w64.dll",
    "binkw64.dll",
    "fmod.dll",
    "fmodstudio.dll",
    "nvapi64.dll",
];

/// Fast, strictly read-only PE Import Table scanner (< 1 ms, never executes the file).
/// Returns names of imported game-related graphics/input DLLs found in the PE import directory.
pub fn scan_pe_game_imports(exe_path: &Path) -> Vec<String> {
    let Ok(mut f) = fs::File::open(exe_path) else {
        return Vec::new();
    };
    let Ok(file_len) = f.metadata().map(|m| m.len()) else {
        return Vec::new();
    };
    if file_len < 256 {
        return Vec::new();
    }

    const MAX_HEADER_CAP: usize = 65_536;
    let max_head = file_len.min(MAX_HEADER_CAP as u64) as usize;

    // Read initial 4 KiB first, then extend up to SizeOfHeaders / section table end (capped 64 KiB).
    let init_len = max_head.min(4096);
    let mut hdr = vec![0u8; init_len];
    if f.read_exact(&mut hdr).is_err() {
        return Vec::new();
    }
    if &hdr[0..2] != b"MZ" {
        return Vec::new();
    }
    let pe_off = u32::from_le_bytes([hdr[60], hdr[61], hdr[62], hdr[63]]) as usize;
    let Some(opt_off) = pe_off.checked_add(24) else {
        return Vec::new();
    };
    let min_nt_need = opt_off.saturating_add(128).min(max_head);
    if min_nt_need > hdr.len() {
        let prev = hdr.len();
        hdr.resize(min_nt_need, 0);
        if f.read_exact(&mut hdr[prev..]).is_err() {
            return Vec::new();
        }
    }
    if opt_off.checked_add(2).is_none_or(|end| end > hdr.len())
        || &hdr[pe_off..pe_off + 4] != b"PE\0\0"
    {
        return Vec::new();
    }
    let num_sections = u16::from_le_bytes([hdr[pe_off + 6], hdr[pe_off + 7]]) as usize;
    let opt_size = u16::from_le_bytes([hdr[pe_off + 20], hdr[pe_off + 21]]) as usize;
    let magic = u16::from_le_bytes([hdr[opt_off], hdr[opt_off + 1]]);
    let dd_rel = match magic {
        0x10B => 96usize,  // PE32
        0x20B => 112usize, // PE32+
        _ => return Vec::new(),
    };
    if opt_size < dd_rel + 16 {
        return Vec::new();
    }

    let size_of_headers = opt_off
        .checked_add(64)
        .filter(|&end| end <= hdr.len())
        .map(|_| {
            u32::from_le_bytes([
                hdr[opt_off + 60],
                hdr[opt_off + 61],
                hdr[opt_off + 62],
                hdr[opt_off + 63],
            ]) as usize
        })
        .unwrap_or(0);
    let sec_start = opt_off.saturating_add(opt_size);
    let sec_end = sec_start.saturating_add(num_sections.min(256).saturating_mul(40));
    let want_hdr = sec_end.max(size_of_headers).min(max_head);
    if want_hdr > hdr.len() {
        let prev = hdr.len();
        hdr.resize(want_hdr, 0);
        if f.read_exact(&mut hdr[prev..]).is_err() {
            return Vec::new();
        }
    }

    // Validate NumberOfRvaAndSizes >= 2 and read DataDirectory[1] (Import Table)
    let num_rva_off = opt_off + dd_rel - 4;
    let imp_dd_off = opt_off + dd_rel + 8;
    if imp_dd_off.checked_add(8).is_none_or(|end| end > hdr.len()) {
        return Vec::new();
    }
    let num_rva_and_sizes = u32::from_le_bytes([
        hdr[num_rva_off],
        hdr[num_rva_off + 1],
        hdr[num_rva_off + 2],
        hdr[num_rva_off + 3],
    ]);
    if num_rva_and_sizes < 2 {
        return Vec::new();
    }
    let import_rva = u32::from_le_bytes([
        hdr[imp_dd_off],
        hdr[imp_dd_off + 1],
        hdr[imp_dd_off + 2],
        hdr[imp_dd_off + 3],
    ]);
    if import_rva == 0 {
        return Vec::new();
    }

    let mut sections: Vec<(u32, u32, u32)> = Vec::new(); // (vaddr, raw_size, raw_ptr)
    for i in 0..num_sections.min(256) {
        let Some(s) = sec_start.checked_add(i * 40) else {
            break;
        };
        if s.checked_add(40).is_none_or(|end| end > hdr.len()) {
            break;
        }
        let vaddr = u32::from_le_bytes([hdr[s + 12], hdr[s + 13], hdr[s + 14], hdr[s + 15]]);
        let rsize = u32::from_le_bytes([hdr[s + 16], hdr[s + 17], hdr[s + 18], hdr[s + 19]]);
        let rptr = u32::from_le_bytes([hdr[s + 20], hdr[s + 21], hdr[s + 22], hdr[s + 23]]);
        if rsize > 0 && rptr > 0 {
            sections.push((vaddr, rsize, rptr));
        }
    }

    let rva_to_off = |rva: u32| -> Option<u64> {
        for &(va, rsize, rptr) in &sections {
            if rsize > 0 && rptr > 0 && rva >= va && (rva - va) < rsize {
                return Some(u64::from(rptr) + u64::from(rva - va));
            }
        }
        None
    };

    let Some(imp_off) = rva_to_off(import_rva) else {
        return Vec::new();
    };
    if imp_off >= file_len {
        return Vec::new();
    }

    // Read up to 4 KiB of IMAGE_IMPORT_DESCRIPTOR entries (20 bytes each, max 200 DLLs)
    let read_sz = (file_len - imp_off).min(4096) as usize;
    let mut imp_buf = vec![0u8; read_sz];
    if f.seek(SeekFrom::Start(imp_off)).is_err() || f.read_exact(&mut imp_buf).is_err() {
        return Vec::new();
    }

    let mut name_offs: Vec<u64> = Vec::new();
    for desc in imp_buf.as_chunks::<20>().0 {
        let name_rva = u32::from_le_bytes([desc[12], desc[13], desc[14], desc[15]]);
        let first_thunk = u32::from_le_bytes([desc[16], desc[17], desc[18], desc[19]]);
        if name_rva == 0 && first_thunk == 0 {
            break;
        }
        if let Some(noff) = rva_to_off(name_rva)
            && noff < file_len
        {
            name_offs.push(noff);
        }
    }
    if name_offs.is_empty() {
        return Vec::new();
    }
    name_offs.sort_unstable();
    name_offs.dedup();

    // Read imported DLL names via a batched 8 KiB sliding window (typically 1 seek + 1 read total)
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut win = vec![0u8; 8192];
    let mut win_start: u64 = u64::MAX;
    let mut win_len: usize = 0;

    for noff in name_offs {
        let need_refill = win_start == u64::MAX
            || noff < win_start
            || noff >= win_start.saturating_add(win_len as u64)
            || ((win_start.saturating_add(win_len as u64) - noff) < 64
                && win_start.saturating_add(win_len as u64) < file_len);
        if need_refill {
            let want = (file_len - noff).min(win.len() as u64) as usize;
            if want == 0
                || f.seek(SeekFrom::Start(noff)).is_err()
                || f.read_exact(&mut win[..want]).is_err()
            {
                continue;
            }
            win_start = noff;
            win_len = want;
        }
        let rel = (noff - win_start) as usize;
        let slice_end = (rel + 64).min(win_len);
        let slice = &win[rel..slice_end];
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        let Ok(dll) = std::str::from_utf8(&slice[..end]) else {
            continue;
        };
        let lower = dll.to_ascii_lowercase();
        if PE_GAME_IMPORTS.iter().any(|&p| p == lower) && seen.insert(lower.clone()) {
            found.push(lower);
        }
    }
    found
}

/// Inspect a candidate folder (bounded depth <= 3, <= 2500 entries, < 5 ms typical)
/// and accurately classify whether it is a real game, borderline needing review, or non-game.
pub fn classify_folder(dir: &Path, strict: bool) -> Classification {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string());
    let lower_name = name.to_ascii_lowercase();

    let reject = |reason: &str, kind: &str, approx: u64| Classification {
        path: dir.to_owned(),
        name: name.clone(),
        verdict: Verdict::NotGame,
        score: 0,
        has_engine_sig: false,
        engine: String::new(),
        platform: "Non-Launcher".into(),
        signals: Vec::new(),
        reject_reason: Some(reason.to_owned()),
        kind_label: kind.to_owned(),
        approx_bytes: approx,
        main_exe: None,
    };

    if SYSTEM_DIR_NAMES.iter().any(|s| *s == lower_name) {
        return reject("Folder sistem / redistributable / launcher", "Sistem", 0);
    }

    // True bounded BFS up to depth 4, prioritizing executable/engine subdirs & capping files per dir
    // so massive asset/mod folders never starve discovery of main executables or engine DLLs.
    let mut queue: VecDeque<(PathBuf, PathBuf, usize)> =
        VecDeque::from([(dir.to_owned(), PathBuf::new(), 0)]);
    let mut visited_entries = 0usize;
    let mut total_bytes: u64 = 0;
    let mut media_bytes: u64 = 0;
    let mut archive_junk_bytes: u64 = 0;
    let mut game_asset_bytes: u64 = 0;
    let mut large_data_bytes: u64 = 0;

    let mut exes: Vec<(PathBuf, PathBuf, u64)> = Vec::new();
    let mut setup_exes = 0usize;
    let mut setup_bins = 0usize;
    let mut non_game_hit: Option<(&'static str, usize)> = None;
    let mut has_electron_asar = false;
    let mut has_chrome_elf = false;
    let mut has_chromium_runtime = false;
    let mut has_vscode_ide = false;
    let mut has_libegl = false;
    let mut has_libgles = false;
    let mut has_d3dcompiler_only = false;

    let mut launcher_platform: Option<&'static str> = None;
    let mut engine_tag: Option<String> = None;
    let mut score: i32 = 0;
    let mut signals: Vec<String> = Vec::new();
    let mut has_engine_sig = false;
    let mut has_ucas = false;
    let mut has_utoc = false;
    let mut middleware_hits = HashSet::new();

    let add_sig = |pts: i32, sig: String, signals: &mut Vec<String>, score: &mut i32| {
        if !signals.contains(&sig) {
            *score += pts;
            signals.push(sig);
        }
    };

    while let Some((cur, rel_dir, depth)) = queue.pop_front() {
        if visited_entries >= 4500 {
            break;
        }
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        let mut dir_files_seen = 0usize;
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let fname_os = entry.file_name();
            let fname = fname_os.to_string_lossy();
            let fl = fname.to_ascii_lowercase();
            let rel = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&fname_os)
            } else {
                rel_dir.join(&fname_os)
            };

            if ft.is_dir() {
                visited_entries += 1;
                if fl == ".egstore" && depth == 0 {
                    launcher_platform = Some("Epic");
                    has_engine_sig = true;
                    add_sig(
                        90,
                        "Metadata Epic Games (.egstore)".into(),
                        &mut signals,
                        &mut score,
                    );
                }
                if fl.ends_with("_data") && depth <= 1 {
                    let full_d = entry.path();
                    if full_d.join("globalgamemanagers").is_file()
                        || full_d.join("resources.assets").is_file()
                        || full_d.join("Managed").join("Assembly-CSharp.dll").is_file()
                    {
                        has_engine_sig = true;
                        engine_tag.get_or_insert_with(|| "Unity".into());
                        add_sig(65, format!("Unity ({fname})"), &mut signals, &mut score);
                    }
                }
                if fl == "engine" && depth <= 1 && entry.path().join("Binaries").is_dir() {
                    has_engine_sig = true;
                    engine_tag.get_or_insert_with(|| "Unreal Engine".into());
                    add_sig(
                        65,
                        "Unreal Engine (Engine/Binaries)".into(),
                        &mut signals,
                        &mut score,
                    );
                }
                if fl == "renpy" && depth <= 1 {
                    has_engine_sig = true;
                    engine_tag.get_or_insert_with(|| "Ren'Py".into());
                    add_sig(65, "Ren'Py Engine".into(), &mut signals, &mut score);
                }
                if (fl == "www" || fl == "data") && depth <= 1 {
                    let full_d = entry.path();
                    if full_d.join("data").join("System.json").is_file()
                        || full_d.join("System.json").is_file()
                        || full_d.join("js").join("rpg_core.js").is_file()
                    {
                        has_engine_sig = true;
                        engine_tag.get_or_insert_with(|| "RPG Maker".into());
                        add_sig(65, "RPG Maker MV/MZ".into(), &mut signals, &mut score);
                    }
                }
                if (fl == "battleye" || fl == "easyanticheat")
                    && middleware_hits.insert("anticheat")
                {
                    add_sig(
                        35,
                        format!("Anti-Cheat ({fname})"),
                        &mut signals,
                        &mut score,
                    );
                }
                if fl.contains("goldberg") && middleware_hits.insert("sdk") {
                    add_sig(35, "Steam Emu (Goldberg)".into(), &mut signals, &mut score);
                }
                if depth < 4 {
                    let priority_dir = matches!(
                        fl.as_str(),
                        "bin"
                            | "binaries"
                            | "win64"
                            | "win32"
                            | "x64"
                            | "x86"
                            | "game"
                            | "engine"
                            | "www"
                            | "js"
                            | "content"
                            | "paks"
                            | "archive"
                    ) || fl.ends_with("_data");
                    if priority_dir {
                        queue.push_front((entry.path(), rel, depth + 1));
                    } else {
                        queue.push_back((entry.path(), rel, depth + 1));
                    }
                }
                continue;
            }

            if !ft.is_file() {
                continue;
            }
            dir_files_seen += 1;
            let is_core_bin = fl.ends_with(".exe") || fl.ends_with(".dll");
            if dir_files_seen > 2000 && !is_core_bin {
                continue;
            }
            visited_entries += 1;
            if visited_entries > 4500 {
                break;
            }

            let sz = entry.metadata().map(|m| m.len()).unwrap_or(0);
            total_bytes = total_bytes.saturating_add(sz);

            // Launcher official metadata files inside custom folders
            if fl.starts_with("goggame-") && fl.ends_with(".info") {
                launcher_platform = Some("GOG");
                has_engine_sig = true;
                add_sig(
                    90,
                    "Metadata GOG (goggame-*.info)".into(),
                    &mut signals,
                    &mut score,
                );
            } else if fl == "microsoftgame.config" {
                launcher_platform = Some("Xbox");
                has_engine_sig = true;
                add_sig(
                    90,
                    "Metadata Xbox (MicrosoftGame.config)".into(),
                    &mut signals,
                    &mut score,
                );
            } else if fl == "uplay_install.state" {
                launcher_platform = Some("Ubisoft");
                has_engine_sig = true;
                add_sig(
                    90,
                    "Metadata Ubisoft Connect".into(),
                    &mut signals,
                    &mut score,
                );
            } else if fl == "installerdata.xml"
                && rel_dir
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("__installer")
            {
                launcher_platform = Some("EA");
                has_engine_sig = true;
                add_sig(85, "Metadata EA App".into(), &mut signals, &mut score);
            } else if fl == ".build.info" || fl == ".product.db" {
                launcher_platform = Some("Battle.net");
                has_engine_sig = true;
                add_sig(85, "Metadata Battle.net".into(), &mut signals, &mut score);
            } else if fl.ends_with(".mancpn")
                && rel_dir
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains(".egstore")
            {
                launcher_platform = Some("Epic");
                has_engine_sig = true;
                add_sig(
                    90,
                    "Metadata Epic Games (.egstore)".into(),
                    &mut signals,
                    &mut score,
                );
            }

            // Known non-game desktop apps / toolchains / Electron / Chromium / VS Code IDE forks
            if let Some((_, reason)) = NON_GAME_EXES.iter().find(|(exe, _)| *exe == fl)
                && non_game_hit.is_none_or(|(_, prev_depth)| depth < prev_depth)
            {
                non_game_hit = Some((*reason, depth));
            }
            if fl == "app.asar" {
                has_electron_asar = true;
            } else if fl == "chrome_elf.dll" {
                has_chrome_elf = true;
            } else if fl == "libegl.dll" {
                has_libegl = true;
            } else if fl == "libglesv2.dll" {
                has_libgles = true;
            } else if matches!(
                fl.as_str(),
                "resources.pak"
                    | "chrome_100_percent.pak"
                    | "chrome_200_percent.pak"
                    | "icudtl.dat"
                    | "v8_context_snapshot.bin"
                    | "snapshot_blob.bin"
                    | "vk_swiftshader.dll"
                    | "vk_swiftshader_icd.json"
                    | "libcef.dll"
                    | "cef.pak"
                    | "electron.exe"
            ) {
                has_chromium_runtime = true;
            } else if (fl == "product.json"
                && rel_dir
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("resources"))
                || (matches!(
                    fl.as_str(),
                    "antigravity.cmd" | "code.cmd" | "cursor.cmd" | "windsurf.cmd"
                ) && rel_dir
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("bin"))
            {
                has_vscode_ide = true;
            }

            // Engine signatures
            if fl == "unityplayer.dll" || fl == "gameassembly.dll" {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "Unity".into());
                add_sig(65, format!("Unity ({fname})"), &mut signals, &mut score);
            } else if fl.ends_with("-win64-shipping.exe") || fl.ends_with("-win32-shipping.exe") {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "Unreal Engine".into());
                add_sig(65, format!("Unreal ({fname})"), &mut signals, &mut score);
            } else if fl == "re_chunk_000.pak" {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "RE Engine".into());
                add_sig(
                    65,
                    "RE Engine (re_chunk_000.pak)".into(),
                    &mut signals,
                    &mut score,
                );
            } else if fl == "data.win" && depth <= 1 {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "GameMaker".into());
                add_sig(65, "GameMaker (data.win)".into(), &mut signals, &mut score);
            } else if fl == "crysystem.dll" {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "CryEngine".into());
                add_sig(
                    65,
                    "CryEngine (crysystem.dll)".into(),
                    &mut signals,
                    &mut score,
                );
            } else if fl == "tier0.dll" {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "Source Engine".into());
                add_sig(
                    60,
                    "Source Engine (tier0.dll)".into(),
                    &mut signals,
                    &mut score,
                );
            } else if (fl.starts_with("rgss") && fl.ends_with(".dll"))
                || fl == "rmmz_core.js"
                || fl == "rpg_core.js"
            {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "RPG Maker".into());
                add_sig(65, "RPG Maker".into(), &mut signals, &mut score);
            } else if fl == "monogame.framework.dll"
                || fl == "fna.dll"
                || (fl.starts_with("microsoft.xna.framework") && fl.ends_with(".dll"))
            {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "MonoGame / XNA".into());
                add_sig(
                    65,
                    format!("MonoGame/XNA ({fname})"),
                    &mut signals,
                    &mut score,
                );
            } else if fl == "love.dll" {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "LÖVE2D".into());
                add_sig(65, "LÖVE2D (love.dll)".into(), &mut signals, &mut score);
            } else if fl.ends_with(".pck") && depth <= 1 && sz >= 256 * 1024 {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "Godot".into());
                add_sig(60, format!("Godot ({fname})"), &mut signals, &mut score);
            } else if fl.ends_with(".rpa") && sz >= 256 * 1024 {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "Ren'Py".into());
                add_sig(60, format!("Ren'Py ({fname})"), &mut signals, &mut score);
            } else if fl.ends_with(".xp3") && sz >= (1 << 20) {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "Kirikiri".into());
                add_sig(60, format!("Kirikiri ({fname})"), &mut signals, &mut score);
            } else if fl.ends_with(".archive") && sz >= (10 << 20) {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "REDengine".into());
                add_sig(60, "REDengine (.archive)".into(), &mut signals, &mut score);
            } else if fl.ends_with(".rpf") && sz >= (10 << 20) {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "RAGE Engine".into());
                add_sig(60, "RAGE Engine (.rpf)".into(), &mut signals, &mut score);
            } else if fl == "cascat.cat" || (fl.ends_with(".cas") && sz >= (10 << 20)) {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "Frostbite".into());
                add_sig(60, "Frostbite (.cas)".into(), &mut signals, &mut score);
            } else if (fl == "data0.bdt" || fl == "data1.bdt" || fl.ends_with(".bhd"))
                && sz >= (1 << 20)
            {
                has_engine_sig = true;
                engine_tag.get_or_insert_with(|| "FromSoftware".into());
                add_sig(
                    60,
                    "FromSoftware (.bdt/.bhd)".into(),
                    &mut signals,
                    &mut score,
                );
            }

            if fl.ends_with(".ucas") {
                has_ucas = true;
            }
            if fl.ends_with(".utoc") {
                has_utoc = true;
            }

            // Game middleware & store runtime DLLs (capped contribution so one category doesn't dominate alone)
            let mw_pts = if middleware_hits.len() < 2 { 35 } else { 15 };
            if matches!(
                fl.as_str(),
                "steam_api.dll"
                    | "steam_api64.dll"
                    | "steamclient64.dll"
                    | "steamclient.dll"
                    | "eossdk-win64-shipping.dll"
                    | "eossdk-win32-shipping.dll"
                    | "galaxy64.dll"
                    | "xgameruntime.dll"
                    | "uplay_r1_loader64.dll"
                    | "uplay_r1_loader.dll"
                    | "uplay_r2_loader64.dll"
                    | "upc_r2_loader64.dll"
                    | "eawebkit.dll"
                    | "steam_emu.ini"
                    | "onlinefix.ini"
                    | "onlinefix64.dll"
                    | "codex.ini"
                    | "rune.ini"
                    | "flt.ini"
                    | "tenoke.ini"
                    | "smartsteamemu.ini"
                    | "cream_api.ini"
            ) {
                if middleware_hits.insert("sdk") {
                    add_sig(
                        mw_pts,
                        format!("Game SDK ({fname})"),
                        &mut signals,
                        &mut score,
                    );
                }
            } else if fl.starts_with("oo2core_") && fl.ends_with(".dll") {
                if middleware_hits.insert("oodle") {
                    add_sig(mw_pts, format!("Oodle ({fname})"), &mut signals, &mut score);
                }
            } else if fl == "dstorage.dll" || fl == "dstoragecore.dll" {
                if middleware_hits.insert("ds") {
                    add_sig(mw_pts, "DirectStorage DLL".into(), &mut signals, &mut score);
                }
            } else if fl.starts_with("nvngx_dlss")
                || fl.starts_with("amd_fidelityfx")
                || fl.starts_with("ffx_fsr")
                || fl == "libxess.dll"
                || fl == "sl.interposer.dll"
            {
                if middleware_hits.insert("upscaler") {
                    add_sig(
                        mw_pts,
                        format!("Upscaler ({fname})"),
                        &mut signals,
                        &mut score,
                    );
                }
            } else if (fl.starts_with("fmod") && fl.ends_with(".dll"))
                || fl == "aksoundengine.dll"
                || fl == "bink2w64.dll"
                || fl == "binkw64.dll"
                || fl == "sdl2.dll"
                || fl == "sdl3.dll"
                || fl == "openal32.dll"
            {
                if middleware_hits.insert("audio") {
                    add_sig(
                        mw_pts.min(25),
                        format!("Game Runtime ({fname})"),
                        &mut signals,
                        &mut score,
                    );
                }
            } else if fl == "d3dcompiler_47.dll" {
                has_d3dcompiler_only = true;
            } else if matches!(
                fl.as_str(),
                "d3dcompiler_43.dll"
                    | "dxcompiler.dll"
                    | "dxil.dll"
                    | "nvapi64.dll"
                    | "amd_ags_x64.dll"
                    | "xinput1_3.dll"
                    | "xinput1_4.dll"
            ) || (fl.starts_with("gfsdk_") && fl.ends_with(".dll"))
                || (fl.starts_with("d3dx9_") && fl.ends_with(".dll"))
            {
                if middleware_hits.insert("gfx_rt") {
                    add_sig(
                        25,
                        format!("DirectX/GPU Runtime ({fname})"),
                        &mut signals,
                        &mut score,
                    );
                }
            } else if fl.starts_with("physx")
                && fl.ends_with(".dll")
                && middleware_hits.insert("physx")
            {
                add_sig(mw_pts, "PhysX Runtime".into(), &mut signals, &mut score);
            }

            // Classify extensions
            if let Some(ext) = Path::new(&fl).extension().and_then(|e| e.to_str()) {
                if ext == "exe" {
                    if fl == "setup.exe"
                        || fl == "install.exe"
                        || fl.starts_with("setup-")
                        || fl.contains("installer")
                    {
                        setup_exes += 1;
                    } else if !crate::icons::is_helper_exe(&fl) {
                        exes.push((entry.path(), rel.clone(), sz));
                    }
                } else if ext == "bin" && (fl.starts_with("fg-") || fl.starts_with("setup-")) {
                    setup_bins += 1;
                } else if MEDIA_EXTS.contains(&ext) {
                    media_bytes = media_bytes.saturating_add(sz);
                } else if ARCHIVE_JUNK_EXTS.contains(&ext) {
                    archive_junk_bytes = archive_junk_bytes.saturating_add(sz);
                } else if GAME_ASSET_EXTS.contains(&ext) && !is_chromium_pak(&rel_dir, &fl) {
                    game_asset_bytes = game_asset_bytes.saturating_add(sz);
                } else if matches!(ext, "dat" | "bin" | "img" | "vfs" | "obb" | "data")
                    && sz >= (50 << 20)
                {
                    large_data_bytes = large_data_bytes.saturating_add(sz);
                }
            }
        }
    }

    if has_libegl && has_libgles {
        has_chromium_runtime = true;
    }

    if has_d3dcompiler_only
        && !has_chromium_runtime
        && !has_electron_asar
        && !has_chrome_elf
        && !has_vscode_ide
        && !has_libegl
        && !has_libgles
        && middleware_hits.insert("gfx_rt")
    {
        add_sig(
            25,
            "DirectX/GPU Runtime (d3dcompiler_47.dll)".into(),
            &mut signals,
            &mut score,
        );
    }

    if has_ucas && has_utoc {
        has_engine_sig = true;
        engine_tag.get_or_insert_with(|| "Unreal Engine".into());
        add_sig(
            65,
            "Unreal IO Store (.ucas/.utoc)".into(),
            &mut signals,
            &mut score,
        );
    }

    // Layer 1 hard-reject checks
    if has_vscode_ide && !has_engine_sig {
        return reject(
            "IDE / editor kode Electron (VS Code / Antigravity / fork)",
            "App",
            total_bytes,
        );
    }

    let has_game_mw = middleware_hits.contains("sdk")
        || middleware_hits.contains("oodle")
        || middleware_hits.contains("audio")
        || middleware_hits.contains("physx")
        || middleware_hits.contains("upscaler")
        || middleware_hits.contains("anticheat");
    if (has_electron_asar || has_chrome_elf || has_chromium_runtime)
        && !has_engine_sig
        && !has_game_mw
    {
        return reject(
            "Aplikasi desktop Electron / Chromium (bukan game)",
            "App",
            total_bytes,
        );
    }

    if setup_exes > 0 && exes.is_empty() {
        return reject(
            if setup_bins > 0 {
                "Installer mentah (setup.exe + *.bin) belum terpasang"
            } else {
                "Folder installer / setup, bukan game terpasang"
            },
            "Installer",
            total_bytes,
        );
    }

    // When a known non-game utility (e.g. tools/ffmpeg.exe) only appears in a deeper subfolder,
    // prefer non-utility executables so a large bundled helper binary cannot mask the main game exe.
    let main_exe = if !non_game_hit.is_some_and(|(_, d)| d == 0) {
        let non_util_exes: Vec<(PathBuf, PathBuf, u64)> = exes
            .iter()
            .filter(|(full, _, _)| !is_non_game_exe(full))
            .cloned()
            .collect();
        crate::icons::pick_best_exe(&non_util_exes).or_else(|| crate::icons::pick_best_exe(&exes))
    } else {
        crate::icons::pick_best_exe(&exes)
    };
    if main_exe.is_none() {
        if media_bytes > 0 && media_bytes * 10 >= total_bytes * 6 {
            return reject(
                "Hanya berkas media (video/audio/dokumen), tanpa .exe game",
                "Media",
                total_bytes,
            );
        }
        if archive_junk_bytes > 0 && archive_junk_bytes * 10 >= total_bytes * 6 {
            return reject(
                "Hanya berkas arsip (.zip/.rar/.7z/.iso), belum diekstrak",
                "Arsip",
                total_bytes,
            );
        }
        return reject(
            "Tidak ditemukan executable (.exe) game utama",
            "Folder",
            total_bytes,
        );
    }

    // Media/archive dominated folder check even if a stray exe exists
    if total_bytes > 0
        && !has_engine_sig
        && (media_bytes + archive_junk_bytes) * 10 >= total_bytes * 7
    {
        return reject(
            "Mayoritas isi adalah media atau arsip mentah (>70%)",
            "Media",
            total_bytes,
        );
    }

    // Layer 2: PE Import Table read-only check on the main executable
    let mut has_pe_import = false;
    let mut has_pe_3d = false;
    let mut has_pe_3d_modern = false;
    if let Some(ref exe) = main_exe {
        let imports = scan_pe_game_imports(exe);
        if !imports.is_empty() {
            has_pe_import = true;
            has_pe_3d_modern = imports.iter().any(|i| {
                matches!(
                    i.as_str(),
                    "d3d12.dll" | "d3d11.dll" | "dxgi.dll" | "vulkan-1.dll"
                )
            });
            has_pe_3d = has_pe_3d_modern || imports.iter().any(|i| i == "opengl32.dll");
            let strong_pe = imports.iter().any(|i| {
                matches!(
                    i.as_str(),
                    "d3d12.dll"
                        | "vulkan-1.dll"
                        | "xinput1_4.dll"
                        | "xinput1_3.dll"
                        | "xinput9_1_0.dll"
                        | "dinput8.dll"
                        | "xaudio2_9.dll"
                        | "xaudio2_8.dll"
                        | "xaudio2_7.dll"
                        | "dsound.dll"
                        | "sdl2.dll"
                        | "sdl3.dll"
                        | "openal32.dll"
                        | "steam_api64.dll"
                        | "steam_api.dll"
                        | "bink2w64.dll"
                        | "binkw64.dll"
                        | "fmod.dll"
                        | "fmodstudio.dll"
                        | "nvapi64.dll"
                )
            });
            let api_lbl = if imports.iter().any(|i| i == "d3d12.dll") {
                "DirectX 12"
            } else if imports.iter().any(|i| i == "vulkan-1.dll") {
                "Vulkan"
            } else if imports.iter().any(|i| i == "d3d11.dll" || i == "dxgi.dll") {
                "DirectX 11"
            } else if imports.iter().any(|i| i == "opengl32.dll") {
                "OpenGL"
            } else if imports.iter().any(|i| i.starts_with("sdl")) {
                "SDL"
            } else {
                "Game Input/Audio"
            };
            engine_tag.get_or_insert_with(|| api_lbl.into());
            add_sig(
                if strong_pe { 35 } else { 20 },
                format!("PE Import ({api_lbl})"),
                &mut signals,
                &mut score,
            );
        }
    }

    // Hard-reject known non-game executables when the main executable itself is a non-game app,
    // or when no strong game evidence (engine signature, game middleware, or 3D PE imports) exists.
    let main_exe_non_game = main_exe
        .as_ref()
        .and_then(|p| p.file_name()?.to_str())
        .and_then(|n| {
            let low = n.to_ascii_lowercase();
            NON_GAME_EXES
                .iter()
                .find(|(exe, _)| *exe == low)
                .map(|(_, reason)| *reason)
        });
    if let Some(reason) = main_exe_non_game
        && !has_engine_sig
    {
        return reject(reason, "App", total_bytes);
    }
    if let Some((reason, _)) = non_game_hit
        && !has_engine_sig
        && !has_game_mw
        && !has_pe_3d
    {
        return reject(reason, "App", total_bytes);
    }

    // Minimum size sanity check (prevents tiny utility/config/save folders from false positives)
    const MIN_BYTES: u64 = 50 << 20;
    if total_bytes < MIN_BYTES && !has_engine_sig && middleware_hits.is_empty() && !has_pe_import {
        return reject(
            "Ukuran terlalu kecil (< 50 MiB) tanpa sidik jari engine game",
            "Kecil",
            total_bytes,
        );
    }

    // Asset archives dominance bonus
    if game_asset_bytes >= (15 << 20)
        || (total_bytes > 0
            && game_asset_bytes * 10 >= total_bytes * 3
            && game_asset_bytes >= (1 << 20))
    {
        add_sig(
            25,
            "Arsip aset game (.pak/.rpf/.assets)".into(),
            &mut signals,
            &mut score,
        );
    } else if large_data_bytes >= (100 << 20)
        && (has_pe_import || !middleware_hits.is_empty() || has_engine_sig)
    {
        add_sig(
            20,
            "Berkas data game besar (>100 MiB)".into(),
            &mut signals,
            &mut score,
        );
    }

    if total_bytes >= (200 << 20)
        && (has_engine_sig || !middleware_hits.is_empty() || game_asset_bytes > 0 || has_pe_import)
    {
        score += 15;
    }

    // Layer 3: Electron / Chromium desktop app penalty for remaining edge cases with game middleware.
    // Skip penalty when strong game middleware AND modern 3D PE imports (DX11/12/Vulkan) are present,
    // as many modern games bundle CEF for in-game browsers/overlays.
    let has_cef_game_proof = has_game_mw && has_pe_3d_modern && !has_electron_asar;
    if (has_electron_asar || has_chrome_elf || has_chromium_runtime)
        && !has_engine_sig
        && !has_cef_game_proof
    {
        score -= 55;
        if score < 35 {
            return reject(
                "Aplikasi desktop Electron / Chromium (bukan game)",
                "App",
                total_bytes,
            );
        }
    }

    let threshold = if strict { 75 } else { 60 };
    let clamped = score.clamp(0, 100);
    let (verdict, reject_reason) = if clamped >= threshold {
        (Verdict::Game, None)
    } else if clamped >= 35 {
        (Verdict::NeedsReview, None)
    } else {
        (
            Verdict::NotGame,
            Some("Tidak cukup bukti sebagai folder game (tanpa engine/DLL/grafis 3D)".into()),
        )
    };

    if launcher_platform.is_none()
        && dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("epic games"))
    {
        launcher_platform = Some("Epic");
    }

    Classification {
        path: dir.to_owned(),
        name,
        verdict,
        score: clamped,
        has_engine_sig,
        engine: engine_tag.unwrap_or_else(|| "Custom Engine".into()),
        platform: launcher_platform.unwrap_or("Non-Launcher").into(),
        signals,
        reject_reason,
        kind_label: if matches!(verdict, Verdict::Game) {
            "Game".into()
        } else if matches!(verdict, Verdict::NeedsReview) {
            "Tinjau".into()
        } else {
            "Bukan game".into()
        },
        approx_bytes: total_bytes,
        main_exe,
    }
}

#[derive(Clone, Debug, Default)]
pub struct CustomScanReport {
    pub root: PathBuf,
    pub games: Vec<Classification>,
    pub review: Vec<Classification>,
    pub skipped: Vec<Classification>,
}

/// Return localized `(kind_label, reason_line)` for `CustomFoldersModal` without mutating stored data.
pub fn localize_classification(c: &Classification, en: bool) -> (String, String) {
    if !en {
        let reason = if let Some(ref rej) = c.reject_reason {
            rej.clone()
        } else if c.signals.is_empty() {
            c.engine.clone()
        } else {
            format!("{} · {}", c.engine, c.signals.join(", "))
        };
        return (c.kind_label.clone(), reason);
    }
    let kind = match c.kind_label.as_str() {
        "Tinjau" => "Review",
        "Bukan game" => "Not a game",
        "Sistem" => "System",
        "Arsip" => "Archive",
        "Kecil" => "Small",
        other => other,
    }
    .to_owned();
    let reason = if let Some(ref rej) = c.reject_reason {
        let r = rej.as_str();
        if r.contains("Folder sistem") {
            "System / redistributable / launcher folder".to_owned()
        } else if r.contains("Installer mentah") {
            "Uninstalled repack / setup installer (setup.exe + *.bin)".to_owned()
        } else if r.contains("Folder installer") {
            "Installer / setup folder, not an installed game".to_owned()
        } else if r.contains("Hanya berkas media") {
            "Media/document files only, no game executable".to_owned()
        } else if r.contains("Hanya berkas arsip") {
            "Compressed archive files (.zip/.rar/.7z/.iso) only".to_owned()
        } else if r.contains("Tidak ditemukan executable") {
            "No main game executable (.exe) found".to_owned()
        } else if r.contains("Mayoritas isi adalah media") {
            "Mostly raw media or archive files (>70%)".to_owned()
        } else if r.contains("Ukuran terlalu kecil") {
            "Folder too small (< 50 MiB) with no game engine signatures".to_owned()
        } else if r.contains("IDE / editor kode") {
            "Electron code editor / IDE (VS Code / Antigravity / fork)".to_owned()
        } else if r.contains("IDE / AI coding agent") {
            "AI coding IDE / agent (Antigravity)".to_owned()
        } else if r.contains("Aplikasi desktop Electron") {
            "Electron / Chromium desktop app (not a game)".to_owned()
        } else if r.contains("Tidak cukup bukti") {
            "Not enough game signals (no engine, game DLL, or 3D graphics imports)".to_owned()
        } else if let Some(rest) = r.strip_prefix("Aplikasi ") {
            format!("Desktop app ({rest})")
        } else if let Some(rest) = r.strip_prefix("Browser web ") {
            format!("Web browser {rest}")
        } else if let Some(rest) = r.strip_prefix("Utilitas ") {
            format!("Utility ({rest})")
        } else if let Some(rest) = r.strip_prefix("Launcher game ") {
            format!("Game launcher {rest}")
        } else {
            r.to_owned()
        }
    } else if c.signals.is_empty() {
        c.engine.clone()
    } else {
        let sigs: Vec<String> = c
            .signals
            .iter()
            .map(|s| {
                s.replace("Override manual", "Manual override")
                    .replace("Arsip aset game", "Game asset archives")
                    .replace("Berkas data game besar", "Large game data files")
            })
            .collect();
        format!("{} · {}", c.engine, sigs.join(", "))
    };
    (kind, reason)
}

fn is_collection_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    COLLECTION_DIR_NAMES.iter().any(|&c| c == lower)
}

fn is_internal_subdir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    INTERNAL_GAME_SUBDIRS.iter().any(|&c| c == lower) || lower.ends_with("_data")
}

/// Fast depth-0 probe: returns true when `dir` directly contains a non-helper game `.exe`
/// or an unambiguous root-level engine/launcher marker (so it's a single game root, not a collection).
fn has_direct_game_root_markers(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    let mut has_engine_dir = false;
    let mut has_binaries_child = false;
    for entry in rd.flatten().take(256) {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let fl = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if ft.is_dir() {
            if fl == ".egstore" {
                return true;
            }
            if fl.ends_with("_data")
                && (entry.path().join("globalgamemanagers").is_file()
                    || entry.path().join("resources.assets").is_file())
            {
                return true;
            }
            if fl == "engine" && entry.path().join("Binaries").is_dir() {
                has_engine_dir = true;
            }
            if entry.path().join("Binaries").is_dir() {
                has_binaries_child = true;
            }
            if fl == "renpy" {
                return true;
            }
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        if (fl.ends_with(".exe")
            && fl != "setup.exe"
            && fl != "install.exe"
            && !fl.starts_with("setup-")
            && !fl.contains("installer")
            && !crate::icons::is_helper_exe(&fl)
            && !NON_GAME_EXES.iter().any(|(e, _)| *e == fl))
            || matches!(
                fl.as_str(),
                "unityplayer.dll"
                    | "gameassembly.dll"
                    | "data.win"
                    | "microsoftgame.config"
                    | "uplay_install.state"
                    | ".build.info"
                    | "re_chunk_000.pak"
                    | "monogame.framework.dll"
                    | "fna.dll"
                    | "love.dll"
            )
            || (fl.starts_with("goggame-") && fl.ends_with(".info"))
        {
            return true;
        }
    }
    has_engine_dir && has_binaries_child
}

fn direct_child_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut children: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
        .map(|e| e.path())
        .collect();
    children.sort();
    children
}

fn norm_detect_key(p: &Path) -> String {
    p.canonicalize()
        .unwrap_or_else(|_| p.to_owned())
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase()
}

fn is_candidate_game_child(child: &Path) -> bool {
    let Some(cname) = child.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let clower = cname.to_ascii_lowercase();
    if SYSTEM_DIR_NAMES.iter().any(|&s| s == clower) || is_internal_subdir_name(&clower) {
        return false;
    }
    if has_direct_game_root_markers(child) {
        return true;
    }
    let Ok(rd) = fs::read_dir(child) else {
        return false;
    };
    rd.flatten().take(64).any(|e| {
        e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink())
            && e.file_name().to_str().is_some_and(|n| {
                let l = n.to_ascii_lowercase();
                matches!(l.as_str(), "bin" | "binaries" | "engine" | "x64" | "win64")
                    || l.ends_with("_data")
            })
    })
}

/// Scan a user-selected custom folder (or auto-discovered collection root):
/// - Drive roots (`D:\`) and collection roots (`D:\Games`) always expand into individual games.
/// - Single game folders (including those whose `.exe` lives in `bin/x64/` or `Game/`) classify directly.
/// - Wrapper category subfolders (`D:\Games\RPG\Witcher 3`) automatically descend to depth 2.
pub fn scan_custom_root(
    root: &Path,
    strict: bool,
    forced_paths: &HashSet<String>,
    ignored_paths: &HashSet<String>,
) -> CustomScanReport {
    let mut report = CustomScanReport {
        root: root.to_owned(),
        ..Default::default()
    };
    let root_name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let is_drive_root = root.file_name().is_none();
    let children = direct_child_dirs(root);

    if !is_drive_root {
        let self_key = norm_detect_key(root);
        if forced_paths.contains(&self_key) {
            let mut c = classify_folder(root, strict);
            c.verdict = Verdict::Game;
            c.score = 100;
            c.signals.push("Override manual".into());
            report.games.push(c);
            return report;
        }

        // Only short-circuit as a single game when `root` is NOT a known collection container,
        // does not already contain multiple candidate game subfolders, AND directly exhibits
        // root-level game markers.
        let looks_like_multi_game_root = children
            .iter()
            .filter(|c| is_candidate_game_child(c))
            .take(2)
            .count()
            >= 2;
        if !is_collection_name(&root_name)
            && !looks_like_multi_game_root
            && has_direct_game_root_markers(root)
        {
            let self_cls = classify_folder(root, strict);
            if self_cls.verdict == Verdict::Game {
                report.games.push(self_cls);
                return report;
            }
        }
    }

    // If `root` has no direct markers and is not a collection/drive root, check whether its children
    // are just internal game subdirectories (e.g. `Cyberpunk 2077/{bin,archive,engine}` or `Elden Ring/Game`).
    if !is_drive_root && !is_collection_name(&root_name) {
        let non_internal_children: Vec<&PathBuf> = children
            .iter()
            .filter(|c| {
                c.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !is_internal_subdir_name(n))
            })
            .collect();
        if non_internal_children.is_empty() {
            let self_cls = classify_folder(root, strict);
            match self_cls.verdict {
                Verdict::Game => report.games.push(self_cls),
                Verdict::NeedsReview => report.review.push(self_cls),
                Verdict::NotGame => report.skipped.push(self_cls),
            }
            return report;
        }
    }

    let push_cls = |cls: Classification, rep: &mut CustomScanReport| match cls.verdict {
        Verdict::Game => rep.games.push(cls),
        Verdict::NeedsReview => rep.review.push(cls),
        Verdict::NotGame => rep.skipped.push(cls),
    };

    for child in children {
        let cname = child
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let clower = cname.to_ascii_lowercase();
        if SYSTEM_DIR_NAMES.iter().any(|&s| s == clower) {
            continue;
        }
        let ckey = norm_detect_key(&child);
        if ignored_paths.contains(&ckey) {
            continue;
        }
        if forced_paths.contains(&ckey) {
            let mut c = classify_folder(&child, strict);
            c.verdict = Verdict::Game;
            c.score = 100;
            c.signals.push("Override manual".into());
            report.games.push(c);
            continue;
        }

        // Depth-2 expansion for wrapper category folders (e.g. `D:\Games\RPG\Witcher 3` or `D:\Games\Non-Steam\Hades`)
        let mut cached_grandchildren: Option<Vec<PathBuf>> = None;
        let child_is_wrapper = is_collection_name(&cname)
            || (!has_direct_game_root_markers(&child) && {
                let grand = direct_child_dirs(&child);
                let non_int = grand
                    .iter()
                    .filter(|g| {
                        g.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| !is_internal_subdir_name(n))
                    })
                    .count();
                let is_wrap = non_int >= 1
                    && !grand.iter().any(|g| {
                        g.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                            let l = n.to_ascii_lowercase();
                            l == "bin" || l == "binaries" || l == "engine" || l.ends_with("_data")
                        })
                    });
                if is_wrap {
                    cached_grandchildren = Some(grand);
                }
                is_wrap
            });

        if child_is_wrapper {
            let grandchildren = cached_grandchildren.unwrap_or_else(|| direct_child_dirs(&child));
            let mut sub_games = Vec::new();
            let mut sub_review = Vec::new();
            let mut sub_skipped = Vec::new();
            for gc in grandchildren {
                let gname = gc
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if SYSTEM_DIR_NAMES.iter().any(|&s| s == gname) {
                    continue;
                }
                let gkey = norm_detect_key(&gc);
                if ignored_paths.contains(&gkey) {
                    continue;
                }
                if forced_paths.contains(&gkey) {
                    let mut c = classify_folder(&gc, strict);
                    c.verdict = Verdict::Game;
                    c.score = 100;
                    c.signals.push("Override manual".into());
                    sub_games.push(c);
                    continue;
                }
                let gcls = classify_folder(&gc, strict);
                match gcls.verdict {
                    Verdict::Game => sub_games.push(gcls),
                    Verdict::NeedsReview => sub_review.push(gcls),
                    Verdict::NotGame => sub_skipped.push(gcls),
                }
            }
            if !sub_games.is_empty() || !sub_review.is_empty() || is_collection_name(&cname) {
                report.games.extend(sub_games);
                report.review.extend(sub_review);
                report.skipped.extend(sub_skipped);
                continue;
            }
        }

        let cls = classify_folder(&child, strict);
        push_cls(cls, &mut report);
    }

    // Fallback: if user picked a single game with unusual non-internal subfolders and 0 child games
    // were detected, try classifying `root` itself!
    if !is_drive_root
        && !is_collection_name(&root_name)
        && report.games.is_empty()
        && report.review.is_empty()
    {
        let self_cls = classify_folder(root, strict);
        if self_cls.verdict == Verdict::Game || self_cls.verdict == Verdict::NeedsReview {
            report.skipped.clear();
            push_cls(self_cls, &mut report);
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_unreal_unity_and_gog_games() {
        let tmp = tempfile::tempdir().unwrap();

        // Unreal game
        let ue = tmp.path().join("PalworldPortable");
        fs::create_dir_all(ue.join(r"Pal\Binaries\Win64")).unwrap();
        fs::create_dir_all(ue.join(r"Pal\Content\Paks")).unwrap();
        fs::write(
            ue.join(r"Pal\Binaries\Win64\Palworld-Win64-Shipping.exe"),
            vec![0u8; 4096],
        )
        .unwrap();
        fs::write(
            ue.join(r"Pal\Content\Paks\Pal-Windows.pak"),
            vec![1u8; 2 << 20],
        )
        .unwrap();
        let c_ue = classify_folder(&ue, false);
        assert_eq!(c_ue.verdict, Verdict::Game, "{c_ue:?}");
        assert_eq!(c_ue.engine, "Unreal Engine");

        // Unity + GOG game
        let hk = tmp.path().join("HollowKnightGOG");
        fs::create_dir_all(hk.join("hollow_knight_Data")).unwrap();
        fs::write(hk.join("hollow_knight.exe"), vec![0u8; 4096]).unwrap();
        fs::write(hk.join("UnityPlayer.dll"), vec![0u8; 4096]).unwrap();
        fs::write(hk.join("goggame-1308320804.info"), b"{}").unwrap();
        let c_hk = classify_folder(&hk, false);
        assert_eq!(c_hk.verdict, Verdict::Game, "{c_hk:?}");
        assert_eq!(c_hk.platform, "GOG");
        assert_eq!(c_hk.engine, "Unity");

        // Epic Games folder with .egstore marker (even outside ProgramData manifests)
        let ep = tmp.path().join("AlanWake2Epic");
        fs::create_dir_all(ep.join(".egstore")).unwrap();
        fs::write(ep.join("AlanWake2.exe"), vec![0u8; 4096]).unwrap();
        let c_ep = classify_folder(&ep, false);
        assert_eq!(c_ep.verdict, Verdict::Game, "{c_ep:?}");
        assert_eq!(c_ep.platform, "Epic");
        assert_eq!(c_ue.platform, "Non-Launcher");
    }

    #[test]
    fn reject_apps_electron_media_and_installers() {
        let tmp = tempfile::tempdir().unwrap();

        // OBS app
        let obs = tmp.path().join("OBS Studio");
        fs::create_dir_all(&obs).unwrap();
        fs::write(obs.join("obs64.exe"), vec![0u8; 4096]).unwrap();
        assert_eq!(classify_folder(&obs, false).verdict, Verdict::NotGame);

        // VS Code Electron
        let vsc = tmp.path().join("VSCode");
        fs::create_dir_all(vsc.join("resources")).unwrap();
        fs::write(vsc.join("Code.exe"), vec![0u8; 4096]).unwrap();
        fs::write(vsc.join("resources").join("app.asar"), vec![0u8; 4096]).unwrap();
        assert_eq!(classify_folder(&vsc, false).verdict, Verdict::NotGame);

        // Media folder (movies only)
        let mov = tmp.path().join("Film 4K");
        fs::create_dir_all(&mov).unwrap();
        fs::write(mov.join("Movie.mkv"), vec![0u8; 1 << 20]).unwrap();
        assert_eq!(classify_folder(&mov, false).verdict, Verdict::NotGame);

        // Raw Repack installer
        let inst = tmp.path().join("Setup Repack");
        fs::create_dir_all(&inst).unwrap();
        fs::write(inst.join("setup.exe"), vec![0u8; 4096]).unwrap();
        fs::write(inst.join("fg-01.bin"), vec![0u8; 1 << 20]).unwrap();
        assert_eq!(classify_folder(&inst, false).verdict, Verdict::NotGame);
    }

    #[test]
    fn scan_custom_root_separates_games_from_junk_and_overrides() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Koleksi");
        fs::create_dir_all(&root).unwrap();

        // 1 real game (Oodle + Steam SDK + exe)
        let er = root.join("EldenRingPortable");
        fs::create_dir_all(&er).unwrap();
        fs::write(er.join("eldenring.exe"), vec![0u8; 4096]).unwrap();
        fs::write(er.join("oo2core_6_win64.dll"), vec![0u8; 4096]).unwrap();
        fs::write(er.join("steam_api64.dll"), vec![0u8; 4096]).unwrap();

        // 1 non-game app
        let vlc = root.join("VLC");
        fs::create_dir_all(&vlc).unwrap();
        fs::write(vlc.join("vlc.exe"), vec![0u8; 4096]).unwrap();

        // 1 custom tiny app forced manually
        let custom = root.join("RetroCustom");
        fs::create_dir_all(&custom).unwrap();
        fs::write(custom.join("retro.exe"), vec![0u8; 4096]).unwrap();

        let rep = scan_custom_root(&root, false, &HashSet::new(), &HashSet::new());
        assert_eq!(rep.games.len(), 1);
        assert_eq!(rep.games[0].name, "EldenRingPortable");
        assert_eq!(rep.skipped.len(), 2);

        let mut forced = HashSet::new();
        forced.insert(
            custom
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .to_ascii_lowercase(),
        );
        let rep2 = scan_custom_root(&root, false, &forced, &HashSet::new());
        assert_eq!(rep2.games.len(), 2);
        assert_eq!(rep2.skipped.len(), 1);
    }

    #[test]
    fn collection_root_lists_individual_games() {
        // Regression test: previously `classify_folder(root)` ran first and labeled `Games` itself
        // as 1 game, never listing individual games inside!
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Games");
        fs::create_dir_all(&root).unwrap();

        let g1 = root.join("Hollow Knight");
        fs::create_dir_all(&g1).unwrap();
        fs::write(g1.join("hollow_knight.exe"), vec![0u8; 4096]).unwrap();
        fs::write(g1.join("UnityPlayer.dll"), vec![0u8; 4096]).unwrap();

        let g2 = root.join("Cyberpunk 2077");
        fs::create_dir_all(g2.join(r"bin\x64")).unwrap();
        fs::create_dir_all(g2.join(r"archive\pc\content")).unwrap();
        fs::write(g2.join(r"bin\x64\Cyberpunk2077.exe"), vec![0u8; 4096]).unwrap();
        fs::write(g2.join(r"bin\x64\oo2core_7_win64.dll"), vec![0u8; 4096]).unwrap();
        fs::write(g2.join(r"bin\x64\d3dcompiler_47.dll"), vec![0u8; 4096]).unwrap();

        let rep = scan_custom_root(&root, false, &HashSet::new(), &HashSet::new());
        let mut names: Vec<&str> = rep.games.iter().map(|g| g.name.as_str()).collect();
        names.sort();
        assert_eq!(names, vec!["Cyberpunk 2077", "Hollow Knight"]);

        // Single nested-exe game added directly still detects as that single game (not "bin")
        let rep_single = scan_custom_root(&g2, false, &HashSet::new(), &HashSet::new());
        assert_eq!(rep_single.games.len(), 1);
        assert_eq!(rep_single.games[0].name, "Cyberpunk 2077");
    }

    #[test]
    fn bfs_does_not_starve_on_large_asset_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("ModHeavyGame");
        // Folder 'aaa_mods' sorts before 'bin' and has 600 files
        let mods = game.join("aaa_mods");
        fs::create_dir_all(&mods).unwrap();
        for i in 0..600 {
            fs::write(mods.join(format!("mod_{i:04}.txt")), b"x").unwrap();
        }
        fs::create_dir_all(game.join(r"bin\x64")).unwrap();
        fs::write(game.join(r"bin\x64\MyGame.exe"), vec![0u8; 4096]).unwrap();
        fs::write(game.join(r"bin\x64\UnityPlayer.dll"), vec![0u8; 4096]).unwrap();

        let cls = classify_folder(&game, false);
        assert_eq!(cls.verdict, Verdict::Game, "{cls:?}");
        assert!(cls.main_exe.is_some());
    }

    #[test]
    fn detects_rpgmaker_mz_and_monogame() {
        let tmp = tempfile::tempdir().unwrap();

        // RPG Maker MZ uses NW.js (has chrome_elf.dll) — must NOT be killed by Electron penalty!
        let rm = tmp.path().join("OmoriLike");
        fs::create_dir_all(rm.join("data")).unwrap();
        fs::create_dir_all(rm.join("js")).unwrap();
        fs::write(rm.join("Game.exe"), vec![0u8; 4096]).unwrap();
        fs::write(rm.join("chrome_elf.dll"), vec![0u8; 4096]).unwrap();
        fs::write(rm.join("data").join("System.json"), b"{}").unwrap();
        fs::write(rm.join("js").join("rmmz_core.js"), b"//").unwrap();
        let c_rm = classify_folder(&rm, false);
        assert_eq!(c_rm.verdict, Verdict::Game, "{c_rm:?}");
        assert_eq!(c_rm.engine, "RPG Maker");

        // MonoGame / XNA game (Stardew Valley style)
        let mg = tmp.path().join("StardewPortable");
        fs::create_dir_all(mg.join("Content")).unwrap();
        fs::write(mg.join("Stardew Valley.exe"), vec![0u8; 4096]).unwrap();
        fs::write(mg.join("MonoGame.Framework.dll"), vec![0u8; 4096]).unwrap();
        let c_mg = classify_folder(&mg, false);
        assert_eq!(c_mg.verdict, Verdict::Game, "{c_mg:?}");
        assert_eq!(c_mg.engine, "MonoGame / XNA");
    }

    #[test]
    fn nested_category_wrapper_depth_2() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Games");
        let rpg = root.join("RPG");
        let w3 = rpg.join("Witcher 3");
        fs::create_dir_all(w3.join(r"bin\x64")).unwrap();
        fs::write(w3.join(r"bin\x64\witcher3.exe"), vec![0u8; 4096]).unwrap();
        fs::write(w3.join(r"bin\x64\steam_api64.dll"), vec![0u8; 4096]).unwrap();
        fs::write(w3.join(r"bin\x64\oo2core_8_win64.dll"), vec![0u8; 4096]).unwrap();

        let rep = scan_custom_root(&root, false, &HashSet::new(), &HashSet::new());
        assert_eq!(rep.games.len(), 1, "{rep:?}");
        assert_eq!(rep.games[0].name, "Witcher 3");
    }

    #[test]
    fn rejects_antigravity_and_unpacked_electron_chromium_ide() {
        let tmp = tempfile::tempdir().unwrap();

        // 1. Exact Antigravity / VS Code unpacked Electron layout (NO app.asar, NO chrome_elf.dll!)
        let ag = tmp.path().join("Antigravity");
        fs::create_dir_all(ag.join(r"resources\app\out\vs")).unwrap();
        fs::create_dir_all(ag.join("locales")).unwrap();
        fs::create_dir_all(ag.join("bin")).unwrap();
        fs::write(ag.join("Antigravity.exe"), vec![0u8; 4096]).unwrap();
        fs::write(ag.join("d3dcompiler_47.dll"), vec![0u8; 4096]).unwrap();
        fs::write(ag.join("libEGL.dll"), vec![0u8; 4096]).unwrap();
        fs::write(ag.join("libGLESv2.dll"), vec![0u8; 4096]).unwrap();
        fs::write(ag.join("vk_swiftshader.dll"), vec![0u8; 4096]).unwrap();
        fs::write(ag.join("icudtl.dat"), vec![0u8; 4096]).unwrap();
        fs::write(ag.join("resources.pak"), vec![1u8; 2 << 20]).unwrap();
        fs::write(ag.join("chrome_100_percent.pak"), vec![1u8; 2 << 20]).unwrap();
        fs::write(ag.join(r"locales\en-US.pak"), vec![1u8; 1 << 20]).unwrap();
        fs::write(ag.join(r"resources\app\product.json"), b"{}").unwrap();
        let c_ag = classify_folder(&ag, false);
        assert_eq!(
            c_ag.verdict,
            Verdict::NotGame,
            "Antigravity must be rejected: {c_ag:?}"
        );

        // 2. Unknown future Electron/Chromium IDE fork (custom exe name, NO app.asar, NO chrome_elf.dll)
        let fork = tmp.path().join("FutureCodeStudio");
        fs::create_dir_all(fork.join(r"resources\app")).unwrap();
        fs::create_dir_all(fork.join("locales")).unwrap();
        fs::write(fork.join("FutureCode.exe"), vec![0u8; 4096]).unwrap();
        fs::write(fork.join("d3dcompiler_47.dll"), vec![0u8; 4096]).unwrap();
        fs::write(fork.join("libEGL.dll"), vec![0u8; 4096]).unwrap();
        fs::write(fork.join("libGLESv2.dll"), vec![0u8; 4096]).unwrap();
        fs::write(fork.join("resources.pak"), vec![1u8; 16 << 20]).unwrap();
        fs::write(fork.join(r"locales\id.pak"), vec![1u8; 1 << 20]).unwrap();
        fs::write(fork.join(r"resources\app\product.json"), b"{}").unwrap();
        let c_fork = classify_folder(&fork, false);
        assert_eq!(
            c_fork.verdict,
            Verdict::NotGame,
            "Unpacked Electron/Chromium app must be rejected: {c_fork:?}"
        );
    }

    #[test]
    fn identifies_background_utilities_vs_real_games() {
        assert!(is_background_utility_root(Path::new(
            r"D:\SteamLibrary\steamapps\common\wallpaper_engine"
        )));
        assert!(is_background_utility_root(Path::new(
            r"F:\SteamLibrary\steamapps\common\DSX"
        )));
        assert!(is_background_utility_root(Path::new(
            r"D:\SteamLibrary\steamapps\common\Lossless Scaling"
        )));
        assert!(is_background_utility_root(Path::new(
            r"D:\SteamLibrary\steamapps\common\Steamworks Shared"
        )));
        assert!(!is_background_utility_root(Path::new(
            r"D:\SteamLibrary\steamapps\common\Moonlighter"
        )));
        assert!(!is_background_utility_root(Path::new(
            r"D:\SteamLibrary\steamapps\common\Cyberpunk 2077"
        )));

        assert!(is_non_game_exe(Path::new(
            r"D:\SteamLibrary\steamapps\common\wallpaper_engine\wallpaper64.exe"
        )));
        assert!(is_non_game_exe(Path::new(
            r"F:\SteamLibrary\steamapps\common\DSX\Main_v3_Beta\DSX.exe"
        )));
        assert!(!is_non_game_exe(Path::new(
            r"D:\SteamLibrary\steamapps\common\Moonlighter\Moonlighter.exe"
        )));

        let tmp = tempfile::tempdir().unwrap();
        let sw = tmp.path().join("CustomSoftware");
        fs::create_dir_all(&sw).unwrap();
        fs::write(sw.join("blender.exe"), b"MZ").unwrap();
        assert!(has_only_non_game_root_exes(&sw));

        let game = tmp.path().join("Moonlighter");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("Moonlighter.exe"), b"MZ").unwrap();
        assert!(!has_only_non_game_root_exes(&game));

        // Common binary subdir (Binaries/) and >64 root files must not trigger false positive
        let big = tmp.path().join("LargeRootGame");
        fs::create_dir_all(big.join("Binaries")).unwrap();
        for i in 0..80 {
            fs::write(big.join(format!("aaa_{i:03}.txt")), b"x").unwrap();
        }
        fs::write(big.join("ffmpeg.exe"), b"MZ").unwrap();
        fs::write(big.join("Binaries").join("RealGame.exe"), b"MZ").unwrap();
        assert!(!has_only_non_game_root_exes(&big));
    }

    fn build_minimal_pe64(
        imports: &[&str],
        bss_only_section: bool,
        num_rva_and_sizes: u32,
        extra_dummy_sections: usize,
    ) -> Vec<u8> {
        let pe_off = 0x80usize;
        let opt_size = 240usize; // standard PE32+ optional header with 16 data directories
        let num_sections = 1 + extra_dummy_sections;
        let sec_start = pe_off + 24 + opt_size;
        let headers_end = sec_start + num_sections * 40;
        let raw_ptr = headers_end.div_ceil(0x200) * 0x200;

        let mut idata = Vec::new();
        let desc_table_size = (imports.len() + 1) * 20;
        let mut name_offsets = Vec::new();
        let mut cursor = desc_table_size;
        for dll in imports {
            name_offsets.push(cursor as u32);
            cursor += dll.len() + 1;
        }
        let sec_va: u32 = 0x2000;
        for &noff in &name_offsets {
            let mut desc = [0u8; 20];
            desc[12..16].copy_from_slice(&(sec_va + noff).to_le_bytes());
            desc[16..20].copy_from_slice(&(sec_va + 4).to_le_bytes());
            idata.extend_from_slice(&desc);
        }
        idata.extend_from_slice(&[0u8; 20]); // null terminator descriptor
        for dll in imports {
            idata.extend_from_slice(dll.as_bytes());
            idata.push(0);
        }
        if idata.len() < 0x200 {
            idata.resize(0x200, 0);
        }

        let mut buf = vec![0u8; raw_ptr + idata.len()];
        buf[0..2].copy_from_slice(b"MZ");
        buf[60..64].copy_from_slice(&(pe_off as u32).to_le_bytes());
        buf[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
        buf[pe_off + 6..pe_off + 8].copy_from_slice(&(num_sections as u16).to_le_bytes());
        buf[pe_off + 20..pe_off + 22].copy_from_slice(&(opt_size as u16).to_le_bytes());

        let opt_off = pe_off + 24;
        buf[opt_off..opt_off + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
        buf[opt_off + 60..opt_off + 64].copy_from_slice(&(raw_ptr as u32).to_le_bytes());
        buf[opt_off + 108..opt_off + 112].copy_from_slice(&num_rva_and_sizes.to_le_bytes());
        // DataDirectory[1] = Import Table at opt_off + 112 + 8
        buf[opt_off + 120..opt_off + 124].copy_from_slice(&sec_va.to_le_bytes());
        buf[opt_off + 124..opt_off + 128].copy_from_slice(&(desc_table_size as u32).to_le_bytes());

        // Dummy sections before the real import section (tests >4 KiB section table)
        for i in 0..extra_dummy_sections {
            let s = sec_start + i * 40;
            buf[s..s + 5].copy_from_slice(b".dum\0");
            let dummy_va = 0x10_0000u32 + (i as u32) * 0x1000;
            buf[s + 8..s + 12].copy_from_slice(&0x1000u32.to_le_bytes());
            buf[s + 12..s + 16].copy_from_slice(&dummy_va.to_le_bytes());
        }

        // Import section header
        let s = sec_start + extra_dummy_sections * 40;
        buf[s..s + 6].copy_from_slice(b".idata");
        buf[s + 8..s + 12].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualSize
        buf[s + 12..s + 16].copy_from_slice(&sec_va.to_le_bytes()); // VirtualAddress
        if bss_only_section {
            // BSS section: RawSize = 0, PointerToRawData = 0
            buf[s + 16..s + 20].copy_from_slice(&0u32.to_le_bytes());
            buf[s + 20..s + 24].copy_from_slice(&0u32.to_le_bytes());
        } else {
            buf[s + 16..s + 20].copy_from_slice(&(idata.len() as u32).to_le_bytes());
            buf[s + 20..s + 24].copy_from_slice(&(raw_ptr as u32).to_le_bytes());
        }
        buf[raw_ptr..raw_ptr + idata.len()].copy_from_slice(&idata);
        buf
    }

    #[test]
    fn game_with_bundled_ffmpeg_and_cef_not_false_rejected() {
        let tmp = tempfile::tempdir().unwrap();

        // Game with steam_api64.dll + DX12 PE Game.exe + tools/ffmpeg.exe (even larger than Game.exe)
        let g1 = tmp.path().join("ActionRPG");
        fs::create_dir_all(g1.join("tools")).unwrap();
        let pe = build_minimal_pe64(&["d3d12.dll", "xinput1_4.dll"], false, 16, 0);
        fs::write(g1.join("Game.exe"), &pe).unwrap();
        fs::write(g1.join("steam_api64.dll"), vec![0u8; 4096]).unwrap();
        fs::write(g1.join("tools").join("ffmpeg.exe"), vec![0u8; 512 * 1024]).unwrap();
        let c1 = classify_folder(&g1, false);
        assert_eq!(
            c1.verdict,
            Verdict::Game,
            "bundled ffmpeg must not kill game: {c1:?}"
        );
        assert_eq!(
            c1.main_exe.as_deref().and_then(|p| p.file_name()),
            Some(std::ffi::OsStr::new("Game.exe"))
        );

        // Modern game with in-game CEF browser + steam_api64.dll + DX11 PE
        let g2 = tmp.path().join("OnlineTitle");
        fs::create_dir_all(&g2).unwrap();
        let pe_dx11 = build_minimal_pe64(&["d3d11.dll", "xinput1_4.dll"], false, 16, 0);
        fs::write(g2.join("Game.exe"), &pe_dx11).unwrap();
        fs::write(g2.join("steam_api64.dll"), vec![0u8; 4096]).unwrap();
        fs::write(g2.join("libcef.dll"), vec![0u8; 4096]).unwrap();
        fs::write(g2.join("icudtl.dat"), vec![0u8; 4096]).unwrap();
        let c2 = classify_folder(&g2, false);
        assert_eq!(
            c2.verdict,
            Verdict::Game,
            "CEF in-game browser must not kill game: {c2:?}"
        );

        // Non-standard collection root with stray .exe + 2 game subfolders must not short-circuit
        let vault = tmp.path().join("MyVault");
        let sub1 = vault.join("GameOne");
        let sub2 = vault.join("GameTwo");
        fs::create_dir_all(&sub1).unwrap();
        fs::create_dir_all(&sub2).unwrap();
        fs::write(vault.join("BackupTool.exe"), vec![0u8; 4096]).unwrap();
        fs::write(sub1.join("GameOne.exe"), vec![0u8; 4096]).unwrap();
        fs::write(sub1.join("UnityPlayer.dll"), vec![0u8; 4096]).unwrap();
        fs::write(sub2.join("GameTwo.exe"), vec![0u8; 4096]).unwrap();
        fs::write(sub2.join("UnityPlayer.dll"), vec![0u8; 4096]).unwrap();
        let rep = scan_custom_root(&vault, false, &HashSet::new(), &HashSet::new());
        assert_eq!(
            rep.games.len(),
            2,
            "must list both games separately: {rep:?}"
        );
    }

    #[test]
    fn pe_import_scanner_handles_truncated_bss_and_large_headers() {
        let tmp = tempfile::tempdir().unwrap();

        // 1. Valid PE with >4 KiB section table (110 dummy sections -> 4832 B headers > 4 KiB)
        let big_hdr = tmp.path().join("many_sections.exe");
        let pe_big = build_minimal_pe64(&["vulkan-1.dll", "steam_api64.dll"], false, 16, 110);
        fs::write(&big_hdr, &pe_big).unwrap();
        let imports = scan_pe_game_imports(&big_hdr);
        assert!(imports.contains(&"vulkan-1.dll".to_string()), "{imports:?}");
        assert!(
            imports.contains(&"steam_api64.dll".to_string()),
            "{imports:?}"
        );

        // 2. BSS-only section (rsize == 0, rptr == 0) must not map RVAs to file offset 0
        let bss_pe = tmp.path().join("bss.exe");
        fs::write(&bss_pe, build_minimal_pe64(&["d3d12.dll"], true, 16, 0)).unwrap();
        assert!(scan_pe_game_imports(&bss_pe).is_empty());

        // 3. NumberOfRvaAndSizes < 2 must be rejected cleanly
        let few_dd = tmp.path().join("few_dd.exe");
        fs::write(&few_dd, build_minimal_pe64(&["d3d12.dll"], false, 1, 0)).unwrap();
        assert!(scan_pe_game_imports(&few_dd).is_empty());

        // 4. Truncated header must return empty without panic
        let trunc = tmp.path().join("trunc.exe");
        fs::write(&trunc, &pe_big[..300]).unwrap();
        assert!(scan_pe_game_imports(&trunc).is_empty());
    }
}
