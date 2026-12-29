#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScheduleRule {
    pub enabled: bool,
    pub hour: u8,
    pub minute: u8,
    pub approved_games: Vec<String>,
    pub require_ac: bool,
    pub require_idle: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Conditions {
    pub on_ac: Option<bool>,
    pub idle: Option<bool>,
    pub game_running: Option<bool>,
    pub battery_saver: Option<bool>,
    pub patching: Option<bool>,
    pub has_direct_storage: bool,
}

impl ScheduleRule {
    pub fn is_due(&self, hour: u8, minute: u8, last_day: Option<u32>, today: u32) -> bool {
        self.enabled
            && !self.approved_games.is_empty()
            && self.hour == hour
            && self.minute == minute
            && last_day != Some(today)
    }

    pub fn allows_game(&self, game_id: &str) -> bool {
        self.enabled && self.approved_games.iter().any(|id| id == game_id)
    }
}

pub fn check_conditions(rule: &ScheduleRule, c: Conditions) -> Result<(), &'static str> {
    if !rule.enabled {
        return Err("Jadwal nonaktif");
    }
    if c.has_direct_storage {
        return Err("Game berindikasi DirectStorage wajib review manual");
    }
    if c.game_running != Some(false) {
        return Err("Game sedang berjalan atau status tidak diketahui");
    }
    if c.patching != Some(false) {
        return Err("Patch sedang berjalan atau status tidak diketahui");
    }
    if c.battery_saver != Some(false) {
        return Err("Mode hemat daya aktif atau tidak diketahui");
    }
    if rule.require_ac && c.on_ac != Some(true) {
        return Err("Perangkat tidak terhubung charger");
    }
    if rule.require_idle && c.idle != Some(true) {
        return Err("Perangkat tidak dalam kondisi idle");
    }
    Ok(())
}

fn idle_elapsed_ms(now: u32, last_input: u32) -> u32 {
    let diff = now.wrapping_sub(last_input) as i32;
    if diff < 0 { 0 } else { diff as u32 }
}

pub fn probe_windows_conditions(
    game_running: Option<bool>,
    patching: bool,
    has_direct_storage: bool,
) -> Conditions {
    use windows_sys::Win32::{
        System::{
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
            SystemInformation::GetTickCount,
        },
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };
    let mut power = SYSTEM_POWER_STATUS::default();
    let (on_ac, battery_saver) = if unsafe { GetSystemPowerStatus(&mut power) } != 0 {
        let ac = match power.ACLineStatus {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        };
        (ac, Some(power.SystemStatusFlag == 1))
    } else {
        (None, None)
    };
    let mut lii = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    let idle = if unsafe { GetLastInputInfo(&mut lii) } != 0 {
        let now = unsafe { GetTickCount() };
        let idle_ms = idle_elapsed_ms(now, lii.dwTime);
        Some(idle_ms >= 5 * 60 * 1000)
    } else {
        None
    };
    Conditions {
        on_ac,
        idle,
        game_running,
        battery_saver,
        patching: Some(patching),
        has_direct_storage,
    }
}

/// Pause at file boundary whenever scheduled conditions drop mid-batch, resuming
/// only after conditions recover (or exiting cleanly on user cancel).
pub fn wait_while_conditions_lost(
    rule: &ScheduleRule,
    signal: &std::sync::atomic::AtomicU8,
    mut probe: impl FnMut() -> Conditions,
    mut report: impl FnMut(Option<&'static str>),
) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    let mut paused_reason: Option<&'static str> = None;
    loop {
        if signal.load(Ordering::Acquire) == 2 {
            if paused_reason.is_some() {
                report(None);
            }
            return Err("Antrean dibatalkan".into());
        }
        match check_conditions(rule, probe()) {
            Ok(()) => {
                if paused_reason.is_some() {
                    report(None);
                }
                return Ok(());
            }
            Err(reason) => {
                if paused_reason != Some(reason) {
                    paused_reason = Some(reason);
                    report(Some(reason));
                }
                for _ in 0..10 {
                    if signal.load(Ordering::Acquire) == 2 {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
    }
}

pub fn toggle_approved(db: &rusqlite::Connection, game_id: &str) -> rusqlite::Result<ScheduleRule> {
    let mut rule = load_rule(db);
    if let Some(pos) = rule.approved_games.iter().position(|id| id == game_id) {
        rule.approved_games.remove(pos);
    } else if !game_id.is_empty() {
        rule.approved_games.push(game_id.to_owned());
    }
    save_rule(db, &rule)?;
    Ok(rule)
}

pub fn load_rule(db: &rusqlite::Connection) -> ScheduleRule {
    use rusqlite::OptionalExtension;
    let get = |k: &str| -> Option<String> {
        db.query_row("SELECT value FROM settings WHERE key=?", [k], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    };
    let enabled = get("schedule_enabled").as_deref() == Some("1");
    let hour = get("schedule_hour")
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(23)
        .min(23);
    let minute = get("schedule_minute")
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(0)
        .min(59);
    let require_ac = get("schedule_ac").as_deref() != Some("0");
    let require_idle = get("schedule_idle").as_deref() != Some("0");
    let approved_games = get("schedule_approved")
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default();
    ScheduleRule {
        enabled,
        hour,
        minute,
        approved_games,
        require_ac,
        require_idle,
    }
}

pub fn save_rule(db: &rusqlite::Connection, rule: &ScheduleRule) -> rusqlite::Result<()> {
    let approved = serde_json::to_string(&rule.approved_games).unwrap_or_else(|_| "[]".into());
    let tx = db.unchecked_transaction()?;
    for (k, v) in [
        (
            "schedule_enabled",
            if rule.enabled { "1" } else { "0" }.to_owned(),
        ),
        ("schedule_hour", rule.hour.min(23).to_string()),
        ("schedule_minute", rule.minute.min(59).to_string()),
        (
            "schedule_ac",
            if rule.require_ac { "1" } else { "0" }.to_owned(),
        ),
        (
            "schedule_idle",
            if rule.require_idle { "1" } else { "0" }.to_owned(),
        ),
        ("schedule_approved", approved),
    ] {
        tx.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES(?,?)",
            rusqlite::params![k, v],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k01_schedule() {
        let def = ScheduleRule::default();
        assert!(!def.enabled);
        assert!(!def.is_due(0, 0, None, 1));
        let rule = ScheduleRule {
            enabled: true,
            hour: 22,
            minute: 30,
            approved_games: vec!["g1".into()],
            require_ac: true,
            require_idle: true,
        };
        assert!(rule.is_due(22, 30, None, 10));
        // Missed time does not auto-catch-up
        assert!(!rule.is_due(22, 31, None, 10));
        // Already ran today
        assert!(!rule.is_due(22, 30, Some(10), 10));
        assert!(rule.allows_game("g1"));
        assert!(!rule.allows_game("g2"));
    }

    #[test]
    fn k02_conditions() {
        let rule = ScheduleRule {
            enabled: true,
            hour: 22,
            minute: 0,
            approved_games: vec!["g1".into()],
            require_ac: true,
            require_idle: true,
        };
        let ok = Conditions {
            on_ac: Some(true),
            idle: Some(true),
            game_running: Some(false),
            battery_saver: Some(false),
            patching: Some(false),
            has_direct_storage: false,
        };
        assert!(check_conditions(&rule, ok).is_ok());
        assert!(check_conditions(&rule, Conditions { on_ac: None, ..ok }).is_err());
        assert!(
            check_conditions(
                &rule,
                Conditions {
                    idle: Some(false),
                    ..ok
                }
            )
            .is_err()
        );
        assert!(
            check_conditions(
                &rule,
                Conditions {
                    game_running: Some(true),
                    ..ok
                }
            )
            .is_err()
        );
        assert!(
            check_conditions(
                &rule,
                Conditions {
                    battery_saver: Some(true),
                    ..ok
                }
            )
            .is_err()
        );
        assert!(
            check_conditions(
                &rule,
                Conditions {
                    patching: Some(true),
                    ..ok
                }
            )
            .is_err()
        );
        assert!(
            check_conditions(
                &rule,
                Conditions {
                    has_direct_storage: true,
                    ..ok
                }
            )
            .is_err()
        );

        // Mid-batch condition drop pauses at file boundary and resumes on recovery
        let sig = std::sync::atomic::AtomicU8::new(0);
        let mut step = 0usize;
        let mut events = Vec::new();
        wait_while_conditions_lost(
            &rule,
            &sig,
            || {
                step += 1;
                if step == 1 {
                    Conditions {
                        on_ac: Some(false),
                        ..ok
                    }
                } else {
                    ok
                }
            },
            |r| events.push(r),
        )
        .unwrap();
        assert_eq!(
            events,
            vec![Some("Perangkat tidak terhubung charger"), None]
        );

        // Approved games persistence toggle
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        crate::store::migrate(&mut db).unwrap();
        let r1 = toggle_approved(&db, "vol:1").unwrap();
        assert_eq!(r1.approved_games, vec!["vol:1"]);
        let r2 = toggle_approved(&db, "vol:1").unwrap();
        assert!(r2.approved_games.is_empty());
    }

    #[test]
    fn idle_elapsed_handles_clock_skew_and_wraparound() {
        assert_eq!(idle_elapsed_ms(10_000, 4_000), 6_000);
        // Fresh input timestamp slightly ahead of GetTickCount must clamp to 0, not ~49.7 days
        assert_eq!(idle_elapsed_ms(10_000, 10_016), 0);
        // Genuine 32-bit GetTickCount wraparound after 49.7 days
        assert_eq!(idle_elapsed_ms(1_000, u32::MAX - 5_000), 6_001);
        // Clock skew straddling 32-bit wraparound boundary
        assert_eq!(idle_elapsed_ms(u32::MAX - 5, 10), 0);
    }
}
