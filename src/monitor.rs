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
fn pause_gap_does_not_spike_rate_or_peak() {
    use std::time::{Duration, Instant};
    let total = 4_000u128 * 1_048_576;
    let mut live = Live::new_without_os_io(total);
    let t0 = Instant::now();
    live.last_tick = Some(t0);

    live.done = 100 * 1_048_576;
    let (r1, _) = live.step_with_io_at(t0 + Duration::from_secs(1), Some(100 * 1_048_576));
    assert!((r1 - 100.0).abs() < 1.0, "unexpected initial rate: {r1}");
    let peak_before = live.peak_mib;

    // Simulate a 10-second pause / gaming-wait during which 4 GiB of unrelated disk reads happen
    let (r_resume, _) = live.step_with_io_at(t0 + Duration::from_secs(11), Some(4_196 * 1_048_576));
    assert!(
        r_resume <= peak_before + 0.1,
        "resume rate spiked after pause: {r_resume} vs peak {peak_before}"
    );
    assert!(
        live.peak_mib <= peak_before + 0.1,
        "peak_mib corrupted after pause: {} vs {}",
        live.peak_mib,
        peak_before
    );

    // Next normal 1-second tick with 80 MiB read must compute cleanly from the new baseline
    let (r_next, _) =
        live.step_with_io_at(t0 + Duration::from_secs(12), Some((4_196 + 80) * 1_048_576));
    assert!(
        r_next > 50.0 && r_next <= 120.0,
        "post-resume rate out of range: {r_next}"
    );
    assert!(live.peak_mib <= 120.0);
}

#[test]
fn in_flight_io_overshoot_does_not_freeze_eta_at_one_second() {
    let total = 500u128 * 1_048_576;
    let mut live = Live::new_without_os_io(total);
    let mut io = 0u64;
    let mut last_eta = None;
    for _ in 0..10 {
        io += 80 * 1_048_576; // 800 MiB cumulative > 500 MiB total while done == 0
        let (_, eta) = live.step_with_io(Some(io));
        last_eta = eta;
    }
    assert_eq!(
        last_eta, None,
        "overshot in-flight I/O estimate must not freeze ETA at 00:01 or 00:00"
    );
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
        && let Some((r, _)) = crate::telemetry_local::cached_volume_io_bytes(drive)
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
    last_tick: Option<std::time::Instant>,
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
            last_tick: Some(std::time::Instant::now()),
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
            last_tick: Some(std::time::Instant::now()),
            ..Self::default()
        };
        state.meter.tick(0, 0, total);
        state
    }

    #[cfg(test)]
    fn step_with_io(&mut self, current_io_read: Option<u64>) -> (f32, Option<u64>) {
        self.step_with_io_at(std::time::Instant::now(), current_io_read)
    }

    /// Advance 1 active second and return `(rate_mib_per_sec, optional_eta_seconds)`.
    fn step_with_io_at(
        &mut self,
        now: std::time::Instant,
        current_io_read: Option<u64>,
    ) -> (f32, Option<u64>) {
        let gap_exceeded = self.last_tick.is_some_and(|prev| {
            now.saturating_duration_since(prev) > std::time::Duration::from_millis(2500)
        });
        self.last_tick = Some(now);
        self.seconds += 1;

        if gap_exceeded {
            // Re-baseline counters after Pause / Gaming-Wait so unrelated disk I/O
            // accumulated during the gap never produces a huge false spike.
            if current_io_read.is_some() {
                self.last_io_read = current_io_read;
            }
            self.last_done = self.done;
            self.est_in_flight = 0;
            self.meter = Meter::default();
            self.meter.tick(self.seconds, self.done, self.total);
            let rate_bps = if self.done < self.total {
                self.ema_rate_bps
            } else {
                0.0
            };
            let rate_mib = (rate_bps / 1_048_576.0) as f32;
            let eta_secs = if self.total > 0 && self.done >= self.total {
                Some(0)
            } else if rate_bps >= 4096.0 && self.total > self.done {
                Some(((self.total - self.done) as f64 / rate_bps).ceil() as u64)
            } else {
                None
            };
            return (rate_mib, eta_secs);
        }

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
                // Single giant file mid-WOF: estimate in-flight progress from I/O read bytes
                let remaining = self.total.saturating_sub(self.done);
                self.est_in_flight = self
                    .est_in_flight
                    .saturating_add(u128::from(io_delta))
                    .min(remaining);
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
        let eta_secs = if self.total > 0 && self.done >= self.total {
            Some(0)
        } else if rate_bps >= 4096.0 {
            let eff_done = self.done.saturating_add(self.est_in_flight);
            if eff_done < self.total {
                let secs = ((self.total - eff_done) as f64 / rate_bps).ceil() as u64;
                if self.est_in_flight > 0 && secs <= 1 {
                    None
                } else {
                    Some(secs)
                }
            } else {
                None
            }
        } else {
            None
        };
        (rate_mib, eta_secs)
    }

    pub fn refresh(&mut self, u: &crate::AppWindow) {
        let en = crate::metrics::is_english();
        let (rate_mib, eta_secs) = self.step_with_io_at(
            std::time::Instant::now(),
            read_drive_or_process_read_bytes(&self.drive),
        );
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
