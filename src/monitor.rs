#[test]
fn moving_rate() {
    let mut meter = Meter::default();
    assert_eq!(meter.tick(0, 0, 500), None);
    assert_eq!(meter.tick(1, 100, 500), Some((100., 4)));
    assert_eq!(meter.tick(3, 300, 500), Some((100., 2)));
    assert_eq!(meter.tick(14, 300, 500), None);
    assert_eq!(meter.tick(15, 400, 500), Some((100., 1)));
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

#[derive(Default)]
pub struct Live {
    meter: Meter,
    seconds: u64,
    pub done: u128,
    total: u128,
    points: std::collections::VecDeque<f32>,
}
impl Live {
    pub fn new(total: u128) -> Self {
        let mut state = Self {
            total,
            ..Self::default()
        };
        state.meter.tick(0, 0, total);
        state
    }
    pub fn refresh(&mut self, u: &crate::AppWindow) {
        self.seconds += 1;
        let sample = self.meter.tick(self.seconds, self.done, self.total);
        let rate = sample.map_or(0., |s| s.0 as f32 / 1048576.);
        u.set_rate(if rate > 0. {
            format!("{rate:.1} MiB/s").replace('.', ",").into()
        } else {
            "—".into()
        });
        u.set_eta(
            sample
                .map(|(_, s)| format!("{}:{:02}", s / 60, s % 60))
                .unwrap_or_else(|| "—".into())
                .into(),
        );
        self.points.push_back(rate);
        if self.points.len() > 60 {
            self.points.pop_front();
        }
        let peak = self.points.iter().copied().fold(1., f32::max);
        u.set_chart(crate::rows(
            self.points
                .iter()
                .map(|r| crate::Row {
                    ratio: r / peak,
                    meta: format!("{r:.1} MiB/s").into(),
                    ..Default::default()
                })
                .collect(),
        ));
    }
}
