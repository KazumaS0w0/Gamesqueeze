use std::cell::Cell;
use std::marker::PhantomData;

thread_local! {
    static SLEEP_GUARD_DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// RAII guard preventing Windows from entering sleep/idle while WOF compression
/// or decompression is actively running. Automatically releases on drop.
/// `!Send` with a thread-local refcount so nested guards never clear an outer
/// guard's `ES_SYSTEM_REQUIRED`.
pub struct SleepGuard {
    active: bool,
    _not_send: PhantomData<*const ()>,
}

impl SleepGuard {
    pub fn acquire() -> Self {
        use windows_sys::Win32::System::Power::{
            ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
        };
        let depth = SLEEP_GUARD_DEPTH.with(Cell::get);
        if depth > 0 {
            SLEEP_GUARD_DEPTH.with(|c| c.set(depth + 1));
            return Self {
                active: true,
                _not_send: PhantomData,
            };
        }
        let prev = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        let active = prev != 0;
        if active {
            SLEEP_GUARD_DEPTH.with(|c| c.set(1));
        }
        Self {
            active,
            _not_send: PhantomData,
        }
    }
}

impl Drop for SleepGuard {
    fn drop(&mut self) {
        if self.active {
            let rem = SLEEP_GUARD_DEPTH.with(|c| {
                let next = c.get().saturating_sub(1);
                c.set(next);
                next
            });
            if rem == 0 {
                use windows_sys::Win32::System::Power::{ES_CONTINUOUS, SetThreadExecutionState};
                unsafe {
                    SetThreadExecutionState(ES_CONTINUOUS);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ShutdownPlan {
    pub opt_in: bool,
    pub countdown_secs: u32,
    pub cancelled: bool,
}

#[cfg(test)]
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

/// Request a clean planned Windows shutdown after enabling SeShutdownPrivilege.
/// Only invoked in production when opt-in per-batch countdown reaches 0 without cancellation.
pub fn request_windows_shutdown() -> std::io::Result<()> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LUID},
        Security::{
            AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
            SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
            TOKEN_QUERY,
        },
        System::{
            Shutdown::{
                InitiateSystemShutdownExW, SHTDN_REASON_FLAG_PLANNED,
                SHTDN_REASON_MAJOR_APPLICATION,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };
    let mut token = std::ptr::null_mut();
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let mut luid = LUID::default();
    let priv_ok = unsafe { LookupPrivilegeValueW(std::ptr::null(), SE_SHUTDOWN_NAME, &mut luid) };
    if priv_ok != 0 {
        let tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        unsafe {
            AdjustTokenPrivileges(token, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut());
        }
    }
    unsafe { CloseHandle(token) };
    let msg: Vec<u16> = "GameSqueeze: seluruh pekerjaan selesai.\0"
        .encode_utf16()
        .collect();
    let ok = unsafe {
        InitiateSystemShutdownExW(
            std::ptr::null(),
            msg.as_ptr(),
            0,
            0,
            0,
            SHTDN_REASON_MAJOR_APPLICATION | SHTDN_REASON_FLAG_PLANNED,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_guard_raii() {
        let g1 = SleepGuard::acquire();
        assert_eq!(SLEEP_GUARD_DEPTH.with(Cell::get), 1);
        let g2 = SleepGuard::acquire();
        assert_eq!(SLEEP_GUARD_DEPTH.with(Cell::get), 2);
        drop(g2);
        assert_eq!(SLEEP_GUARD_DEPTH.with(Cell::get), 1);
        drop(g1);
        assert_eq!(SLEEP_GUARD_DEPTH.with(Cell::get), 0);
    }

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
