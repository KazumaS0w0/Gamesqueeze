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
        Ok(s) if s == expected => Ok(true),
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

use crate::{AppWindow, DesktopTray, store};
use slint::{CloseRequestResponse, ComponentHandle, PlatformError};
pub fn instance(silent: bool) -> io::Result<Option<OwnedHandle>> {
    claim(r"Local\GameSqueeze.Show.v1", silent)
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
    assert_eq!(default_method(&db, None).unwrap(), 2);
    default_method(&db, Some(1)).unwrap();
    assert_eq!(default_method(&db, None).unwrap(), 1);
    assert!(pref(&db, "scan_on_open", true, None).unwrap());
    pref(&db, "scan_on_open", true, Some(false)).unwrap();
    assert!(!pref(&db, "scan_on_open", true, None).unwrap());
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

pub fn notify_balloon(title: &str, body: &str) {
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::{
            Shell::{
                NIF_INFO, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE},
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
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 0x4753;
        data.uFlags = NIF_INFO | NIF_TIP;
        data.dwInfoFlags = NIIF_INFO;
        for (dst, ch) in data.szTip.iter_mut().zip("GameSqueeze".encode_utf16()) {
            *dst = ch;
        }
        for (dst, ch) in data.szInfoTitle.iter_mut().zip(title.encode_utf16()) {
            *dst = ch;
        }
        for (dst, ch) in data.szInfo.iter_mut().zip(body.encode_utf16()) {
            *dst = ch;
        }
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) } != 0;
        if added {
            std::thread::sleep(std::time::Duration::from_secs(4));
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data);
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

#[test]
fn f09_restart_msg() {
    assert_ne!(register_taskbar_restart_message(), 0);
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
    if let Some(m @ 0..=3) = update {
        db.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES('default_method',?)",
            [m.to_string()],
        )?;
    }
    db.query_row(
        "SELECT coalesce((SELECT value FROM settings WHERE key='default_method'),'2')",
        [],
        |r| {
            Ok(r.get::<_, String>(0)?
                .parse::<i32>()
                .unwrap_or(2)
                .clamp(0, 3))
        },
    )
}

fn settings(ui: &AppWindow, update: Option<i32>) -> Result<(), Box<dyn std::error::Error>> {
    if update.is_none() {
        store::load(None)?;
    }
    let db = store::connect()?;
    db.busy_timeout(std::time::Duration::from_millis(50))?;
    if update == Some(18) {
        store::reset_preferences(&db)?;
    }
    ui.set_theme(theme(
        &db,
        update.filter(|i| (7..=11).contains(i)).map(|i| i - 7),
    )?);
    ui.set_worker_mode(crate::performance::preference(
        &db,
        update.filter(|i| (3..=6).contains(i)).map(|i| i - 3),
    )?);
    ui.set_method(default_method(
        &db,
        update.filter(|i| (12..=15).contains(i)).map(|i| i - 12),
    )?);
    ui.set_scan_on_open(pref(
        &db,
        "scan_on_open",
        true,
        (update == Some(16)).then(|| !ui.get_scan_on_open()),
    )?);
    ui.set_auto_estimate(pref(
        &db,
        "auto_estimate",
        true,
        (update == Some(17)).then(|| !ui.get_auto_estimate()),
    )?);
    ui.set_notify_done(pref(
        &db,
        "notify_done",
        false,
        (update == Some(19)).then(|| !ui.get_notify_done()),
    )?);
    let current_lang = db
        .query_row("SELECT value FROM settings WHERE key='lang'", [], |r| {
            r.get::<_, String>(0)
        })
        .ok()
        .map(|s| crate::i18n::Lang::from_code(&s))
        .unwrap_or_default();
    let lang = if update == Some(20) {
        let next = match current_lang {
            crate::i18n::Lang::Id => crate::i18n::Lang::En,
            crate::i18n::Lang::En => crate::i18n::Lang::Id,
        };
        db.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES('lang',?)",
            [next.code()],
        )?;
        next
    } else {
        current_lang
    };
    ui.set_lang_code(lang.code().to_uppercase().into());
    let _ = slint::select_bundled_translation(lang.code());
    crate::metrics::set_english_locale(lang == crate::i18n::Lang::En);
    if update == Some(20) {
        ui.invoke_refresh();
    }
    let mut sched = crate::schedule::load_rule(&db);
    let mut sched_changed = false;
    match update {
        Some(24) => {
            sched.enabled = !sched.enabled;
            sched_changed = true;
        }
        Some(25) => {
            sched.hour = (sched.hour + 1) % 24;
            sched_changed = true;
        }
        Some(26) => {
            sched.require_ac = !sched.require_ac;
            sched_changed = true;
        }
        Some(27) => {
            sched.require_idle = !sched.require_idle;
            sched_changed = true;
        }
        _ => (),
    }
    if sched_changed {
        let _ = crate::schedule::save_rule(&db, &sched);
    }
    ui.set_schedule_enabled(sched.enabled);
    ui.set_schedule_hour(i32::from(sched.hour));
    ui.set_schedule_ac(sched.require_ac);
    ui.set_schedule_idle(sched.require_idle);
    ui.set_excluded_exts(crate::engine::load_exclusions(&db).join(",").into());
    ui.set_minimize(
        pref(
            &db,
            "close_to_tray",
            true,
            (update == Some(1)).then(|| !ui.get_minimize()),
        )? && ui.get_supported(),
    );
    ui.set_system_reduce(system_reduce());
    let mm = motion_mode(
        &db,
        update.filter(|i| (21..=23).contains(i)).map(|i| i - 21),
    )?;
    ui.set_motion_mode(mm);
    ui.set_reduce(if mm == 2 {
        true
    } else if mm == 1 {
        false
    } else {
        pref(
            &db,
            "reduce_motion",
            false,
            (update == Some(2)).then(|| !ui.get_reduce()),
        )?
    });
    ui.set_autostart(startup((update == Some(0)).then(|| !ui.get_autostart()))?);
    Ok(())
}
fn sync(ui: &AppWindow, update: Option<i32>) {
    match settings(ui, update) {
        Ok(()) => ui.set_problem("".into()),
        Err(e) => ui.set_problem(e.to_string().into()),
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

fn save_window_bounds(u: &AppWindow) {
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

fn exit(u: &AppWindow) {
    save_window_bounds(u);
    if u.get_running() || u.get_testing() || u.get_analyzing() {
        u.invoke_reveal();
        u.set_exit_confirm_open(true);
    } else {
        let _ = slint::quit_event_loop();
    }
}
pub fn run(ui: &AppWindow, instance: OwnedHandle, silent: bool) -> Result<(), PlatformError> {
    let _taskbar_msg = register_taskbar_restart_message();
    let tray = DesktopTray::new().ok().filter(|t| t.show().is_ok());
    let supported = tray.is_some();
    ui.set_supported(supported);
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
                let (cx, cy, cw, ch) = clamp_bounds(x, y, w, h, work_area());
                u.window()
                    .set_size(slint::LogicalSize::new(cw as f32, ch as f32));
                u.window()
                    .set_position(slint::PhysicalPosition::new(cx, cy));
            }
            let _ = u.show();
            u.set_in_tray(false);
            u.set_win_minimized(false);
            u.window().set_minimized(false);
            if first.replace(false) && u.get_scan_on_open() {
                u.invoke_scan(false);
            }
        }
    });
    let weak = ui.as_weak();
    ui.on_preference(move |id| {
        if let Some(u) = weak.upgrade() {
            sync(&u, Some(id))
        }
    });
    let weak = ui.as_weak();
    ui.on_exit_app(move || {
        if let Some(u) = weak.upgrade() {
            exit(&u)
        }
    });
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(u) = weak.upgrade() {
            save_window_bounds(&u);
            if supported && u.get_minimize() {
                u.set_in_tray(true);
                if let Ok(db) = store::connect()
                    && !pref(&db, "first_tray_hint", false, None).unwrap_or(true)
                {
                    let _ = pref(&db, "first_tray_hint", false, Some(true));
                    notify_balloon(
                        "GameSqueeze berjalan di system tray",
                        "Klik ikon tray untuk membuka kembali, atau klik kanan → Keluar untuk menutup.",
                    );
                }
                return CloseRequestResponse::HideWindow;
            }
            exit(&u)
        }
        CloseRequestResponse::KeepWindowShown
    });
    if let Some(t) = &tray {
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
        let tw = t.as_weak();
        let weak = ui.as_weak();
        let last = std::cell::Cell::new(None::<std::time::Instant>);
        ui.on_status(move || {
            if let (Some(u), Some(tray)) = (weak.upgrade(), tw.upgrade()) {
                let active = u.get_running() && !u.get_stopping();
                let paused = active && u.get_paused();
                if active
                    && !u.get_gaming_wait()
                    && !paused
                    && tray.get_active()
                    && !tray.get_paused()
                    && last.get().is_some_and(|x| x.elapsed().as_secs() < 1)
                {
                    return;
                }
                last.set(Some(std::time::Instant::now()));
                tray.set_active(active);
                tray.set_paused(paused);
                tray.set_label(if !u.get_running() {
                    "Siap".into()
                } else if u.get_stopping() {
                    "Menghentikan…".into()
                } else if u.get_gaming_wait() && !paused {
                    "Gaming · Menunggu game ditutup".into()
                } else if paused {
                    "Dijeda".into()
                } else {
                    format!("Memproses {:.0}%", u.get_progress() * 100.).into()
                });
            }
        });
    }
    if !hidden(silent, supported) {
        ui.invoke_reveal()
    }
    let wake = instance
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
        SetEvent(instance.as_raw_handle());
    }
    let _ = waiter.join();
    drop(tray);
    result
}
