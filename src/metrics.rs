use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH_LOCALE: AtomicBool = AtomicBool::new(false);

pub fn set_english_locale(english: bool) {
    ENGLISH_LOCALE.store(english, Ordering::Release);
}

pub fn is_english() -> bool {
    ENGLISH_LOCALE.load(Ordering::Acquire)
}

pub fn saved(logical: u64, allocated: Option<u64>, wof_file: bool) -> Option<u64> {
    if !wof_file {
        return Some(0);
    }
    allocated.map(|n| logical.saturating_sub(n))
}

pub fn iec(n: u128) -> String {
    let mut v = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
        if v < 1024.0 {
            return if unit == "B" {
                format!("{n} B")
            } else if ENGLISH_LOCALE.load(Ordering::Acquire) {
                format!("{v:.1} {unit}")
            } else {
                format!("{v:.1} {unit}").replace('.', ",")
            };
        }
        v /= 1024.0;
    }
    format!("{n} B")
}

pub fn iec_opt(n: Option<u128>) -> String {
    n.map_or_else(|| "—".to_owned(), iec)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeItem {
    pub id: String,
    pub drive: String,
    pub saved: u128,
    pub offline: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopeSummary {
    pub total_saved: u128,
    pub active_count: usize,
    pub offline_count: usize,
    pub per_drive: BTreeMap<String, u128>,
}

pub fn aggregate_scope(items: &[ScopeItem], drive_filter: Option<&str>) -> ScopeSummary {
    let mut seen = std::collections::HashSet::new();
    let mut summary = ScopeSummary::default();
    for item in items {
        if !seen.insert(item.id.as_str()) {
            continue;
        }
        if item.offline {
            summary.offline_count += 1;
            continue;
        }
        if drive_filter.is_some_and(|d| !d.is_empty() && !d.eq_ignore_ascii_case(&item.drive)) {
            continue;
        }
        summary.active_count += 1;
        summary.total_saved = summary.total_saved.saturating_add(item.saved);
        *summary.per_drive.entry(item.drive.clone()).or_default() += item.saved;
    }
    summary
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PotentialSummary {
    pub display: String,
    pub coverage_label: String,
    pub total: Option<u128>,
    pub analyzed: usize,
    pub eligible: usize,
}

pub fn summarize_potential(estimates: &[Option<u128>]) -> PotentialSummary {
    let eligible = estimates.len();
    let mut analyzed = 0usize;
    let mut total = 0u128;
    for v in estimates.iter().flatten() {
        analyzed += 1;
        total = total.saturating_add(*v);
    }
    let en = is_english();
    if analyzed == 0 {
        PotentialSummary {
            display: "—".into(),
            coverage_label: if en {
                "Not analyzed yet".into()
            } else {
                "Belum dianalisis".into()
            },
            total: None,
            analyzed: 0,
            eligible,
        }
    } else {
        PotentialSummary {
            display: format!("≈ {}", iec(total)),
            coverage_label: if en {
                format!("{analyzed} of {eligible} analyzed")
            } else {
                format!("{analyzed} dari {eligible} dianalisis")
            },
            total: Some(total),
            analyzed,
            eligible,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m01_actual() {
        assert_eq!(saved(8192, Some(4096), true), Some(4096));
        assert_eq!(saved(8192, Some(4096), false), Some(0));
        assert_eq!(saved(8192, None, true), None);
        assert_eq!(saved(12, Some(4096), true), Some(0));
    }

    #[test]
    fn m02_iec() {
        assert_eq!(iec_opt(None), "—");
        assert_eq!(iec_opt(Some(0)), "0 B");
        assert_eq!(iec(1536), "1,5 KiB");
        assert_eq!(iec(0), "0 B");
        assert_eq!(iec(1610612736), "1,5 GiB");
    }

    #[test]
    fn m03_scope() {
        let items = [
            ScopeItem {
                id: "vol1:1".into(),
                drive: "C:".into(),
                saved: 4,
                offline: false,
            },
            ScopeItem {
                id: "vol2:2".into(),
                drive: "D:".into(),
                saved: 6,
                offline: false,
            },
            ScopeItem {
                id: "vol1:1".into(),
                drive: "C:".into(),
                saved: 4,
                offline: false,
            },
            ScopeItem {
                id: "vol3:3".into(),
                drive: "E:".into(),
                saved: 9,
                offline: true,
            },
        ];
        let all = aggregate_scope(&items, None);
        assert_eq!(all.total_saved, 10);
        assert_eq!(all.active_count, 2);
        assert_eq!(all.offline_count, 1);
        let d_only = aggregate_scope(&items, Some("D:"));
        assert_eq!(d_only.total_saved, 6);
        assert_eq!(d_only.active_count, 1);
    }

    #[test]
    fn m04_unknown() {
        let partial = summarize_potential(&[Some(5), Some(0), None]);
        assert_eq!(partial.display, "≈ 5 B");
        assert_eq!(partial.coverage_label, "2 dari 3 dianalisis");
        assert_eq!(partial.total, Some(5));
        let none = summarize_potential(&[None, None]);
        assert_eq!(none.display, "—");
        assert_eq!(none.coverage_label, "Belum dianalisis");
        assert_eq!(none.total, None);
    }
}
