use crate::store::HistoryEntry;

/// Escape a CSV cell and neutralize spreadsheet formula prefixes (=, +, -, @, \t, \r).
pub fn csv_cell(raw: &str) -> String {
    let safe = if raw.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{raw}")
    } else {
        raw.to_owned()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

pub fn history_to_csv(entries: &[HistoryEntry]) -> String {
    let mut out = String::from("ID,Game,Status,Ringkasan\n");
    for e in entries {
        out.push_str(&format!(
            "{},{},{},{}\n",
            e.id,
            csv_cell(&e.title),
            csv_cell(&e.state),
            csv_cell(&e.summary)
        ));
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
        assert_eq!(csv_cell("a, \"b\"\nc"), "\"a, \"\"b\"\"\nc\"");
        let csv = history_to_csv(&[HistoryEntry {
            id: 7,
            title: "=Evil, \"Game\"".into(),
            state: "Selesai".into(),
            summary: "Kompresi XPRESS8K".into(),
        }]);
        assert!(csv.starts_with("ID,Game,Status,Ringkasan\n"));
        assert!(csv.contains("7,\"'=Evil, \"\"Game\"\"\",Selesai,Kompresi XPRESS8K\n"));
    }
}
