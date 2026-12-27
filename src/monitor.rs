#[test]
fn moving_rate() {
    let mut meter = Meter::default();
    assert_eq!(meter.tick(0, 0, 500), None);
    assert_eq!(meter.tick(1, 100, 500), Some((100., 4)));
    assert_eq!(meter.tick(3, 300, 500), Some((100., 2)));
    assert_eq!(meter.tick(14, 300, 500), None);
    assert_eq!(meter.tick(15, 400, 500), Some((100., 1)));
}

#[test]
fn smooth_eta_survives_large_file_stall() {
    let total = 2_000u128 * 1_048_576; // 2000 MiB
    let mut live = Live::new_without_os_io(total);
    // Seconds 1..3: 100 MiB/s file completions
    live.done = 100 * 1_048_576;
    let (r1, e1) = live.step_with_io(Some(100 * 1_048_576));
    assert!(r1 > 90.0 && e1.is_some());
    live.done = 200 * 1_048_576;
    let (r2, e2) = live.step_with_io(Some(200 * 1_048_576));
    assert!(r2 > 90.0 && e2.is_some());
    // Now stuck inside a giant 1.5 GiB .pak for 12 seconds (`done` doesn't advance, but process I/O reads 80 MiB/s)
    let mut io = 200 * 1_048_576u64;
    let mut last_eta = e2;
    for _ in 0..12 {
        io += 80 * 1_048_576;
        let (r, e) = live.step_with_io(Some(io));
        assert!(
            r > 20.0,
            "rate must not drop to zero during large file: {r}"
        );
        assert!(e.is_some(), "ETA must remain active during large file");
        last_eta = e;
    }
    assert!(last_eta.unwrap() < e2.unwrap(), "ETA should count down");
}

#[test]
fn format_eta_and_elapsed() {
    assert_eq!(fmt_duration(0, false), "00:00");
    assert_eq!(fmt_duration(65, false), "01:05");
    assert_eq!(fmt_duration(3725, false), "1j 02m");
    assert_eq!(fmt_duration(3725, true), "1h 02m");
    assert_eq!(fmt_elapsed(65), "01:05");
    assert_eq!(fmt_elapsed(3661), "1:01:01");
}

#[derive(Default)]
pub struct Meter {
    samples: std::collections::VecDeque<(u64, u128)>,
}
impl Meter {
    pub fn tick(&mut self, t: u64, n: u128, total: u128) -> Option<(f64, u64)> {
        self.samples.retain(|(sec, _)| t.saturating_sub(*sec) <= 10);
        self.samples.push_back((t, n));
        let &(start, prev) = self.samples.front()?;
        if start >= t || n <= prev {
            return None;
        }
        let rate = (n - prev) as f64 / (t - start) as f64;
        Some((rate, (total.saturating_sub(n) as f64 / rate).ceil() as u64))
    }
}

pub fn fmt_duration(secs: u64, en: bool) -> String {
    if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        if en {
            format!("{h}h {m:02}m")
        } else {
            format!("{h}j {m:02}m")
        }
    } else {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

pub fn fmt_elapsed(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
    } else {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

fn fmt_mib(val: f32, en: bool) -> String {
    let s = format!("{val:.1} MiB/s");
    if en { s } else { s.replace('.', ",") }
}

pub fn nice_peak_mib(max_val: f32) -> f32 {
    if max_val <= 2.0 {
        2.0
    } else if max_val <= 5.0 {
        5.0
    } else if max_val <= 10.0 {
        10.0
    } else if max_val <= 50.0 {
        (max_val / 10.0).ceil() * 10.0
    } else if max_val <= 200.0 {
        (max_val / 25.0).ceil() * 25.0
    } else {
        (max_val / 50.0).ceil() * 50.0
    }
}

fn read_drive_or_process_read_bytes(drive: &str) -> Option<u64> {
    if !drive.is_empty()
        && let Some((r, _)) = crate::telemetry_local::read_volume_io_bytes(drive)
    {
        return Some(r);
    }
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessIoCounters, IO_COUNTERS,
    };
    let mut io = IO_COUNTERS::default();
    if unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut io) } != 0 {
        Some(io.ReadTransferCount)
    } else {
        None
    }
}

#[derive(Default)]
pub struct Live {
    meter: Meter,
    seconds: u64,
    pub done: u128,
    last_done: u128,
    total: u128,
    drive: String,
    ema_rate_bps: f64,
    peak_mib: f32,
    last_io_read: Option<u64>,
    est_in_flight: u128,
    points: std::collections::VecDeque<f32>,
}

impl Live {
    #[cfg(test)]
    pub fn new(total: u128) -> Self {
        Self::new_for_drive(total, String::new())
    }

    pub fn new_for_drive(total: u128, drive: String) -> Self {
        let io_init = read_drive_or_process_read_bytes(&drive);
        let mut state = Self {
            total,
            drive,
            last_io_read: io_init,
            ..Self::default()
        };
        state.meter.tick(0, 0, total);
        state
    }

    #[cfg(test)]
    fn new_without_os_io(total: u128) -> Self {
        let mut state = Self {
            total,
            last_io_read: Some(0),
            ..Self::default()
        };
        state.meter.tick(0, 0, total);
        state
    }

    /// Advance 1 second and return `(rate_mib_per_sec, optional_eta_seconds)`.
    fn step_with_io(&mut self, current_io_read: Option<u64>) -> (f32, Option<u64>) {
        self.seconds += 1;
        let io_delta = match (self.last_io_read, current_io_read) {
            (Some(prev), Some(cur)) => cur.saturating_sub(prev),
            _ => 0,
        };
        if current_io_read.is_some() {
            self.last_io_read = current_io_read;
        }

        let sample = self.meter.tick(self.seconds, self.done, self.total);
        let done_advanced = self.done > self.last_done;
        if done_advanced {
            self.last_done = self.done;
            self.est_in_flight = 0;
        }

        let rate_bps = if done_advanced && let Some((r, _)) = sample {
            self.ema_rate_bps = if self.ema_rate_bps > 1.0 {
                0.65 * r + 0.35 * self.ema_rate_bps
            } else {
                r
            };
            self.ema_rate_bps
        } else if self.done < self.total {
            if io_delta >= 65_536 {
                // Single giant file mid-WOF: estimate in-flight progress from process I/O read bytes
                let headroom = self.total.saturating_sub(self.done).saturating_sub(1);
                self.est_in_flight = self
                    .est_in_flight
                    .saturating_add(u128::from(io_delta))
                    .min(headroom);
                let io_bps = io_delta as f64;
                self.ema_rate_bps = if self.ema_rate_bps > 1.0 {
                    0.45 * io_bps + 0.55 * self.ema_rate_bps
                } else {
                    io_bps
                };
                self.ema_rate_bps
            } else if self.ema_rate_bps > 4096.0 {
                // Brief WOF commit pause: decay gently instead of blinking to "—"
                self.ema_rate_bps *= 0.90;
                self.ema_rate_bps
            } else if self.done > 0 {
                self.done as f64 / self.seconds.max(1) as f64
            } else {
                0.0
            }
        } else {
            0.0
        };

        let rate_mib = (rate_bps / 1_048_576.0) as f32;
        if rate_mib > self.peak_mib {
            self.peak_mib = rate_mib;
        }
        let eff_done = self.done.saturating_add(self.est_in_flight).min(self.total);
        let eta_secs = if rate_bps >= 4096.0 && self.total > eff_done {
            Some(((self.total - eff_done) as f64 / rate_bps).ceil() as u64)
        } else if self.total > 0 && eff_done >= self.total {
            Some(0)
        } else {
            None
        };
        (rate_mib, eta_secs)
    }

    pub fn refresh(&mut self, u: &crate::AppWindow) {
        let en = crate::metrics::is_english();
        let (rate_mib, eta_secs) = self.step_with_io(read_drive_or_process_read_bytes(&self.drive));
        u.set_rate(if rate_mib > 0.05 {
            fmt_mib(rate_mib, en).into()
        } else {
            "—".into()
        });
        u.set_eta(
            eta_secs
                .map(|s| fmt_duration(s, en))
                .unwrap_or_else(|| "—".into())
                .into(),
        );
        u.set_elapsed(fmt_elapsed(self.seconds).into());
        u.set_peak_rate(if self.peak_mib > 0.05 {
            fmt_mib(self.peak_mib, en).into()
        } else {
            "—".into()
        });

        self.points.push_back(rate_mib);
        if self.points.len() > 60 {
            self.points.pop_front();
        }
        let raw_peak = self.points.iter().copied().fold(0.0f32, f32::max);
        let axis_peak = nice_peak_mib(raw_peak);
        u.set_chart_peak(format!("{:.0} MiB/s", axis_peak).into());
        let len = self.points.len();
        u.set_chart(crate::rows(
            self.points
                .iter()
                .enumerate()
                .map(|(i, &r)| {
                    let ago = len.saturating_sub(1 + i);
                    let ago_lbl = if ago == 0 {
                        if en { "Now".into() } else { "Sekarang".into() }
                    } else if en {
                        format!("−{ago}s")
                    } else {
                        format!("−{ago} dtk")
                    };
                    crate::Row {
                        can: r > 0.0,
                        ratio: (r / axis_peak).clamp(0.0, 1.0),
                        meta: format!("{ago_lbl} · {}", fmt_mib(r, en)).into(),
                        ..Default::default()
                    }
                })
                .collect(),
        ));
    }
}
