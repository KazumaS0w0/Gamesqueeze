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
    }
}
