use crate::store::HistoryEntry;
use std::{borrow::Cow, fmt::Write};

/// Escape a CSV cell and neutralize spreadsheet formula prefixes (=, +, -, @, \t, \r, \n),
/// including formulas prefixed by leading whitespace.
pub(crate) fn csv_cell(raw: &str) -> Cow<'_, str> {
    let needs_prefix = raw.starts_with(['=', '+', '-', '@', '\t', '\r', '\n'])
        || raw.trim_start().starts_with(['=', '+', '-', '@']);
    let needs_quote = raw.contains([',', '"', '\n', '\r', '\t']);
    if !needs_prefix && !needs_quote {
        return Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len() + 4);
    if needs_quote {
        out.push('"');
    }
    if needs_prefix {
        out.push('\'');
    }
    if needs_quote && raw.contains('"') {
        for ch in raw.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
    } else {
        out.push_str(raw);
    }
    if needs_quote {
        out.push('"');
    }
    Cow::Owned(out)
}

fn localized_state(state: &str, en: bool) -> &str {
    if !en {
        return state;
    }
    match state {
        "Selesai" => "Completed",
        "Parsial" => "Partial",
        "Terhenti" => "Stopped",
        "Terputus" => "Interrupted",
        other => other,
    }
}

pub fn history_to_csv(entries: &[HistoryEntry]) -> String {
    let en = crate::metrics::is_english();
    let header = if en {
        "ID,Game,Status,Summary\n"
    } else {
        "ID,Game,Status,Ringkasan\n"
    };
    let mut out = String::with_capacity(header.len() + entries.len() * 80);
    out.push_str(header);
    for e in entries {
        let st = localized_state(&e.state, en);
        let _ = writeln!(
            out,
            "{},{},{},{}",
            e.id,
            csv_cell(&e.title),
            csv_cell(st),
            csv_cell(&e.summary)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn j11_report() {
        assert_eq!(csv_cell("=CMD()"), "'=CMD()");
        assert_eq!(csv_cell("+1+1"), "'+1+1");
        assert_eq!(
            csv_cell(" =HYPERLINK(\"http://x\")"),
            "\"' =HYPERLINK(\"\"http://x\"\")\""
        );
        assert_eq!(csv_cell("\n=CMD()"), "\"'\n=CMD()\"");
        assert_eq!(csv_cell("\t=1"), "\"'\t=1\"");
        assert_eq!(csv_cell("a, \"b\"\nc"), "\"a, \"\"b\"\"\nc\"");
        let csv = history_to_csv(&[HistoryEntry {
            id: 7,
            title: "=Evil, \"Game\"".into(),
            state: "Selesai".into(),
            summary: "Kompresi XPRESS8K".into(),
        }]);
        assert!(csv.starts_with("ID,Game,Status,Ringkasan\n"));
        assert!(csv.contains("7,\"'=Evil, \"\"Game\"\"\",Selesai,Kompresi XPRESS8K\n"));
        assert_eq!(localized_state("Selesai", true), "Completed");
        assert_eq!(localized_state("Terhenti", true), "Stopped");
        assert_eq!(localized_state("Terputus", true), "Interrupted");
    }
}
