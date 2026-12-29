use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

const NON_RUNTIME_DS_DIRS: [&str; 22] = [
    "_commonredist",
    "commonredist",
    "redist",
    "redistributables",
    "directx",
    "vcredist",
    "tools",
    "modtools",
    "sdk",
    "extras",
    "support",
    "crashreporter",
    "crashreport",
    "backup",
    "backups",
    "installer",
    "installers",
    "__installer",
    "thirdparty",
    "samples",
    "docs",
    "plugins_optional",
];

/// Returns true only when `file_name` is `dstorage.dll` or `dstoragecore.dll` located inside
/// a runtime game directory (ignoring redistributables, tools, SDKs, mods, caches, and backups).
pub fn is_runtime_ds_path(rel_dir: &Path, file_name: &str) -> bool {
    if !file_name.eq_ignore_ascii_case("dstorage.dll")
        && !file_name.eq_ignore_ascii_case("dstoragecore.dll")
    {
        return false;
    }
    for comp in rel_dir.components() {
        let std::path::Component::Normal(seg) = comp else {
            continue;
        };
        if crate::engine::segment_excluded(seg) {
            return false;
        }
        if let Some(s) = seg.to_str()
            && NON_RUNTIME_DS_DIRS
                .iter()
                .any(|d| s.eq_ignore_ascii_case(d))
        {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Confidence {
    Documented,
    Indicated,
    #[default]
    Unknown,
}

impl Confidence {
    #[cfg(test)]
    pub fn badge(self) -> &'static str {
        self.badge_localized(false)
    }

    pub fn badge_localized(self, en: bool) -> &'static str {
        if en {
            match self {
                Self::Documented => "DS · Documented",
                Self::Indicated => "DS · Indicated",
                Self::Unknown => "DS unknown",
            }
        } else {
            match self {
                Self::Documented => "DS · Terdokumentasi",
                Self::Indicated => "DS · Indikasi",
                Self::Unknown => "DS belum diketahui",
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocSource {
    pub platform: String,
    pub app_id: String,
    pub os: String,
    pub min_build: Option<u64>,
    pub max_build: Option<u64>,
    pub publisher: String,
    pub https_url: String,
    pub checked_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    pub confidence: Confidence,
    pub scan_complete: bool,
    pub files: Vec<String>,
    pub doc: Option<DocSource>,
    pub checked_at: Option<i64>,
}

pub fn parse_sources(json_text: &str) -> Vec<DocSource> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json_text)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(platform) = item.get("platform").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(app_id) = item.get("app_id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(os) = item.get("os").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(publisher) = item.get("publisher").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(https_url) = item.get("https_url").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(checked_at) = item.get("checked_at").and_then(|v| v.as_str()) else {
            continue;
        };
        if !os.eq_ignore_ascii_case("windows")
            || !https_url.starts_with("https://")
            || platform.trim().is_empty()
            || app_id.trim().is_empty()
            || publisher.trim().is_empty()
            || checked_at.trim().is_empty()
        {
            continue;
        }
        out.push(DocSource {
            platform: platform.to_owned(),
            app_id: app_id.to_owned(),
            os: os.to_owned(),
            min_build: item.get("min_build").and_then(|v| v.as_u64()),
            max_build: item.get("max_build").and_then(|v| v.as_u64()),
            publisher: publisher.to_owned(),
            https_url: https_url.to_owned(),
            checked_at: checked_at.to_owned(),
        });
    }
    out
}

pub fn bundled_sources() -> &'static [DocSource] {
    static CACHE: std::sync::OnceLock<Vec<DocSource>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| parse_sources(include_str!("../data/directstorage.json")))
        .as_slice()
}

pub fn match_source(
    sources: &[DocSource],
    platform: &str,
    app_id: Option<&str>,
    build: Option<&str>,
) -> Option<DocSource> {
    let app_id = app_id?;
    let build_num = build.and_then(|b| b.parse::<u64>().ok());
    sources
        .iter()
        .find(|s| {
            s.platform.eq_ignore_ascii_case(platform)
                && s.app_id == app_id
                && s.min_build
                    .is_none_or(|min| build_num.is_some_and(|b| b >= min))
                && s.max_build
                    .is_none_or(|max| build_num.is_some_and(|b| b <= max))
        })
        .cloned()
}

pub fn classify(
    files: Vec<String>,
    doc: Option<DocSource>,
    scan_complete: bool,
    checked_at: Option<i64>,
) -> Evidence {
    let confidence = if doc.is_some() {
        Confidence::Documented
    } else if !files.is_empty() {
        Confidence::Indicated
    } else {
        Confidence::Unknown
    };
    Evidence {
        confidence,
        scan_complete,
        files,
        doc,
        checked_at,
    }
}

pub fn save_evidence(
    db: &Connection,
    game_id: &str,
    generation: i64,
    complete: bool,
    files: &[String],
) -> rusqlite::Result<()> {
    let files_json = serde_json::to_string(files).unwrap_or_else(|_| "[]".to_owned());
    db.execute(
        "INSERT INTO ds_evidence(game,generation,complete,checked_at,files_json) VALUES(?,?,?,unixepoch(),?)
         ON CONFLICT(game) DO UPDATE SET generation=excluded.generation, complete=excluded.complete,
         checked_at=excluded.checked_at, files_json=excluded.files_json",
        params![game_id, generation, i64::from(complete), files_json],
    )?;
    Ok(())
}

pub fn load_evidence(
    db: &Connection,
    game_id: &str,
) -> rusqlite::Result<Option<(bool, i64, Vec<String>)>> {
    db.query_row(
        "SELECT complete, checked_at, files_json FROM ds_evidence WHERE game=?",
        [game_id],
        |r| {
            let complete: i64 = r.get(0)?;
            let checked_at: i64 = r.get(1)?;
            let json: String = r.get(2)?;
            let files: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
            Ok((complete != 0, checked_at, files))
        },
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h02_confidence() {
        let doc = DocSource {
            platform: "Steam".into(),
            app_id: "123".into(),
            os: "Windows".into(),
            min_build: None,
            max_build: None,
            publisher: "Studio".into(),
            https_url: "https://example.com/ds".into(),
            checked_at: "2026-01-01".into(),
        };
        let a = classify(vec![], Some(doc), true, Some(1));
        assert_eq!(a.confidence, Confidence::Documented);
        let b = classify(vec!["bin\\dstorage.dll".into()], None, false, Some(1));
        assert_eq!(b.confidence, Confidence::Indicated);
        assert!(!b.scan_complete);
        let c = classify(vec![], None, true, Some(1));
        assert_eq!(c.confidence, Confidence::Unknown);
        assert_eq!(c.confidence.badge(), "DS belum diketahui");
    }

    #[test]
    fn h03_sources() {
        assert!(bundled_sources().is_empty());
        let raw = r#"[
            {"platform":"Steam","app_id":"42","os":"Windows","min_build":10,"max_build":20,"publisher":"Pub","https_url":"https://example.com/a","checked_at":"2026-01-01"},
            {"platform":"Steam","app_id":"99","os":"Windows","publisher":"Pub","https_url":"http://insecure.example.com","checked_at":"2026-01-01"},
            {"platform":"Steam","app_id":"55","os":"Linux","publisher":"Pub","https_url":"https://example.com/b","checked_at":"2026-01-01"}
        ]"#;
        let sources = parse_sources(raw);
        assert_eq!(sources.len(), 1);
        assert!(match_source(&sources, "Steam", Some("42"), Some("15")).is_some());
        assert!(match_source(&sources, "Steam", Some("42"), Some("25")).is_none());
        assert!(match_source(&sources, "Steam", Some("43"), Some("15")).is_none());
    }

    #[test]
    fn h04_cache() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::store::migrate(&mut db).unwrap();
        db.execute_batch(
            "INSERT INTO games(id,root,title,aliases,status) VALUES('g1',x'01','Game','[]','local')",
        )
        .unwrap();
        save_evidence(&db, "g1", 1, true, &["bin\\dstorage.dll".into()]).unwrap();
        let (complete, checked_at, files) = load_evidence(&db, "g1").unwrap().unwrap();
        assert!(complete);
        assert!(checked_at > 0);
        assert_eq!(files, ["bin\\dstorage.dll"]);
        save_evidence(&db, "g1", 2, true, &[]).unwrap();
        let (_, _, files2) = load_evidence(&db, "g1").unwrap().unwrap();
        assert!(files2.is_empty());
    }

    #[test]
    fn ignores_non_runtime_redist_and_mod_ds_dll() {
        assert!(is_runtime_ds_path(Path::new(""), "dstorage.dll"));
        assert!(is_runtime_ds_path(Path::new("BIN"), "DStorage.dll"));
        assert!(is_runtime_ds_path(
            Path::new(r"Game\Binaries\Win64"),
            "dstoragecore.dll"
        ));
        assert!(!is_runtime_ds_path(Path::new("BIN"), "dstorage.dll.bak"));
        for bad in [
            r"_CommonRedist\DirectStorage",
            r"Redist\x64",
            r"DirectX\Extras",
            r"Engine\Binaries\ThirdParty\DirectStorage",
            r"Tools\ModKit",
            r"Mods\CustomPack",
            r"Backup\OldBin",
            r"CrashReporter",
            r"SDK\Bin",
        ] {
            assert!(
                !is_runtime_ds_path(Path::new(bad), "dstorage.dll"),
                "should ignore non-runtime dir {bad}"
            );
        }
    }
}
