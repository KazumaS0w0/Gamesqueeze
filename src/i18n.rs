#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    Id,
    En,
}

impl Lang {
    pub fn from_code(code: &str) -> Self {
        if code.eq_ignore_ascii_case("en") {
            Self::En
        } else {
            Self::Id
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::En => "en",
        }
    }

    #[cfg(test)]
    pub fn game_count(self, n: usize) -> String {
        match self {
            Self::Id => format!("{n} game"),
            Self::En => {
                if n == 1 {
                    "1 game".into()
                } else {
                    format!("{n} games")
                }
            }
        }
    }

    #[cfg(test)]
    pub fn format_decimal(self, value: f64, unit: &str) -> String {
        let s = format!("{value:.1} {unit}");
        match self {
            Self::Id => s.replace('.', ","),
            Self::En => s,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k05_language() {
        assert_eq!(Lang::from_code("id"), Lang::Id);
        assert_eq!(Lang::from_code("en"), Lang::En);
        assert_eq!(Lang::Id.code(), "id");
        assert_eq!(Lang::En.code(), "en");
        assert_eq!(Lang::Id.game_count(1), "1 game");
        assert_eq!(Lang::Id.game_count(3), "3 game");
        assert_eq!(Lang::En.game_count(1), "1 game");
        assert_eq!(Lang::En.game_count(3), "3 games");
        assert_eq!(Lang::Id.format_decimal(1.5, "GiB"), "1,5 GiB");
        assert_eq!(Lang::En.format_decimal(1.5, "GiB"), "1.5 GiB");
        assert!(!include_str!("../i18n/id/LC_MESSAGES/gamesqueeze.po").is_empty());
        assert!(!include_str!("../i18n/en/LC_MESSAGES/gamesqueeze.po").is_empty());
        let extract = |po: &str| -> std::collections::BTreeSet<String> {
            po.lines()
                .filter_map(|l| l.strip_prefix("msgid \"").and_then(|s| s.strip_suffix('"')))
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let id_keys = extract(include_str!("../i18n/id/LC_MESSAGES/gamesqueeze.po"));
        let en_keys = extract(include_str!("../i18n/en/LC_MESSAGES/gamesqueeze.po"));
        assert_eq!(id_keys, en_keys, "ID and EN .po msgid sets must match");
        assert!(id_keys.len() >= 150, "expected full UI .po coverage");
    }
}
