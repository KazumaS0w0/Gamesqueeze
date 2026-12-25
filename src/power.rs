#[derive(Clone, Copy, Debug)]
pub struct ShutdownPlan {
    pub opt_in: bool,
    pub countdown_secs: u32,
    pub cancelled: bool,
}

impl Default for ShutdownPlan {
    fn default() -> Self {
        Self {
            opt_in: false,
            countdown_secs: 60,
            cancelled: false,
        }
    }
}

impl ShutdownPlan {
    pub fn should_execute(
        self,
        all_succeeded: bool,
        window_visible: bool,
        user_interacted: bool,
    ) -> bool {
        self.opt_in
            && !self.cancelled
            && self.countdown_secs == 0
            && all_succeeded
            && window_visible
            && !user_interacted
    }

    pub fn execute_with_sink(
        self,
        all_succeeded: bool,
        window_visible: bool,
        user_interacted: bool,
        sink: impl FnOnce(),
    ) -> bool {
        if self.should_execute(all_succeeded, window_visible, user_interacted) {
            sink();
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k04_shutdown() {
        let mut fired = false;
        let def = ShutdownPlan::default();
        assert!(!def.opt_in);
        assert_eq!(def.countdown_secs, 60);
        assert!(!def.execute_with_sink(true, true, false, || fired = true));
        assert!(!fired);

        let ready = ShutdownPlan {
            opt_in: true,
            countdown_secs: 0,
            cancelled: false,
        };
        // Hidden, error, or user interaction must cancel
        assert!(!ready.execute_with_sink(false, true, false, || fired = true));
        assert!(!ready.execute_with_sink(true, false, false, || fired = true));
        assert!(!ready.execute_with_sink(true, true, true, || fired = true));
        assert!(!fired);

        assert!(ready.execute_with_sink(true, true, false, || fired = true));
        assert!(fired);
    }
}
