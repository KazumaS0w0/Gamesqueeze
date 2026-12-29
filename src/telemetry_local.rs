use std::collections::VecDeque;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use windows_sys::Win32::{
    Foundation::FILETIME,
    Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW},
    System::{
        IO::DeviceIoControl,
        Ioctl::{DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE},
        Threading::{
            GetCurrentProcess, GetProcessIoCounters, GetProcessTimes, GetSystemTimes, IO_COUNTERS,
        },
    },
};

fn ft_ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// Process-only fallback counters (used by unit tests and when volume I/O is unavailable).
fn read() -> [Option<u64>; 3] {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let mut io = IO_COUNTERS::default();
    unsafe {
        let process = GetCurrentProcess();
        let cpu = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        let valid = GetProcessIoCounters(process, &mut io) != 0;
        [
            cpu.then(|| ft_ticks(kernel) + ft_ticks(user)),
            valid.then_some(io.ReadTransferCount),
            valid.then_some(io.WriteTransferCount),
        ]
    }
}

/// System-wide CPU ticks `(idle, kernel_including_idle, user)` via non-admin `GetSystemTimes`.
/// Captures real CPU utilization including Windows `wof.sys` & NTFS compression threads.
pub fn read_system_cpu_ticks() -> Option<(u64, u64, u64)> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    (ok != 0).then(|| (ft_ticks(idle), ft_ticks(kernel), ft_ticks(user)))
}

fn query_drive_perf(letter: char) -> Option<(u64, u64)> {
    let dev_path = format!(r"\\.\{}:", letter.to_ascii_uppercase());
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(dev_path)
        .ok()?;
    let mut dp: DISK_PERFORMANCE = unsafe { std::mem::zeroed() };
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            IOCTL_DISK_PERFORMANCE,
            std::ptr::null(),
            0,
            (&raw mut dp).cast(),
            std::mem::size_of::<DISK_PERFORMANCE>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then(|| (dp.BytesRead.max(0) as u64, dp.BytesWritten.max(0) as u64))
}

fn fixed_drive_letters() -> Vec<char> {
    use std::os::windows::ffi::OsStrExt;
    const DRIVE_FIXED: u32 = 3;
    let mut out = Vec::new();
    for letter in 'C'..='Z' {
        let wide: Vec<u16> = std::ffi::OsStr::new(&format!("{letter}:\\"))
            .encode_wide()
            .chain([0])
            .collect();
        if unsafe { GetDriveTypeW(wide.as_ptr()) } == DRIVE_FIXED {
            out.push(letter);
        }
    }
    out
}

/// Real kernel-level volume Read/Write byte counters via non-admin `IOCTL_DISK_PERFORMANCE`.
/// Unlike `GetProcessIoCounters`, this accurately tracks `DeviceIoControl(FSCTL_SET_EXTERNAL_BACKING)`
/// (`wof.sys`) reads and compressed writes on the active game's NTFS volume.
pub fn read_volume_io_bytes(drive: &str) -> Option<(u64, u64)> {
    let trimmed = drive.trim().trim_start_matches(r"\\?\");
    if let Some(ch) = trimmed.chars().next().filter(|c| c.is_ascii_alphabetic())
        && let Some(pair) = query_drive_perf(ch)
    {
        return Some(pair);
    }
    let mut total_r = 0u64;
    let mut total_w = 0u64;
    let mut any = false;
    for letter in fixed_drive_letters() {
        if let Some((r, w)) = query_drive_perf(letter) {
            total_r = total_r.saturating_add(r);
            total_w = total_w.saturating_add(w);
            any = true;
        }
    }
    any.then_some((total_r, total_w))
}

struct VolumeIoCache {
    drive: String,
    at: std::time::Instant,
    value: Option<(u64, u64)>,
}

/// Cached wrapper over `read_volume_io_bytes` (~400 ms TTL) so concurrent 1s ticks from
/// `monitor.rs` and `telemetry_local.rs` only issue a single `IOCTL_DISK_PERFORMANCE` call.
pub(crate) fn cached_volume_io_bytes(drive: &str) -> Option<(u64, u64)> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<VolumeIoCache>>> =
        std::sync::OnceLock::new();
    let key = drive
        .trim()
        .trim_start_matches(r"\\?\")
        .to_ascii_uppercase();
    let now = std::time::Instant::now();
    let mutex = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    {
        let guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.as_ref()
            && entry.drive == key
            && now.saturating_duration_since(entry.at) < std::time::Duration::from_millis(400)
        {
            return entry.value;
        }
    }
    let val = read_volume_io_bytes(drive);
    let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(VolumeIoCache {
        drive: key,
        at: now,
        value: val,
    });
    val
}

#[derive(Default)]
struct History {
    previous: Option<(f64, [Option<u64>; 3])>,
    prev_sys_cpu: Option<(u64, u64, u64)>,
    prev_disk_io: Option<(f64, String, u64, u64)>,
    points: VecDeque<[Option<f64>; 3]>,
}

impl History {
    #[cfg(test)]
    fn push(&mut self, time: f64, current: [Option<u64>; 3], cores: usize) {
        let Some((last, prior)) = self.previous.replace((time, current)) else {
            return;
        };
        let seconds = time - last;
        if seconds <= 0. {
            return;
        }
        let point = std::array::from_fn(|i| {
            let rate = current[i]?.checked_sub(prior[i]?)? as f64 / seconds;
            if i == 0 {
                (cores > 0).then(|| (rate / 100_000. / cores as f64).min(100.))
            } else {
                Some(rate / 1_048_576.)
            }
        });
        if self.points.len() == 60 {
            self.points.pop_front();
        }
        self.points.push_back(point);
    }

    fn push_live(
        &mut self,
        time: f64,
        drive: &str,
        sys_cpu: Option<(u64, u64, u64)>,
        disk_io: Option<(u64, u64)>,
        proc_fallback: [Option<u64>; 3],
        cores: usize,
    ) -> bool {
        let prev_proc = self.previous.replace((time, proc_fallback));

        // 1. CPU %: prefer real system CPU (captures wof.sys + NTFS kernel work), fallback to process CPU
        let cpu_val = match (self.prev_sys_cpu, sys_cpu) {
            (Some((pi, pk, pu)), Some((ci, ck, cu))) => {
                self.prev_sys_cpu = Some((ci, ck, cu));
                let di = ci.saturating_sub(pi);
                let dk = ck.saturating_sub(pk);
                let du = cu.saturating_sub(pu);
                let total = dk.saturating_add(du);
                if total > 0 {
                    let busy = dk.saturating_sub(di).saturating_add(du);
                    Some((busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
                } else {
                    Some(0.0)
                }
            }
            (None, Some(cur)) => {
                self.prev_sys_cpu = Some(cur);
                None
            }
            _ => prev_proc.and_then(|(last, prior)| {
                let seconds = time - last;
                if seconds <= 0. || cores == 0 {
                    return None;
                }
                let rate = proc_fallback[0]?.checked_sub(prior[0]?)? as f64 / seconds;
                Some((rate / 100_000. / cores as f64).min(100.))
            }),
        };

        // 2. Disk Read & Write MiB/s: prefer real IOCTL_DISK_PERFORMANCE on target drive, fallback to process I/O
        let drive_key = drive.trim().to_ascii_uppercase();
        let (read_val, write_val) = match (self.prev_disk_io.as_ref(), disk_io) {
            (Some((last_t, last_drv, pr, pw)), Some((cr, cw))) if *last_drv == drive_key => {
                let seconds = time - *last_t;
                let res = if seconds > 0.0 {
                    (
                        Some(cr.saturating_sub(*pr) as f64 / seconds / 1_048_576.0),
                        Some(cw.saturating_sub(*pw) as f64 / seconds / 1_048_576.0),
                    )
                } else {
                    (None, None)
                };
                self.prev_disk_io = Some((time, drive_key, cr, cw));
                res
            }
            (_, Some((cr, cw))) => {
                self.prev_disk_io = Some((time, drive_key, cr, cw));
                (None, None)
            }
            _ => {
                let fb = |idx: usize| -> Option<f64> {
                    let (last, prior) = prev_proc?;
                    let seconds = time - last;
                    if seconds <= 0. {
                        return None;
                    }
                    let rate = proc_fallback[idx]?.checked_sub(prior[idx]?)? as f64 / seconds;
                    Some(rate / 1_048_576.)
                };
                (fb(1), fb(2))
            }
        };

        if cpu_val.is_none() && read_val.is_none() && write_val.is_none() {
            return false;
        }
        if self.points.len() == 60 {
            self.points.pop_front();
        }
        self.points.push_back([cpu_val, read_val, write_val]);
        true
    }

    fn peak(&self, index: usize) -> f64 {
        if index == 0 {
            100.
        } else {
            let raw = self
                .points
                .iter()
                .filter_map(|p| p[index])
                .fold(0.0f64, f64::max) as f32;
            f64::from(crate::monitor::nice_peak_mib(raw))
        }
    }

    fn series(&self, index: usize) -> slint::ModelRc<crate::Row> {
        let peak = self.peak(index);
        let en = crate::metrics::is_english();
        let len = self.points.len();
        crate::rows(
            self.points
                .iter()
                .enumerate()
                .map(|(i, sample)| {
                    let ago = len.saturating_sub(1 + i);
                    let ago_lbl = if ago == 0 {
                        if en { "Now".into() } else { "Sekarang".into() }
                    } else if en {
                        format!("−{ago}s")
                    } else {
                        format!("−{ago} dtk")
                    };
                    crate::Row {
                        can: sample[index].is_some(),
                        ratio: (sample[index].unwrap_or_default() / peak).clamp(0.0, 1.0) as f32,
                        meta: format!("{ago_lbl} · {}", label(index, sample[index])).into(),
                        ..Default::default()
                    }
                })
                .collect(),
        )
    }
}

fn label(index: usize, value: Option<f64>) -> String {
    let unit = if index == 0 { "%" } else { " MiB/s" };
    let en = crate::metrics::is_english();
    value.map_or_else(
        || "—".to_string(),
        |n| {
            let s = format!("{n:.1}{unit}");
            if en { s } else { s.replace('.', ",") }
        },
    )
}

pub fn bind(ui: &crate::AppWindow) {
    use slint::ComponentHandle;
    struct BindState {
        history: History,
        charts_populated: bool,
        last_metric: i32,
    }
    let weak = ui.as_weak();
    let state = std::cell::RefCell::new(BindState {
        history: History::default(),
        charts_populated: false,
        last_metric: -1,
    });
    let start = std::time::Instant::now();
    let cores = std::thread::available_parallelism().map_or(0, usize::from);
    ui.on_sample_load(move |active| {
        let Some(u) = weak.upgrade() else { return };
        let mut st = state.borrow_mut();
        if active {
            let drv = u.get_active_job_drive().to_string();
            let sys_cpu = read_system_cpu_ticks();
            let disk_io = cached_volume_io_bytes(&drv);
            let proc_fb = if sys_cpu.is_none() || disk_io.is_none() {
                read()
            } else {
                [None; 3]
            };
            let pushed = st.history.push_live(
                start.elapsed().as_secs_f64(),
                &drv,
                sys_cpu,
                disk_io,
                proc_fb,
                cores,
            );
            let latest = st.history.points.back().copied().unwrap_or([None; 3]);
            u.set_cpu_value(label(0, latest[0]).into());
            u.set_read_value(label(1, latest[1]).into());
            u.set_write_value(label(2, latest[2]).into());
            u.set_read_peak(format!("{:.0} MiB/s", st.history.peak(1)).into());
            u.set_write_peak(format!("{:.0} MiB/s", st.history.peak(2)).into());
            let metric = u.get_metric();
            if pushed && st.history.points.len() == 1 {
                u.set_cpu_chart(st.history.series(0));
                u.set_read_chart(st.history.series(1));
                u.set_write_chart(st.history.series(2));
                st.charts_populated = true;
                st.last_metric = metric;
            } else if !st.history.points.is_empty() && (pushed || metric != st.last_metric) {
                match metric {
                    1 => {
                        u.set_cpu_chart(st.history.series(0));
                        st.charts_populated = true;
                    }
                    2 => {
                        u.set_read_chart(st.history.series(1));
                        st.charts_populated = true;
                    }
                    3 => {
                        u.set_write_chart(st.history.series(2));
                        st.charts_populated = true;
                    }
                    _ => {}
                }
                st.last_metric = metric;
            }
        } else {
            st.history = History::default();
            st.last_metric = -1;
            if st.charts_populated {
                let empty = crate::rows(Vec::new());
                u.set_cpu_chart(empty.clone());
                u.set_read_chart(empty.clone());
                u.set_write_chart(empty);
                st.charts_populated = false;
            }
            u.set_cpu_value(label(0, None).into());
            u.set_read_value(label(1, None).into());
            u.set_write_value(label(2, None).into());
            u.set_read_peak(format!("{:.0} MiB/s", st.history.peak(1)).into());
            u.set_write_peak(format!("{:.0} MiB/s", st.history.peak(2)).into());
        }
    });
}

#[test]
fn process_rates() {
    crate::metrics::set_english_locale(false);
    let mut history = History::default();
    let before = [100, 1024, 0];
    let after = [20_000_100, 4_195_328, 2_097_152];
    history.push(1., before.map(Some), 4);
    assert!(history.points.is_empty());
    history.push(3., after.map(Some), 4);
    assert_eq!(
        history.points.back().copied(),
        Some([Some(25.), Some(2.), Some(1.)])
    );
    assert_eq!(label(0, Some(25.)), "25,0%");
    assert_eq!(label(1, Some(2.)), "2,0 MiB/s");
    assert_eq!(label(2, None), "—");
    history.push(4., [None, Some(1), Some(after[2])], 4);
    assert_eq!(history.points.back().copied(), Some([None, None, Some(0.)]));
    for t in 5..100 {
        history.push(t as f64, [None; 3], 4);
    }
    assert_eq!(history.points.len(), 60);
}

#[test]
fn system_cpu_and_disk_perf_live_counters() {
    let c0 = read_system_cpu_ticks().expect("GetSystemTimes must work without admin");
    let d0 = read_volume_io_bytes("C:").expect("IOCTL_DISK_PERFORMANCE C: must work without admin");
    assert!(c0.1 + c0.2 > 0);
    assert!(d0.0 > 0 || d0.1 > 0);

    // Verify History::push_live computes real system CPU % and disk MiB/s cleanly, and resets safely on drive switch
    let mut h = History::default();
    h.push_live(
        1.0,
        "D:",
        Some((100, 200, 50)),
        Some((1000, 500)),
        [None; 3],
        8,
    );
    assert!(h.points.is_empty());
    h.push_live(
        2.0,
        "D:",
        Some((150, 300, 150)), // d_idle=50, d_kernel=100, d_user=100 -> busy=150/200 = 75%
        Some((1000 + 20 * 1_048_576, 500 + 10 * 1_048_576)),
        [None; 3],
        8,
    );
    let last = h.points.back().copied().unwrap();
    assert!((last[0].unwrap() - 75.0).abs() < 0.01);
    assert!((last[1].unwrap() - 20.0).abs() < 0.01);
    assert!((last[2].unwrap() - 10.0).abs() < 0.01);
}

#[test]
fn windows_process_io() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("counter.bin");
    let start = read();
    std::fs::write(&file, vec![7; 65536]).unwrap();
    assert_eq!(std::fs::read(file).unwrap().len(), 65536);
    let end = read();
    assert!(end[0].unwrap() >= start[0].unwrap());
    for i in [1, 2] {
        assert!(end[i].unwrap() - start[i].unwrap() >= 65536);
    }
}
