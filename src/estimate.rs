use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SizeClass {
    Small,  // < 16 MiB
    Medium, // 16 - 256 MiB
    Large,  // > 256 MiB
}

impl SizeClass {
    pub fn of(bytes: u64) -> Self {
        const MIB16: u64 = 16 << 20;
        const MIB256: u64 = 256 << 20;
        if bytes < MIB16 {
            Self::Small
        } else if bytes <= MIB256 {
            Self::Medium
        } else {
            Self::Large
        }
    }
}

pub type GroupKey = (String, SizeClass);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub rel: String,
    pub logical: u64,
    pub mtime: i64,
    pub wof: bool,
}

impl Candidate {
    pub fn group(&self) -> GroupKey {
        let ext = Path::new(&self.rel)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        (ext, SizeClass::of(self.logical))
    }
}

pub fn has_sampleable_candidate(candidates: &[Candidate]) -> bool {
    candidates.iter().any(|c| !c.wof && c.logical >= (1 << 20))
}

/// Deterministic stratified selection of up to `limit` (default 8) non-WOF candidates >= 1 MiB,
/// weighted by total bytes per (extension, size_class) group.
pub fn select_samples(candidates: &[Candidate], limit: usize) -> Vec<Candidate> {
    let mut groups: BTreeMap<GroupKey, Vec<Candidate>> = BTreeMap::new();
    for c in candidates {
        if !c.wof && c.logical >= (1 << 20) {
            groups.entry(c.group()).or_default().push(c.clone());
        }
    }
    for list in groups.values_mut() {
        list.sort_by(|a, b| b.logical.cmp(&a.logical).then_with(|| a.rel.cmp(&b.rel)));
    }
    let mut group_order: Vec<(u128, GroupKey)> = groups
        .iter()
        .map(|(k, v)| {
            let bytes: u128 = v.iter().map(|c| u128::from(c.logical)).sum();
            (bytes, k.clone())
        })
        .collect();
    group_order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut chosen = Vec::new();
    let mut round = 0usize;
    while chosen.len() < limit {
        let mut added_any = false;
        for (_, key) in &group_order {
            if chosen.len() >= limit {
                break;
            }
            if let Some(item) = groups.get(key).and_then(|v| v.get(round)) {
                chosen.push(item.clone());
                added_any = true;
            }
        }
        if !added_any {
            break;
        }
        round += 1;
    }
    chosen
}

#[derive(Clone, Debug)]
pub struct SampleOutcome {
    pub group: GroupKey,
    pub before: u64,
    pub after: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EstimateResult {
    pub potential: u128,
    pub covered: u128,
}

/// Extrapolate group sample reduction ratios onto represented population bytes only.
pub fn extrapolate(population: &[Candidate], outcomes: &[SampleOutcome]) -> EstimateResult {
    let mut sample_totals: BTreeMap<GroupKey, (u128, u128)> = BTreeMap::new();
    for o in outcomes {
        if o.before == 0 {
            continue;
        }
        let e = sample_totals.entry(o.group.clone()).or_default();
        e.0 += u128::from(o.before);
        e.1 += u128::from(o.before.saturating_sub(o.after));
    }
    let mut pop_totals: BTreeMap<GroupKey, u128> = BTreeMap::new();
    for c in population {
        if !c.wof {
            *pop_totals.entry(c.group()).or_default() += u128::from(c.logical);
        }
    }
    let mut potential = 0u128;
    let mut covered = 0u128;
    for (group, (sample_before, sample_saved)) in sample_totals {
        if sample_before == 0 {
            continue;
        }
        if let Some(&pop_bytes) = pop_totals.get(&group) {
            let ratio = (sample_saved as f64 / sample_before as f64).clamp(0.0, 1.0);
            covered += pop_bytes;
            potential += ((pop_bytes as f64) * ratio).floor() as u128;
        }
    }
    EstimateResult { potential, covered }
}

/// Deterministic fingerprint of eligible candidate set for cache invalidation.
pub fn fingerprint(candidates: &[Candidate]) -> String {
    let mut items: Vec<_> = candidates
        .iter()
        .filter(|c| !c.wof)
        .map(|c| (&c.rel, c.logical, c.mtime))
        .collect();
    items.sort_unstable();
    let mut hash: u64 = 0xcbf29ce484222325;
    for (rel, len, mtime) in items {
        for b in rel
            .as_bytes()
            .iter()
            .copied()
            .chain(len.to_le_bytes())
            .chain(mtime.to_le_bytes())
        {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    format!("{hash:016x}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheLookup {
    Hit(EstimateResult),
    Unmeasurable,
    Miss,
}

pub fn load_cache_status(
    db: &Connection,
    game: &str,
    fp: &str,
    method: &str,
) -> rusqlite::Result<CacheLookup> {
    let row: Option<(i64, i64)> = db
        .query_row(
            "SELECT covered, estimate FROM samples WHERE game=? AND fingerprint=? AND method=?",
            params![game, fp, method],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((c, _)) if c < 0 => CacheLookup::Unmeasurable,
        Some((covered, estimate)) => CacheLookup::Hit(EstimateResult {
            covered: u128::try_from(covered).unwrap_or(0),
            potential: u128::try_from(estimate).unwrap_or(0),
        }),
        None => CacheLookup::Miss,
    })
}

#[cfg(test)]
pub fn load_cache(
    db: &Connection,
    game: &str,
    fp: &str,
    method: &str,
) -> rusqlite::Result<Option<EstimateResult>> {
    match load_cache_status(db, game, fp, method)? {
        CacheLookup::Hit(res) => Ok(Some(res)),
        CacheLookup::Unmeasurable | CacheLookup::Miss => Ok(None),
    }
}

pub fn save_unmeasurable(
    db: &Connection,
    game: &str,
    fp: &str,
    method: &str,
) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO samples(game,fingerprint,method,covered,estimate) VALUES(?,?,?,-1,0)",
        params![game, fp, method],
    )?;
    Ok(())
}

pub fn save_cache(
    db: &Connection,
    game: &str,
    fp: &str,
    method: &str,
    result: EstimateResult,
) -> rusqlite::Result<()> {
    if result.covered == 0 {
        return Ok(());
    }
    let covered = i64::try_from(result.covered).unwrap_or(i64::MAX);
    let estimate = i64::try_from(result.potential).unwrap_or(i64::MAX);
    db.execute(
        "INSERT OR REPLACE INTO samples(game,fingerprint,method,covered,estimate) VALUES(?,?,?,?,?)",
        params![game, fp, method, covered, estimate],
    )?;
    Ok(())
}

/// Returns true if system is on battery saver or scratch drive has < 128 MiB free.
pub fn idle_deferred() -> Option<&'static str> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut power = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut power) } != 0 && power.SystemStatusFlag == 1 {
        return Some("Analisis ditunda: mode hemat daya aktif");
    }
    let temp = std::env::temp_dir();
    if crate::storage::capacity(&temp.to_string_lossy()).is_none_or(|(_, free)| free < (128 << 20))
    {
        return Some("Analisis ditunda: ruang scratch sementara kurang");
    }
    None
}

pub fn analyze_candidates_in_dir(
    root: &Path,
    candidates: &[Candidate],
    method: &'static str,
    max_samples: usize,
    cancel: &AtomicBool,
    scratch_root: &Path,
) -> Option<EstimateResult> {
    let picks = select_samples(candidates, max_samples.max(1));
    if picks.is_empty() {
        return None;
    }
    let sample_bytes = crate::compact::ESTIMATE_SAMPLE_BYTES as u64;
    let mut outcomes = Vec::with_capacity(picks.len());
    for pick in picks {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let full = root.join(&pick.rel);
        if let Ok(measured) =
            crate::compact::samples_for_estimate(&full, &[method], cancel, scratch_root)
            && let Some(m) = measured.first()
        {
            outcomes.push(SampleOutcome {
                group: pick.group(),
                before: sample_bytes,
                after: u64::from(m.size),
            });
        }
    }
    if outcomes.is_empty() {
        return None;
    }
    let res = extrapolate(candidates, &outcomes);
    (res.covered > 0).then_some(res)
}

#[cfg(test)]
pub fn analyze_candidates(
    root: &Path,
    candidates: &[Candidate],
    method: &'static str,
    max_samples: usize,
    cancel: &AtomicBool,
) -> Option<EstimateResult> {
    if !has_sampleable_candidate(candidates) {
        return None;
    }
    let Ok(scratch) = crate::compact::scratch_dir() else {
        return None;
    };
    let res = analyze_candidates_in_dir(
        root,
        candidates,
        method,
        max_samples,
        cancel,
        scratch.path(),
    );
    let _ = scratch.close();
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(rel: &str, logical: u64, mtime: i64, wof: bool) -> Candidate {
        Candidate {
            rel: rel.to_owned(),
            logical,
            mtime,
            wof,
        }
    }

    #[test]
    fn c09_sample() {
        let mut items: Vec<_> = (0..12)
            .map(|i| {
                let ext = if i % 3 == 0 {
                    "pak"
                } else if i % 3 == 1 {
                    "ucas"
                } else {
                    "vpk"
                };
                cand(
                    &format!("dir/f{i:02}.{ext}"),
                    (2 + i as u64) << 20,
                    100,
                    i == 11,
                )
            })
            .collect();
        let forward = select_samples(&items, 8);
        items.reverse();
        let reversed = select_samples(&items, 8);
        assert_eq!(forward.len(), 8);
        assert_eq!(forward, reversed);
        assert!(forward.iter().all(|c| !c.wof));
    }

    #[test]
    fn c10_weight() {
        let pop = vec![
            cand("a.pak", 1000, 1, false),
            cand("b.ucas", 9000, 1, false),
            cand("unrep.vpk", 5000, 1, false),
        ];
        let outcomes = vec![
            SampleOutcome {
                group: ("pak".into(), SizeClass::Small),
                before: 100,
                after: 60,
            },
            SampleOutcome {
                group: ("ucas".into(), SizeClass::Small),
                before: 100,
                after: 100,
            },
        ];
        let res = extrapolate(&pop, &outcomes);
        assert_eq!(res.potential, 400);
        assert_eq!(res.covered, 10000);
    }

    #[test]
    fn c11_cache() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("INSERT INTO games(id,root,title,aliases,status) VALUES('g1',x'01','Game','[]','local')").unwrap();
        let mut cands = vec![cand("a.pak", 2 << 20, 10, false)];
        let fp1 = fingerprint(&cands);
        assert_eq!(load_cache(&db, "g1", &fp1, "XPRESS8K").unwrap(), None);
        save_cache(
            &db,
            "g1",
            &fp1,
            "XPRESS8K",
            EstimateResult {
                covered: 0,
                potential: 0,
            },
        )
        .unwrap();
        assert_eq!(load_cache(&db, "g1", &fp1, "XPRESS8K").unwrap(), None);
        let expected = EstimateResult {
            covered: 2 << 20,
            potential: 1 << 20,
        };
        save_cache(&db, "g1", &fp1, "XPRESS8K", expected).unwrap();
        assert_eq!(
            load_cache(&db, "g1", &fp1, "XPRESS8K").unwrap(),
            Some(expected)
        );
        assert_eq!(load_cache(&db, "g1", &fp1, "LZX").unwrap(), None);
        cands[0].mtime = 20;
        let fp2 = fingerprint(&cands);
        assert_ne!(fp1, fp2);
        assert_eq!(load_cache(&db, "g1", &fp2, "XPRESS8K").unwrap(), None);
        assert_eq!(
            load_cache_status(&db, "g1", &fp2, "XPRESS8K").unwrap(),
            CacheLookup::Miss
        );
        save_unmeasurable(&db, "g1", &fp2, "XPRESS8K").unwrap();
        assert_eq!(load_cache(&db, "g1", &fp2, "XPRESS8K").unwrap(), None);
        assert_eq!(
            load_cache_status(&db, "g1", &fp2, "XPRESS8K").unwrap(),
            CacheLookup::Unmeasurable
        );
    }

    #[test]
    fn c11_cache_by_game_id() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::store::migrate(&mut db).unwrap();
        let game = crate::catalog::Game {
            id: "12345:0:6789".into(),
            title: "CachedGame".into(),
            path: std::path::PathBuf::from(r"\\?\D:\Games\CachedGame"),
            aliases: vec!["Steam".into()],
            ..Default::default()
        };
        crate::store::save_game(&db, &game, 1).unwrap();
        let cands = vec![cand("data.pak", 4 << 20, 99, false)];
        let fp = fingerprint(&cands);
        let expected = EstimateResult {
            covered: 4 << 20,
            potential: 2 << 20,
        };
        save_cache(&db, &game.id, &fp, "XPRESS8K", expected).unwrap();
        assert_eq!(
            load_cache(&db, &game.id, &fp, "XPRESS8K").unwrap(),
            Some(expected)
        );
        let row_count: i64 = db
            .query_row("SELECT count(*) FROM games", [], |r| r.get(0))
            .unwrap();
        assert_eq!(row_count, 1);
    }
}
