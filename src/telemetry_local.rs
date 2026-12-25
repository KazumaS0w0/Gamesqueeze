use std::collections::VecDeque;
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::Threading::{GetCurrentProcess, GetProcessIoCounters, GetProcessTimes, IO_COUNTERS},
};

// The queue uses WOF in-process. These counters include UI work and cached I/O.
fn read() -> [Option<u64>; 3] {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let mut io = IO_COUNTERS::default();
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    // The process pseudo-handle is borrowed; all out pointers remain valid for each call.
    unsafe {
        let process = GetCurrentProcess();
        let cpu = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        let valid = GetProcessIoCounters(process, &mut io) != 0;
        [
            cpu.then(|| ticks(kernel) + ticks(user)),
            valid.then_some(io.ReadTransferCount),
            valid.then_some(io.WriteTransferCount),
        ]
    }
}

#[derive(Default)]
struct History {
    previous: Option<(f64, [Option<u64>; 3])>,
    points: VecDeque<[Option<f64>; 3]>,
}
impl History {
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
}

fn label(index: usize, value: Option<f64>) -> String {
    let unit = if index == 0 { "%" } else { " MiB/s" };
    value.map_or_else(
        || "—".to_string(),
        |n| format!("{n:.1}{unit}").replace('.', ","),
    )
}
impl History {
    fn series(&self, index: usize) -> slint::ModelRc<crate::Row> {
        let peak = if index == 0 {
            100.
        } else {
            self.points
                .iter()
                .filter_map(|p| p[index])
                .fold(0.001, f64::max)
        };
        crate::rows(
            self.points
                .iter()
                .map(|sample| crate::Row {
                    can: sample[index].is_some(),
                    ratio: (sample[index].unwrap_or_default() / peak) as f32,
                    meta: label(index, sample[index]).into(),
                    ..Default::default()
                })
                .collect(),
        )
    }
}

pub fn bind(ui: &crate::AppWindow) {
    use slint::ComponentHandle;
    let weak = ui.as_weak();
    let state = std::cell::RefCell::new(History::default());
    let start = std::time::Instant::now();
    let cores = std::thread::available_parallelism().map_or(0, usize::from);
    ui.on_sample_load(move |active| {
        let Some(u) = weak.upgrade() else { return };
        let mut history = state.borrow_mut();
        if active {
            history.push(start.elapsed().as_secs_f64(), read(), cores);
        } else {
            *history = History::default();
        }
        let latest = history.points.back().copied().unwrap_or([None; 3]);
        u.set_cpu_chart(history.series(0));
        u.set_read_chart(history.series(1));
        u.set_write_chart(history.series(2));
        u.set_cpu_value(label(0, latest[0]).into());
        u.set_read_value(label(1, latest[1]).into());
        u.set_write_value(label(2, latest[2]).into());
    });
}

#[test]
fn process_rates() {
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
