#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Health {
    Unavailable,
    Failed,
    NeedsRecompress,
    Partial,
    Optimized,
    Available,
}

impl Health {
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        self.label_localized(false)
    }

    pub fn label_localized(self, en: bool) -> &'static str {
        if en {
            match self {
                Self::Unavailable => "✕ Unavailable",
                Self::Failed => "! Failed",
                Self::NeedsRecompress => "↻ Needs recompress",
                Self::Partial => "◐ Partial",
                Self::Optimized => "✓ Optimized",
                Self::Available => "○ Available",
            }
        } else {
            match self {
                Self::Unavailable => "✕ Tidak tersedia",
                Self::Failed => "! Gagal",
                Self::NeedsRecompress => "↻ Perlu kompres ulang",
                Self::Partial => "◐ Parsial",
                Self::Optimized => "✓ Dioptimalkan",
                Self::Available => "○ Tersedia",
            }
        }
    }
}

pub fn classify(
    unavailable: bool,
    failed: bool,
    needs_recompress: bool,
    wof_count: usize,
    plain_candidates: usize,
    incomplete: bool,
) -> Health {
    if unavailable {
        Health::Unavailable
    } else if failed {
        Health::Failed
    } else if needs_recompress {
        Health::NeedsRecompress
    } else if incomplete || (wof_count > 0 && plain_candidates > 0) {
        Health::Partial
    } else if wof_count > 0 && plain_candidates == 0 {
        Health::Optimized
    } else {
        Health::Available
    }
}

pub fn coverage_label(compressed_eligible: u128, total_eligible: u128) -> String {
    if total_eligible == 0 {
        return "—".into();
    }
    let pct = (compressed_eligible as f64 / total_eligible as f64 * 100.0).clamp(0.0, 100.0);
    format!("{pct:.0}%").replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i02_health() {
        assert_eq!(classify(true, true, true, 1, 1, true), Health::Unavailable);
        assert_eq!(classify(false, true, true, 1, 1, true), Health::Failed);
        assert_eq!(
            classify(false, false, true, 1, 1, false),
            Health::NeedsRecompress
        );
        assert_eq!(classify(false, false, false, 1, 2, false), Health::Partial);
        assert_eq!(
            classify(false, false, false, 3, 0, false),
            Health::Optimized
        );
        assert_eq!(
            classify(false, false, false, 0, 5, false),
            Health::Available
        );
        assert_eq!(coverage_label(0, 0), "—");
        assert_eq!(coverage_label(50, 100), "50%");
        assert!(Health::Unavailable < Health::Failed);
        assert!(Health::Optimized < Health::Available);
    }
}
