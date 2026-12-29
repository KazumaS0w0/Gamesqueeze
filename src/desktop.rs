use std::{io, path::Path};
use winreg::{RegKey, enums::*};
const NAME: &str = "GameSqueeze";
#[test]
fn launch_rules() {
    assert!(hidden(true, true));
    assert!(!hidden(true, false));
    assert!(!hidden(false, true));
}
#[test]
fn quoted_path() {
    assert_eq!(
        command(Path::new(r"C:\A B\遊戲.exe")).unwrap(),
        r#""C:\A B\遊戲.exe" --tray"#
    );
}
#[test]
#[ignore = "temporary HKCU test key only"]
fn os_runkey() {
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let name = format!(r"Software\GameSqueeze-test-{}", std::process::id());
    let (k, disp) = root.create_subkey(&name).unwrap();
    assert_eq!(disp, REG_CREATED_NEW_KEY);
    let result = (|| -> io::Result<bool> {
        set(&k, "test", true)?;
        let on = state(&k, "test")?;
        set(&k, "test", false)?;
        let off = !state(&k, "test")?;
        k.set_value(NAME, &"other")?;
        Ok(on
            && off
            && set(&k, "test", false).is_err()
            && k.get_value::<String, _>(NAME)? == "other")
    })();
    drop(k);
    root.delete_subkey(&name).unwrap();
    assert!(result.unwrap());
}

fn hidden(request: bool, available: bool) -> bool {
    request && available
}
fn command(path: &Path) -> io::Result<String> {
    let exe = path.to_str().ok_or(io::Error::other("Path tidak valid"))?;
    let value = format!(r#""{exe}" --tray"#);
    if !path.is_absolute() || value.encode_utf16().count() >= 260 {
        return Err(io::Error::other("Path startup tidak didukung"));
    }
    Ok(value)
}
fn state(k: &RegKey, expected: &str) -> io::Result<bool> {
    match k.get_value::<String, _>(NAME) {
        Ok(s) if s.eq_ignore_ascii_case(expected) => Ok(true),
        Ok(_) => Err(io::Error::other(
            "Entri GameSqueeze menunjuk ke instalasi lain",
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
fn set(k: &RegKey, expected: &str, on: bool) -> io::Result<()> {
    if state(k, expected)? != on {
        if on {
            k.set_value(NAME, &expected)?
        } else {
            k.delete_value(NAME)?
        }
    }
    if state(k, expected)? != on {
        return Err(io::Error::other("Startup tidak tersimpan"));
    }
    Ok(())
}
fn startup(update: Option<bool>) -> io::Result<bool> {
    if store::is_portable() {
        if update == Some(true) {
            return Err(io::Error::other(
                "Mode portable tidak mendukung mulai otomatis",
            ));
        }
        return Ok(false);
    }
    let hive = RegKey::predef(HKEY_CURRENT_USER);
    let key = r"Software\Microsoft\Windows\CurrentVersion\Run";
    let expected = command(&std::env::current_exe()?)?;
    if let Some(on) = update {
        let (k, _) = hive.create_subkey(key)?;
        set(&k, &expected, on)?;
        return Ok(on);
    }
    match hive.open_subkey(key) {
        Ok(k) => state(&k, &expected),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[test]
fn instance_signal() {
    let name = format!(r"Local\GameSqueeze-test-{}", std::process::id());
    let first = claim(&name, false).unwrap().unwrap();
    assert!(claim(&name, true).unwrap().is_none());
    assert_eq!(
        unsafe { WaitForSingleObject(first.as_raw_handle(), 0) },
        258
    );
    assert!(claim(&name, false).unwrap().is_none());
    assert_eq!(
        unsafe { WaitForSingleObject(first.as_raw_handle(), 500) },
        0
    );
}
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::*,
};
#[test]
fn persist() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    assert!(pref(&db, "tray", true, None).unwrap());
    pref(&db, "tray", true, Some(false)).unwrap();
    assert!(!pref(&db, "tray", true, None).unwrap());
}

fn pref(
    db: &rusqlite::Connection,
    k: &str,
    default: bool,
    change: Option<bool>,
) -> rusqlite::Result<bool> {
    use rusqlite::OptionalExtension;
    if let Some(v) = change {
        db.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES(?,?)",
            (k, v),
        )?;
    }
    Ok(db
        .query_row("SELECT value='1' FROM settings WHERE key=?", [k], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or(default))
}
// The named auto-reset event is both a session-local guard and the restore signal.
fn claim(name: &str, silent: bool) -> io::Result<Option<OwnedHandle>> {
    let key = name.encode_utf16().chain([0]).collect::<Vec<_>>();
    unsafe {
        let event = CreateEventW(std::ptr::null(), 0, 0, key.as_ptr());
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let owned = OwnedHandle::from_raw_handle(event);
        if exists {
            if !silent && SetEvent(event) == 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(None);
        }
        Ok(Some(owned))
    }
}

pub struct InstanceGuard {
    event: OwnedHandle,
    _mutex: Option<OwnedHandle>,
}

fn create_app_mutex(name: &str) -> Option<OwnedHandle> {
    let key = name.encode_utf16().chain([0]).collect::<Vec<_>>();
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, key.as_ptr());
        if h.is_null() {
            None
        } else {
            Some(OwnedHandle::from_raw_handle(h))
        }
    }
}

use crate::{AppWindow, DesktopTray, store};
use slint::{CloseRequestResponse, ComponentHandle, PlatformError};
pub fn instance_with_retry(silent: bool, after_update: bool) -> io::Result<Option<InstanceGuard>> {
    let attempts = if after_update { 50 } else { 1 };
    for i in 0..attempts {
        match claim(r"Local\GameSqueeze.Show.v1", silent || after_update)? {
            Some(event) => {
                let mutex = create_app_mutex(r"Local\GameSqueeze.Mutex.v1");
                return Ok(Some(InstanceGuard {
                    event,
                    _mutex: mutex,
                }));
            }
            None if i + 1 < attempts => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            None => return Ok(None),
        }
    }
    Ok(None)
}
#[test]
fn saved_theme() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    assert_eq!(theme(&db, None).unwrap(), 0);
    for mode in 0..=4 {
        theme(&db, Some(mode)).unwrap();
        assert_eq!(theme(&db, None).unwrap(), mode);
    }
    assert_eq!(theme(&db, Some(5)).unwrap(), 4);
}
fn theme(db: &rusqlite::Connection, update: Option<i32>) -> rusqlite::Result<i32> {
    const THEMES: [&str; 5] = ["midnight", "graphite", "oled", "light", "system"];
    if let Some(name) = update.and_then(|id| THEMES.get(id as usize)) {
        db.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES('theme',?)",
            [name],
        )?;
    }
    db.query_row(
        "SELECT coalesce((SELECT value FROM settings WHERE key='theme'),'midnight')",
        [],
        |row| {
            let name: String = row.get(0)?;
            Ok(THEMES.iter().position(|v| *v == name).unwrap_or_default() as i32)
        },
    )
}
fn system_reduce() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut enabled = 0i32;
    // SPI_GETCLIENTAREAANIMATION writes one Windows BOOL, not a Rust bool.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0)
    };
    ok != 0 && enabled == 0
}
#[test]
fn e03_settings() {
    let mut db = rusqlite::Connection::open_in_memory().unwrap();
    crate::store::migrate(&mut db).unwrap();
    assert_eq!(default_method(&db, None).unwrap(), 1);
    default_method(&db, Some(2)).unwrap();
    assert_eq!(default_method(&db, None).unwrap(), 2);
    default_method(&db, Some(4)).unwrap();
    assert_eq!(default_method(&db, None).unwrap(), 4);
    assert!(pref(&db, "scan_on_open", true, None).unwrap());
    pref(&db, "scan_on_open", true, Some(false)).unwrap();
    assert!(!pref(&db, "scan_on_open", true, None).unwrap());
}

fn url_matches_allowed(url: &str, prefix: &str) -> bool {
    url.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

pub fn open_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://")
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let allowed = url_matches_allowed(trimmed, crate::self_update::REPO_URL)
        || url_matches_allowed(trimmed, "https://github.com/microsoft/DirectStorage")
        || url_matches_allowed(trimmed, "https://slint.dev");
    if !allowed {
        return false;
    }
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let op: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = trimmed.encode_utf16().chain([0]).collect();
    let res = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    (res as isize) > 32
}

pub fn should_notify(enabled: bool, worker_mode: i32) -> bool {
    enabled && worker_mode != 3
}

#[test]
fn j14_notify() {
    assert!(!should_notify(false, 1));
    assert!(should_notify(true, 1));
    assert!(!should_notify(true, 3));
}

#[test]
fn s2_balloon_nul_and_url_allowlist() {
    let mut buf = [0xFFFFu16; 8];
    copy_utf16_nul(&mut buf, "1234567890");
    assert_eq!(buf[7], 0);
    // Surrogate pair (😀 = 2 UTF-16 units) must never be split at limit boundary
    let mut sbuf = [0xFFFFu16; 4];
    copy_utf16_nul(&mut sbuf, "ab😀");
    assert_eq!(&sbuf[..3], &[b'a' as u16, b'b' as u16, 0]);

    assert!(url_matches_allowed(
        crate::self_update::REPO_URL,
        crate::self_update::REPO_URL
    ));
    assert!(url_matches_allowed(
        "https://github.com/KazumaS0w0/Gamesqueeze/releases",
        crate::self_update::REPO_URL
    ));
    assert!(!url_matches_allowed(
        "https://github.com/KazumaS0w0/Gamesqueeze-evil",
        crate::self_update::REPO_URL
    ));
    assert!(url_matches_allowed(
        "https://slint.dev",
        "https://slint.dev"
    ));
    assert!(!url_matches_allowed(
        "https://slint.dev.evil.com",
        "https://slint.dev"
    ));
}

pub const ICON_ICO: &[u8] = include_bytes!("../assets/gamesqueeze.ico");

/// Select the best-matching PNG/DIB frame from a multi-size Windows .ico buffer.
pub fn select_ico_frame(ico: &[u8], target_px: u8) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    if count == 0 || ico.len() < 6 + count * 16 {
        return None;
    }
    let mut best: Option<(u16, usize, usize)> = None;
    for i in 0..count {
        let base = 6 + i * 16;
        let w = match ico[base] {
            0 => 256u16,
            v => u16::from(v),
        };
        let size =
            u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                as usize;
        let offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;
        if size == 0 || offset.checked_add(size).is_none_or(|end| end > ico.len()) {
            continue;
        }
        let target = u16::from(target_px);
        let better = match best {
            None => true,
            Some((bw, _, _)) => {
                let cur_ge = w >= target;
                let best_ge = bw >= target;
                match (cur_ge, best_ge) {
                    (true, false) => true,
                    (true, true) => w < bw,
                    (false, false) => w > bw,
                    (false, true) => false,
                }
            }
        };
        if better {
            best = Some((w, offset, size));
        }
    }
    best.map(|(_, off, sz)| &ico[off..off + sz])
}

fn create_hicon(px: i32) -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, LR_DEFAULTCOLOR};
    let Some(frame) = select_ico_frame(ICON_ICO, px.clamp(16, 255) as u8) else {
        return std::ptr::null_mut();
    };
    unsafe {
        CreateIconFromResourceEx(
            frame.as_ptr(),
            frame.len() as u32,
            1,
            0x0003_0000,
            px,
            px,
            LR_DEFAULTCOLOR,
        )
    }
}

#[test]
fn f05_icon_ico() {
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon;
    for px in [16u8, 20, 24, 32] {
        let frame = select_ico_frame(ICON_ICO, px).expect("missing ico frame");
        assert!(frame.starts_with(&[0x89, b'P', b'N', b'G']));
        let hicon = create_hicon(i32::from(px));
        assert!(
            !hicon.is_null(),
            "CreateIconFromResourceEx failed for {px}px"
        );
        unsafe {
            DestroyIcon(hicon);
        }
    }
    assert_eq!(
        include_bytes!("../assets/tray-icon.png").as_slice(),
        select_ico_frame(ICON_ICO, 32).unwrap(),
        "tray-icon.png must stay byte-identical to 32px frame in gamesqueeze.ico"
    );
}

fn copy_utf16_nul(dst: &mut [u16], text: &str) {
    if dst.is_empty() {
        return;
    }
    let limit = dst.len() - 1;
    let mut i = 0usize;
    let mut buf = [0u16; 2];
    for ch in text.chars() {
        let encoded = ch.encode_utf16(&mut buf);
        if i + encoded.len() > limit {
            break;
        }
        for &unit in encoded.iter() {
            dst[i] = unit;
            i += 1;
        }
    }
    dst[i] = 0;
}

pub fn notify_balloon(title: &str, body: &str) {
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::{
            Shell::{
                NIF_ICON, NIF_INFO, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::{CreateWindowExW, DestroyIcon, DestroyWindow, HWND_MESSAGE},
        },
    };
    let title = title.to_owned();
    let body = body.to_owned();
    std::thread::spawn(move || {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let hwnd: HWND = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return;
        }
        let hicon = create_hicon(32);
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 0x4753;
        data.uFlags = NIF_INFO | NIF_TIP | if !hicon.is_null() { NIF_ICON } else { 0 };
        data.hIcon = hicon;
        data.dwInfoFlags = NIIF_INFO;
        copy_utf16_nul(&mut data.szTip, "GameSqueeze");
        copy_utf16_nul(&mut data.szInfoTitle, &title);
        copy_utf16_nul(&mut data.szInfo, &body);
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) } != 0;
        if added {
            std::thread::sleep(std::time::Duration::from_secs(4));
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data);
            }
        }
        if !hicon.is_null() {
            unsafe {
                DestroyIcon(hicon);
            }
        }
        unsafe {
            DestroyWindow(hwnd);
        }
    });
}

pub fn register_taskbar_restart_message() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;
    let msg: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
    unsafe { RegisterWindowMessageW(msg.as_ptr()) }
}

pub fn recreate_with_retries<T>(attempts: usize, mut make: impl FnMut() -> Option<T>) -> Option<T> {
    for _ in 0..attempts.max(1) {
        if let Some(v) = make() {
            return Some(v);
        }
    }
    None
}

#[test]
fn f09_restart_msg() {
    assert_ne!(register_taskbar_restart_message(), 0);
    let mut tries = 0usize;
    let recovered = recreate_with_retries(3, || {
        tries += 1;
        (tries == 2).then_some(42)
    });
    assert_eq!(recovered, Some(42));
    assert_eq!(tries, 2);
    assert_eq!(recreate_with_retries::<i32>(3, || None), None);
}

static TASKBAR_MSG_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static TASKBAR_CALLBACK: std::sync::Mutex<Option<Box<dyn Fn() + Send + 'static>>> =
    std::sync::Mutex::new(None);

unsafe extern "system" fn taskbar_wnd_proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, PostQuitMessage, WM_DESTROY,
    };
    let expected = TASKBAR_MSG_ID.load(std::sync::atomic::Ordering::Acquire);
    if expected != 0 && msg == expected {
        if let Ok(guard) = TASKBAR_CALLBACK.lock()
            && let Some(cb) = guard.as_ref()
        {
            cb();
        }
        return 0;
    }
    if msg == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

struct TaskbarWatcher {
    hwnd_raw: usize,
    thread_id: u32,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl TaskbarWatcher {
    fn spawn(on_restart: impl Fn() + Send + 'static) -> Option<Self> {
        use std::sync::mpsc;
        use windows_sys::Win32::{
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DispatchMessageW, GetMessageW, MSG, RegisterClassW,
                TranslateMessage, WNDCLASSW,
            },
        };
        let msg_id = register_taskbar_restart_message();
        if msg_id == 0 {
            return None;
        }
        TASKBAR_MSG_ID.store(msg_id, std::sync::atomic::Ordering::Release);
        if let Ok(mut guard) = TASKBAR_CALLBACK.lock() {
            *guard = Some(Box::new(on_restart));
        }
        let (tx, rx) = mpsc::channel::<(usize, u32)>();
        let handle = std::thread::spawn(move || {
            let class_name: Vec<u16> = "GameSqueezeTaskbarWatcher\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(taskbar_wnd_proc),
                lpszClassName: class_name.as_ptr(),
                ..unsafe { std::mem::zeroed() }
            };
            unsafe {
                RegisterClassW(&wc);
            }
            // Top-level hidden window (NULL parent, not HWND_MESSAGE) so Explorer's
            // TaskbarCreated broadcast is delivered here without creating a taskbar button.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    class_name.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            let tid = unsafe { GetCurrentThreadId() };
            let _ = tx.send((hwnd as usize, if hwnd.is_null() { 0 } else { tid }));
            if hwnd.is_null() {
                return;
            }
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
            }
        });
        let (hwnd_raw, tid) = rx.recv().ok()?;
        if tid == 0 || hwnd_raw == 0 {
            let _ = handle.join();
            return None;
        }
        Some(Self {
            hwnd_raw,
            thread_id: tid,
            handle: Some(handle),
        })
    }
}

impl Drop for TaskbarWatcher {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            PostMessageW, PostThreadMessageW, WM_CLOSE, WM_QUIT,
        };
        if let Ok(mut guard) = TASKBAR_CALLBACK.lock() {
            *guard = None;
        }
        if self.hwnd_raw != 0 {
            unsafe {
                if PostMessageW(self.hwnd_raw as _, WM_CLOSE, 0, 0) == 0 && self.thread_id != 0 {
                    PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
                }
            }
        } else if self.thread_id != 0 {
            unsafe {
                PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
            }
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn motion_mode(db: &rusqlite::Connection, update: Option<i32>) -> rusqlite::Result<i32> {
    if let Some(m @ 0..=2) = update {
        db.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES('motion_mode',?)",
            [m.to_string()],
        )?;
    }
    db.query_row(
        "SELECT coalesce((SELECT value FROM settings WHERE key='motion_mode'),'0')",
        [],
        |r| {
            Ok(r.get::<_, String>(0)?
                .parse::<i32>()
                .unwrap_or(0)
                .clamp(0, 2))
        },
    )
}

fn default_method(db: &rusqlite::Connection, update: Option<i32>) -> rusqlite::Result<i32> {
    if let Some(m @ 0..=4) = update {
        db.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES('default_method',?)",
            [m.to_string()],
        )?;
    }
    db.query_row(
        "SELECT coalesce((SELECT value FROM settings WHERE key='default_method'),'1')",
        [],
        |r| {
            Ok(r.get::<_, String>(0)?
                .parse::<i32>()
                .unwrap_or(1)
                .clamp(0, 4))
        },
    )
}

fn load_all_settings(db: &rusqlite::Connection) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    if let Ok(mut stmt) = db.prepare("SELECT key, value FROM settings")
        && let Ok(rows) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    {
        for (k, v) in rows.flatten() {
            map.insert(k, v);
        }
    }
    map
}

fn map_bool(map: &std::collections::HashMap<String, String>, key: &str, default: bool) -> bool {
    match map.get(key).map(String::as_str) {
        Some("1") | Some("true") => true,
        Some("0") | Some("false") => false,
        _ => default,
    }
}

fn map_i32(
    map: &std::collections::HashMap<String, String>,
    key: &str,
    default: i32,
    lo: i32,
    hi: i32,
) -> i32 {
    map.get(key)
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(default)
        .clamp(lo, hi)
}

fn settings(ui: &AppWindow, update: Option<i32>) -> Result<(), Box<dyn std::error::Error>> {
    if update.is_none() {
        store::load(None)?;
    }
    let db = store::connect()?;
    // Apply only the single requested mutation (if any), then hydrate all preferences in ONE SELECT.
    match update {
        Some(18) => store::reset_preferences(&db)?,
        Some(i @ 7..=11) => {
            let _ = theme(&db, Some(i - 7))?;
        }
        Some(i @ 3..=6) => {
            let _ = crate::performance::preference(&db, Some(i - 3))?;
        }
        Some(28) => {
            let _ = default_method(&db, Some(4))?;
        }
        Some(i @ 12..=15) => {
            let _ = default_method(&db, Some(i - 12))?;
        }
        Some(16) => {
            let _ = pref(&db, "scan_on_open", true, Some(!ui.get_scan_on_open()))?;
        }
        Some(17) => {
            let _ = pref(&db, "auto_estimate", true, Some(!ui.get_auto_estimate()))?;
        }
        Some(19) => {
            let _ = pref(&db, "notify_done", true, Some(!ui.get_notify_done()))?;
        }
        Some(29) => {
            let _ = pref(
                &db,
                "skip_precompressed_media",
                true,
                Some(!ui.get_skip_media()),
            )?;
        }
        Some(30) => {
            let _ = pref(&db, "detect_strict", false, Some(!ui.get_detect_strict()))?;
        }
        Some(31) => {
            let _ = pref(&db, "defer_busy_ssd", false, Some(!ui.get_defer_busy_ssd()))?;
        }
        Some(32) => {
            let _ = pref(&db, "verify_full", false, Some(!ui.get_verify_full()))?;
        }
        Some(33) => {
            let _ = pref(&db, "auto_update", true, Some(!ui.get_auto_update()))?;
        }
        Some(37) => {
            let _ = pref(
                &db,
                "auto_scan_non_launcher",
                true,
                Some(!ui.get_auto_scan_non_launcher()),
            )?;
        }
        Some(34) => {
            let _ = pref(&db, "tutorial_dismissed", false, Some(true))?;
        }
        Some(35) => {
            let _ = pref(&db, "tutorial_dismissed", false, Some(false))?;
        }
        Some(36) => {
            let en = ui.get_lang_code().eq_ignore_ascii_case("en");
            notify_balloon(
                if en {
                    "GameSqueeze · Notification Test"
                } else {
                    "GameSqueeze · Uji Notifikasi"
                },
                if en {
                    "Cyber Frontier 2099: saved 20.0 GiB (29%) · 68.0 → 48.0 GiB · LZX · Integrity verified ✓"
                } else {
                    "Cyber Frontier 2099: hemat 20,0 GiB (29%) · 68,0 → 48,0 GiB · LZX · Integritas terverifikasi ✓"
                },
            );
        }
        Some(20) => {
            let current_lang = store::get_setting(&db, "lang")
                .map(|s| crate::i18n::Lang::from_code(&s))
                .unwrap_or_default();
            let next = match current_lang {
                crate::i18n::Lang::Id => crate::i18n::Lang::En,
                crate::i18n::Lang::En => crate::i18n::Lang::Id,
            };
            db.execute(
                "INSERT OR REPLACE INTO settings(key,value) VALUES('lang',?)",
                [next.code()],
            )?;
        }
        Some(i @ 24..=27) => {
            let mut sched = crate::schedule::load_rule(&db);
            match i {
                24 => sched.enabled = !sched.enabled,
                25 => sched.hour = (sched.hour + 1) % 24,
                26 => sched.require_ac = !sched.require_ac,
                27 => sched.require_idle = !sched.require_idle,
                _ => (),
            }
            let _ = crate::schedule::save_rule(&db, &sched);
        }
        Some(1) => {
            let _ = pref(&db, "close_to_tray", true, Some(!ui.get_minimize()))?;
        }
        Some(i @ 21..=23) => {
            let _ = motion_mode(&db, Some(i - 21))?;
        }
        Some(2) => {
            let _ = pref(&db, "reduce_motion", false, Some(!ui.get_reduce()))?;
        }
        _ => (),
    }

    let all = load_all_settings(&db);
    ui.set_theme(map_i32(&all, "theme", 0, 0, 4));
    ui.set_worker_mode(map_i32(&all, "worker_mode", 1, 0, 3));
    ui.set_method(map_i32(&all, "default_method", 1, 0, 4));
    ui.set_scan_on_open(map_bool(&all, "scan_on_open", true));
    ui.set_auto_estimate(map_bool(&all, "auto_estimate", true));
    ui.set_notify_done(map_bool(&all, "notify_done", true));
    ui.set_skip_media(map_bool(&all, "skip_precompressed_media", true));
    ui.set_detect_strict(map_bool(&all, "detect_strict", false));
    ui.set_defer_busy_ssd(map_bool(&all, "defer_busy_ssd", false));
    ui.set_verify_full(map_bool(&all, "verify_full", false));
    ui.set_auto_update(map_bool(&all, "auto_update", true));
    ui.set_auto_scan_non_launcher(map_bool(&all, "auto_scan_non_launcher", true));

    let lang = all
        .get("lang")
        .map(|s| crate::i18n::Lang::from_code(s))
        .unwrap_or_default();
    ui.set_lang_code(lang.code().to_uppercase().into());
    let _ = slint::select_bundled_translation(lang.code());
    crate::metrics::set_english_locale(lang == crate::i18n::Lang::En);
    if update == Some(20) {
        ui.invoke_status();
        ui.invoke_refresh();
        ui.invoke_refresh_locale();
    }

    ui.set_schedule_enabled(map_bool(&all, "schedule_enabled", false));
    ui.set_schedule_hour(map_i32(&all, "schedule_hour", 23, 0, 23));
    ui.set_schedule_ac(map_bool(&all, "schedule_ac", true));
    ui.set_schedule_idle(map_bool(&all, "schedule_idle", true));
    let excluded = all
        .get("excluded_exts")
        .map(|s| crate::engine::parse_exclusions(s).join(","))
        .unwrap_or_default();
    ui.set_excluded_exts(excluded.into());
    ui.set_minimize(map_bool(&all, "close_to_tray", true) && ui.get_supported());
    ui.set_system_reduce(system_reduce());
    let mm = map_i32(&all, "motion_mode", 0, 0, 2);
    ui.set_motion_mode(mm);
    ui.set_reduce(if mm == 2 {
        true
    } else if mm == 1 {
        false
    } else {
        map_bool(&all, "reduce_motion", false)
    });
    ui.set_autostart(startup((update == Some(0)).then(|| !ui.get_autostart()))?);
    Ok(())
}
fn sync(ui: &AppWindow, update: Option<i32>) {
    match settings(ui, update) {
        Ok(()) => {
            ui.set_problem("".into());
            apply_window_chrome(ui);
        }
        Err(e) => {
            crate::applog::error(
                crate::applog::Category::App,
                Some("SETTINGS_ERR"),
                Some("Pengaturan"),
                format!("Gagal memuat atau menyimpan preferensi: {e}"),
                update.map(|id| format!("preference_id={id}")),
            );
            ui.set_problem(e.to_string().into());
        }
    }
}
#[test]
fn i09_resume() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    assert_eq!(window_bounds(&db, None).unwrap(), None);
    window_bounds(&db, Some((3000, 2000, 1240, 800))).unwrap();
    let (x, y, w, h) = window_bounds(&db, None).unwrap().unwrap();
    let clamped = clamp_bounds(x, y, w, h, (0, 0, 1920, 1040));
    assert!(clamped.0 >= 0 && clamped.0 + clamped.2 <= 1920);
    assert!(clamped.1 >= 0 && clamped.1 + clamped.3 <= 1040);
}

fn clamp_bounds(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    work: (i32, i32, i32, i32),
) -> (i32, i32, i32, i32) {
    let max_w = (work.2 - work.0).max(800);
    let max_h = (work.3 - work.1).max(540);
    let cw = w.clamp(800, max_w);
    let ch = h.clamp(540, max_h);
    let cx = x.clamp(work.0, (work.2 - cw).max(work.0));
    let cy = y.clamp(work.1, (work.3 - ch).max(work.1));
    (cx, cy, cw, ch)
}

fn monitor_work_area_at(x: i32, y: i32) -> (i32, i32, i32, i32) {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    };
    let hmon = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    if !hmon.is_null() {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { GetMonitorInfoW(hmon, &mut info) } != 0
            && info.rcWork.right > info.rcWork.left
            && info.rcWork.bottom > info.rcWork.top
        {
            return (
                info.rcWork.left,
                info.rcWork.top,
                info.rcWork.right,
                info.rcWork.bottom,
            );
        }
    }
    work_area()
}

fn work_area() -> (i32, i32, i32, i32) {
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW},
    };
    let mut r = RECT::default();
    if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut r).cast(), 0) } != 0
        && r.right > r.left
        && r.bottom > r.top
    {
        (r.left, r.top, r.right, r.bottom)
    } else {
        (0, 0, 1920, 1080)
    }
}

fn window_bounds(
    db: &rusqlite::Connection,
    update: Option<(i32, i32, i32, i32)>,
) -> rusqlite::Result<Option<(i32, i32, i32, i32)>> {
    use rusqlite::OptionalExtension;
    if let Some((x, y, w, h)) = update {
        db.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES('window_bounds',?)",
            [format!("{x},{y},{w},{h}")],
        )?;
    }
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key='window_bounds'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|s| {
        let p: Vec<i32> = s.split(',').filter_map(|v| v.parse().ok()).collect();
        (p.len() == 4).then(|| (p[0], p[1], p[2], p[3]))
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NormalBounds {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

fn system_prefers_light() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|v| v != 0)
        .unwrap_or(false)
}

fn dwm_border_colorref(theme_mode: i32) -> u32 {
    let is_light = theme_mode == 3 || (theme_mode == 4 && system_prefers_light());
    if is_light {
        0x00e2_d2c7 // #c7d2e2 (BGR)
    } else {
        match theme_mode {
            1 => 0x004f_3a2d, // Midnight #2d3a4f
            2 => 0x0038_2d26, // OLED #262d38
            _ => 0x003d_3128, // Obsidian #28313d
        }
    }
}

fn window_hwnd(ui: &AppWindow) -> Option<windows_sys::Win32::Foundation::HWND> {
    use slint::winit_030::{
        WinitWindowAccessor,
        winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
    };
    let mut out = None;
    let _ = ui.window().with_winit_window(|w| {
        if let Ok(handle) = w.window_handle()
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            out = Some(win32.hwnd.get() as windows_sys::Win32::Foundation::HWND);
        }
    });
    out
}

/// Apply Windows 11 rounded corners and theme-matched hairline border via DWM
/// (safely ignored on Windows 10 where these attributes are unavailable).
pub fn apply_window_chrome(ui: &AppWindow) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
        DwmSetWindowAttribute,
    };
    let Some(hwnd) = window_hwnd(ui) else {
        return;
    };
    let corner: u32 = if ui.get_window_maximized() {
        DWMWCP_DONOTROUND as u32
    } else {
        DWMWCP_ROUND as u32
    };
    let border: u32 = dwm_border_colorref(ui.get_theme());
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const corner).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            (&raw const border).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

fn monitor_work_area(hwnd: Option<windows_sys::Win32::Foundation::HWND>) -> (i32, i32, i32, i32) {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    if let Some(h) = hwnd {
        let hmon = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
        if !hmon.is_null() {
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..unsafe { std::mem::zeroed() }
            };
            if unsafe { GetMonitorInfoW(hmon, &mut info) } != 0
                && info.rcWork.right > info.rcWork.left
                && info.rcWork.bottom > info.rcWork.top
            {
                return (
                    info.rcWork.left,
                    info.rcWork.top,
                    info.rcWork.right,
                    info.rcWork.bottom,
                );
            }
        }
    }
    work_area()
}

fn restore_drag_origin(
    cursor: (i32, i32),
    ratio_x: f32,
    normal: NormalBounds,
    scale: f32,
    work: (i32, i32, i32, i32),
) -> (i32, i32) {
    let clamped_ratio = ratio_x.clamp(0.12, 0.88);
    let w = normal.width as i32;
    let h = normal.height as i32;
    let raw_x = cursor.0 - (w as f32 * clamped_ratio).round() as i32;
    let raw_y = cursor.1 - (26.0 * scale.max(0.5)).round() as i32;
    let max_x = (work.2 - w).max(work.0);
    let max_y = (work.3 - h).max(work.1);
    (raw_x.clamp(work.0, max_x), raw_y.clamp(work.1, max_y))
}

#[test]
fn maximize_work_area_math() {
    let work = (1920, 0, 3840, 1040); // Secondary monitor with 40px bottom taskbar
    let normal = NormalBounds {
        x: 2100,
        y: 120,
        width: 1240,
        height: 800,
    };
    let (rx, ry) = restore_drag_origin((2880, 20), 0.5, normal, 1.0, work);
    assert_eq!(rx, 2260);
    assert_eq!(ry, 0);
    let (rx_left, _) = restore_drag_origin((1925, 18), 0.0, normal, 1.0, work);
    assert_eq!(rx_left, 1920);
    assert_eq!(dwm_border_colorref(0), 0x003d_3128);
    assert_eq!(dwm_border_colorref(3), 0x00e2_d2c7);
}

fn toggle_maximize(ui: &AppWindow, saved: &std::cell::Cell<Option<NormalBounds>>) {
    let hwnd = window_hwnd(ui);
    let work = monitor_work_area(hwnd);
    if !ui.get_window_maximized() {
        let pos = ui.window().position();
        let size = ui.window().size();
        if size.width >= 800 && size.height >= 540 {
            saved.set(Some(NormalBounds {
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
            }));
        }
        let w = (work.2 - work.0).max(800) as u32;
        let h = (work.3 - work.1).max(540) as u32;
        ui.set_window_maximized(true);
        ui.window()
            .set_position(slint::PhysicalPosition::new(work.0, work.1));
        ui.window().set_size(slint::PhysicalSize::new(w, h));
    } else {
        let scale = ui.window().scale_factor().max(0.5);
        let fallback = NormalBounds {
            x: work.0 + ((work.2 - work.0) - (1240.0 * scale) as i32).max(0) / 2,
            y: work.1 + ((work.3 - work.1) - (800.0 * scale) as i32).max(0) / 2,
            width: (1240.0 * scale).round() as u32,
            height: (800.0 * scale).round() as u32,
        };
        let nb = saved.get().unwrap_or(fallback);
        let (cx, cy, cw, ch) = clamp_bounds(nb.x, nb.y, nb.width as i32, nb.height as i32, work);
        ui.set_window_maximized(false);
        ui.window()
            .set_size(slint::PhysicalSize::new(cw as u32, ch as u32));
        ui.window()
            .set_position(slint::PhysicalPosition::new(cx, cy));
    }
    apply_window_chrome(ui);
}

fn drag_frameless_window(
    ui: &AppWindow,
    cursor_ratio_x: f32,
    saved: &std::cell::Cell<Option<NormalBounds>>,
) {
    use slint::winit_030::WinitWindowAccessor;
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    if ui.get_window_maximized() {
        let hwnd = window_hwnd(ui);
        let work = monitor_work_area(hwnd);
        let scale = ui.window().scale_factor().max(0.5);
        let fallback = NormalBounds {
            x: work.0,
            y: work.1,
            width: (1240.0 * scale).round() as u32,
            height: (800.0 * scale).round() as u32,
        };
        let nb = saved.get().unwrap_or(fallback);
        let max_w = (work.2 - work.0).max(800) as u32;
        let max_h = (work.3 - work.1).max(540) as u32;
        let clamped_nb = NormalBounds {
            width: nb.width.min(max_w),
            height: nb.height.min(max_h),
            ..nb
        };
        let mut pt = POINT::default();
        let cursor = if unsafe { GetCursorPos(&mut pt) } != 0 {
            (pt.x, pt.y)
        } else {
            (work.0 + (work.2 - work.0) / 2, work.1 + 26)
        };
        let (rx, ry) = restore_drag_origin(cursor, cursor_ratio_x, clamped_nb, scale, work);
        ui.set_window_maximized(false);
        ui.window().set_size(slint::PhysicalSize::new(
            clamped_nb.width,
            clamped_nb.height,
        ));
        ui.window()
            .set_position(slint::PhysicalPosition::new(rx, ry));
        apply_window_chrome(ui);
    }
    let _ = ui.window().with_winit_window(|w| {
        let _ = w.drag_window();
    });
}

fn save_window_bounds(u: &AppWindow) {
    if u.get_window_maximized() || u.get_win_minimized() || u.get_in_tray() {
        return;
    }
    let pos = u.window().position();
    let size = u.window().size();
    let scale = u.window().scale_factor().max(0.5);
    let w = (size.width as f32 / scale).round() as i32;
    let h = (size.height as f32 / scale).round() as i32;
    if w >= 800
        && h >= 540
        && let Ok(db) = store::connect()
    {
        let _ = window_bounds(&db, Some((pos.x, pos.y, w, h)));
    }
}

fn request_window_close(u: &AppWindow, hide_now: bool) -> CloseRequestResponse {
    save_window_bounds(u);
    if u.get_supported() && u.get_minimize() {
        u.set_in_tray(true);
        if let Ok(db) = store::connect()
            && !pref(&db, "first_tray_hint", false, None).unwrap_or(true)
        {
            let _ = pref(&db, "first_tray_hint", false, Some(true));
            let en = u.get_lang_code().eq_ignore_ascii_case("en");
            notify_balloon(
                if en {
                    "GameSqueeze is running in the system tray"
                } else {
                    "GameSqueeze berjalan di system tray"
                },
                if en {
                    "Click the tray icon to reopen, or right-click → Quit to exit."
                } else {
                    "Klik ikon tray untuk membuka kembali, atau klik kanan → Keluar untuk menutup."
                },
            );
        }
        if hide_now {
            let _ = u.hide();
        }
        return CloseRequestResponse::HideWindow;
    }
    exit(u);
    CloseRequestResponse::KeepWindowShown
}

fn exit(u: &AppWindow) {
    save_window_bounds(u);
    if u.get_running() || u.get_testing() || u.get_analyzing() {
        u.invoke_reveal();
        u.set_exit_confirm_open(true);
    } else {
        let _ = slint::quit_event_loop();
    }
}
fn attach_tray(
    ui: &AppWindow,
    slot: &std::rc::Rc<std::cell::RefCell<Option<DesktopTray>>>,
) -> bool {
    // Drop previous tray handle first so we never duplicate icons on TaskbarCreated.
    slot.borrow_mut().take();
    let created = recreate_with_retries(3, || DesktopTray::new().ok().filter(|t| t.show().is_ok()));
    if let Some(t) = created {
        let weak = ui.as_weak();
        t.on_open_app(move || {
            if let Some(u) = weak.upgrade() {
                u.invoke_reveal()
            }
        });
        let weak = ui.as_weak();
        t.on_settings(move || {
            if let Some(u) = weak.upgrade() {
                u.invoke_reveal();
                if !u.get_running() {
                    u.set_page(5)
                }
            }
        });
        let weak = ui.as_weak();
        t.on_exit_app(move || {
            if let Some(u) = weak.upgrade() {
                exit(&u)
            }
        });
        let weak = ui.as_weak();
        t.on_toggle(move || {
            if let Some(u) = weak.upgrade()
                && u.get_running()
                && !u.get_stopping()
            {
                u.set_paused(!u.get_paused());
                u.invoke_control(i32::from(u.get_paused()));
                u.invoke_status()
            }
        });
        *slot.borrow_mut() = Some(t);
        ui.set_supported(true);
        ui.invoke_status();
        true
    } else {
        ui.set_supported(false);
        ui.set_minimize(false);
        false
    }
}

pub fn run(ui: &AppWindow, instance: InstanceGuard, silent: bool) -> Result<(), PlatformError> {
    use slint::winit_030::WinitWindowAccessor;
    let tray: std::rc::Rc<std::cell::RefCell<Option<DesktopTray>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let tray_status = tray.clone();
    let weak_st = ui.as_weak();
    let last_status = std::cell::Cell::new(None::<std::time::Instant>);
    ui.on_status(move || {
        let Some(u) = weak_st.upgrade() else { return };
        let guard = tray_status.borrow();
        let Some(t) = guard.as_ref() else { return };
        let active = u.get_running() && !u.get_stopping();
        let paused = active && u.get_paused();
        if active
            && !u.get_gaming_wait()
            && !paused
            && t.get_active()
            && !t.get_paused()
            && last_status.get().is_some_and(|x| x.elapsed().as_secs() < 1)
        {
            return;
        }
        last_status.set(Some(std::time::Instant::now()));
        let en = u.get_lang_code().eq_ignore_ascii_case("en");
        t.set_active(active);
        t.set_paused(paused);
        t.set_label(if !u.get_running() {
            if en { "Ready" } else { "Siap" }.into()
        } else if u.get_stopping() {
            if en { "Stopping…" } else { "Menghentikan…" }.into()
        } else if u.get_gaming_wait() && !paused {
            if en {
                "Gaming · Waiting for game to close"
            } else {
                "Gaming · Menunggu game ditutup"
            }
            .into()
        } else if paused {
            if en { "Paused" } else { "Dijeda" }.into()
        } else if en {
            format!("Processing {:.0}%", u.get_progress() * 100.).into()
        } else {
            format!("Memproses {:.0}%", u.get_progress() * 100.).into()
        });
    });

    let supported = attach_tray(ui, &tray);
    sync(ui, None);
    let weak = ui.as_weak();
    let first = std::cell::Cell::new(true);
    ui.on_reveal(move || {
        if let Some(u) = weak.upgrade() {
            u.set_system_reduce(system_reduce());
            if first.get()
                && let Ok(db) = store::connect()
                && let Ok(Some((x, y, w, h))) = window_bounds(&db, None)
            {
                // `x, y` are physical px and `w, h` are logical px: convert size to physical
                // before clamping against the originating monitor's work area.
                let scale = u.window().scale_factor().max(0.5);
                let phys_w = (w as f32 * scale).round() as i32;
                let phys_h = (h as f32 * scale).round() as i32;
                let work = monitor_work_area_at(x, y);
                let (cx, cy, cpw, cph) = clamp_bounds(x, y, phys_w, phys_h, work);
                u.window()
                    .set_size(slint::PhysicalSize::new(cpw as u32, cph as u32));
                u.window()
                    .set_position(slint::PhysicalPosition::new(cx, cy));
            }
            let _ = u.show();
            u.set_in_tray(false);
            u.set_win_minimized(false);
            u.window().set_minimized(false);
            let _ = u.window().with_winit_window(|w| {
                w.set_minimized(false);
                w.focus_window();
            });
            apply_window_chrome(&u);
            if first.replace(false) {
                u.invoke_load_cache();
                if u.get_scan_on_open() {
                    u.invoke_scan(false);
                }
            }
        }
    });
    let weak = ui.as_weak();
    ui.on_preference(move |id| {
        if let Some(u) = weak.upgrade() {
            sync(&u, Some(id))
        }
    });
    let normal_bounds = std::rc::Rc::new(std::cell::Cell::new(None::<NormalBounds>));
    {
        let weak_drag = ui.as_weak();
        let nb_drag = normal_bounds.clone();
        ui.on_window_drag(move |ratio_x| {
            if let Some(u) = weak_drag.upgrade() {
                drag_frameless_window(&u, ratio_x, &nb_drag);
            }
        });
    }
    {
        let weak_max = ui.as_weak();
        let nb_max = normal_bounds.clone();
        ui.on_window_toggle_maximize(move || {
            if let Some(u) = weak_max.upgrade() {
                toggle_maximize(&u, &nb_max);
            }
        });
    }
    {
        let weak_min = ui.as_weak();
        ui.on_window_minimize(move || {
            if let Some(u) = weak_min.upgrade() {
                u.set_win_minimized(true);
                u.window().set_minimized(true);
                let _ = u.window().with_winit_window(|w| w.set_minimized(true));
            }
        });
    }
    {
        let weak_cls = ui.as_weak();
        ui.on_window_close(move || {
            if let Some(u) = weak_cls.upgrade() {
                let _ = request_window_close(&u, true);
            }
        });
    }
    let weak = ui.as_weak();
    ui.on_exit_app(move || {
        if let Some(u) = weak.upgrade() {
            exit(&u)
        }
    });
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(u) = weak.upgrade() {
            return request_window_close(&u, false);
        }
        CloseRequestResponse::KeepWindowShown
    });

    // Re-register tray icon cleanly when Windows Explorer restarts (f09_restart)
    let weak_tb = ui.as_weak();
    let tray_tb = tray.clone();
    ui.on_recreate_tray(move || {
        if let Some(u) = weak_tb.upgrade() {
            if attach_tray(&u, &tray_tb) {
                crate::applog::ok(
                    crate::applog::Category::App,
                    Some("System Tray"),
                    "Ikon system tray berhasil didaftar ulang setelah Explorer restart",
                    None,
                );
                sync(&u, None);
            } else {
                crate::applog::error(
                    crate::applog::Category::App,
                    Some("TRAY_RESTART_FAIL"),
                    Some("System Tray"),
                    "Ikon tray gagal didaftar ulang setelah Explorer restart; jendela ditampilkan",
                    None,
                );
                let en = u.get_lang_code().eq_ignore_ascii_case("en");
                u.set_problem(
                    if en {
                        "System tray unavailable after Explorer restart; window restored."
                    } else {
                        "Ikon tray gagal didaftar ulang setelah Explorer restart; jendela ditampilkan."
                    }
                    .into(),
                );
                u.invoke_reveal();
            }
        }
    });
    let weak_watcher = ui.as_weak();
    let _taskbar_watcher = TaskbarWatcher::spawn(move || {
        let _ = weak_watcher.upgrade_in_event_loop(|u| u.invoke_recreate_tray());
    });

    if hidden(silent, supported) {
        ui.set_in_tray(true);
    } else {
        if silent && !supported {
            ui.set_problem(
                "Ikon system tray tidak tersedia; GameSqueeze dibuka dalam jendela biasa.".into(),
            );
        }
        ui.invoke_reveal();
    }
    let wake = instance
        .event
        .try_clone()
        .map_err(|e| PlatformError::Other(e.to_string()))?;
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = done.clone();
    let weak = ui.as_weak();
    let waiter = std::thread::spawn(move || {
        while unsafe { WaitForSingleObject(wake.as_raw_handle(), INFINITE) } == 0 {
            if stop.load(std::sync::atomic::Ordering::Acquire)
                || weak.upgrade_in_event_loop(|u| u.invoke_reveal()).is_err()
            {
                break;
            }
        }
    });
    let result = slint::run_event_loop_until_quit();
    done.store(true, std::sync::atomic::Ordering::Release);
    unsafe {
        SetEvent(instance.event.as_raw_handle());
    }
    let _ = waiter.join();
    drop(_taskbar_watcher);
    tray.borrow_mut().take();
    result
}
