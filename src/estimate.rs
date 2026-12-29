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

pub const MIN_SAMPLE_BYTES: u64 = crate::compact::ESTIMATE_SAMPLE_BYTES as u64;
const MIN_EFFECTIVE_SAVINGS_RATIO: f64 = 0.015;

pub fn has_sampleable_candidate(candidates: &[Candidate]) -> bool {
    candidates
        .iter()
        .any(|c| !c.wof && c.logical >= MIN_SAMPLE_BYTES)
}

/// Deterministic byte-proportional stratified selection (Hamilton / largest-remainder allocation)
/// of up to `limit` non-WOF candidates >= 256 KiB. Dominant (extension, size_class) groups receive
/// proportionally more samples, while groups representing >= 5% of total bytes receive a floor slot.
pub fn select_samples(candidates: &[Candidate], limit: usize) -> Vec<Candidate> {
    if limit == 0 {
        return Vec::new();
    }
    let mut groups: BTreeMap<GroupKey, Vec<&Candidate>> = BTreeMap::new();
    let mut total_bytes: u128 = 0;
    for c in candidates {
        if !c.wof && c.logical >= MIN_SAMPLE_BYTES {
            total_bytes += u128::from(c.logical);
            groups.entry(c.group()).or_default().push(c);
        }
    }
    if groups.is_empty() || total_bytes == 0 {
        return Vec::new();
    }
    for list in groups.values_mut() {
        list.sort_by(|a, b| b.logical.cmp(&a.logical).then_with(|| a.rel.cmp(&b.rel)));
    }
    let mut group_info: Vec<(GroupKey, u128, usize)> = groups
        .iter()
        .map(|(k, v)| {
            let bytes: u128 = v.iter().map(|c| u128::from(c.logical)).sum();
            (k.clone(), bytes, v.len())
        })
        .collect();
    group_info.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let total_avail: usize = group_info.iter().map(|g| g.2).sum();
    let target = limit.min(total_avail);
    let mut alloc = vec![0usize; group_info.len()];
    let mut remainders = vec![0.0f64; group_info.len()];
    let mut used = 0usize;

    // Pass 1: Guarantee 1 slot for major groups (>= 5% of total bytes) in descending byte order
    for (i, (_, bytes, cap)) in group_info.iter().enumerate() {
        if used < target && *cap > 0 && (*bytes * 20 >= total_bytes || i == 0) {
            alloc[i] = 1;
            used += 1;
        }
    }

    // Pass 2: Distribute remaining slots proportionally by byte share (largest remainder)
    let rem_budget = target.saturating_sub(used);
    if rem_budget > 0 {
        let mut eligible_bytes: u128 = 0;
        for (i, (_, bytes, cap)) in group_info.iter().enumerate() {
            if alloc[i] < *cap {
                eligible_bytes += *bytes;
            }
        }
        if eligible_bytes > 0 {
            let mut extra_used = 0usize;
            for (i, (_, bytes, cap)) in group_info.iter().enumerate() {
                if alloc[i] >= *cap {
                    continue;
                }
                let exact = (rem_budget as f64) * (*bytes as f64 / eligible_bytes as f64);
                let floor_add = (exact.floor() as usize).min(*cap - alloc[i]);
                alloc[i] += floor_add;
                extra_used += floor_add;
                if alloc[i] < *cap {
                    remainders[i] = exact - (floor_add as f64);
                }
            }
            let mut left = rem_budget.saturating_sub(extra_used);
            while left > 0 {
                let best = (0..group_info.len())
                    .filter(|&i| alloc[i] < group_info[i].2)
                    .max_by(|&a, &b| {
                        remainders[a]
                            .partial_cmp(&remainders[b])
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| group_info[a].1.cmp(&group_info[b].1))
                            .then_with(|| group_info[b].0.cmp(&group_info[a].0))
                    });
                let Some(idx) = best else { break };
                alloc[idx] += 1;
                remainders[idx] = -1.0;
                left -= 1;
            }
        }
    }

    // Pick spread representatives within each group (always include largest file at index 0)
    let mut chosen = Vec::with_capacity(target);
    for (i, (key, _, _)) in group_info.iter().enumerate() {
        let k = alloc[i];
        if k == 0 {
            continue;
        }
        let list = &groups[key];
        let n = list.len();
        if k >= n {
            chosen.extend(list.iter().map(|candidate| (**candidate).clone()));
        } else if k == 1 {
            chosen.push((*list[0]).clone());
        } else {
            chosen.push((*list[0]).clone());
            // Spread remaining k-1 picks across indices 1..n deterministically
            let mut last_idx = 0usize;
            for step in 1..k {
                let mut idx = (step * (n - 1)) / (k - 1);
                if idx <= last_idx {
                    idx = (last_idx + 1).min(n - 1);
                }
                chosen.push((*list[idx]).clone());
                last_idx = idx;
            }
        }
    }
    chosen
}

#[derive(Clone, Debug)]
pub struct SampleOutcome {
    pub rel: String,
    pub group: GroupKey,
    pub logical: u64,
    pub before: u64,
    pub after: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EstimateResult {
    pub potential: u128,
    pub covered: u128,
}

/// Hybrid Exact-Sampled + Size-Weighted Group + Same-Extension Fallback extrapolation.
/// - Sampled files apply their exact measured ratio directly to their full size.
/// - Unsampled files in a sampled (ext, size_class) group inherit the size-weighted group ratio.
/// - Unsampled smaller size classes of an already-sampled extension inherit the extension's size-weighted ratio.
/// - Ratios below 1.5% are treated as 0 (Windows NTFS WOF rejects marginal savings).
pub fn extrapolate(population: &[Candidate], outcomes: &[SampleOutcome]) -> EstimateResult {
    let mut exact_by_rel: BTreeMap<&str, f64> = BTreeMap::new();
    let mut group_acc: BTreeMap<GroupKey, (f64, f64)> = BTreeMap::new();
    let mut ext_acc: BTreeMap<String, (f64, f64)> = BTreeMap::new();

    for o in outcomes {
        if o.before == 0 {
            continue;
        }
        let saved = o.before.saturating_sub(o.after);
        let raw_ratio = (saved as f64 / o.before as f64).clamp(0.0, 1.0);
        let ratio = if raw_ratio < MIN_EFFECTIVE_SAVINGS_RATIO {
            0.0
        } else {
            raw_ratio
        };
        let weight = u128::from(o.logical.max(o.before)) as f64;
        if !o.rel.is_empty() {
            exact_by_rel.insert(o.rel.as_str(), ratio);
        }
        let g = group_acc.entry(o.group.clone()).or_default();
        g.0 += weight;
        g.1 += weight * ratio;
        if !o.group.0.is_empty() {
            let e = ext_acc.entry(o.group.0.clone()).or_default();
            e.0 += weight;
            e.1 += weight * ratio;
        }
    }

    let group_ratio: BTreeMap<GroupKey, f64> = group_acc
        .into_iter()
        .filter(|(_, (w, _))| *w > 0.0)
        .map(|(k, (w, sw))| (k, (sw / w).clamp(0.0, 1.0)))
        .collect();
    let ext_ratio: BTreeMap<String, f64> = ext_acc
        .into_iter()
        .filter(|(_, (w, _))| *w > 0.0)
        .map(|(k, (w, sw))| (k, (sw / w).clamp(0.0, 1.0)))
        .collect();

    let mut potential_f = 0.0f64;
    let mut covered = 0u128;
    for c in population {
        if c.wof || c.logical == 0 {
            continue;
        }
        let ratio = if let Some(&r) = exact_by_rel.get(c.rel.as_str()) {
            Some(r)
        } else {
            let grp = c.group();
            group_ratio.get(&grp).copied().or_else(|| {
                (!grp.0.is_empty())
                    .then(|| ext_ratio.get(&grp.0).copied())
                    .flatten()
            })
        };
        if let Some(r) = ratio {
            covered += u128::from(c.logical);
            potential_f += (c.logical as f64) * r;
        }
    }
    EstimateResult {
        potential: potential_f.floor().max(0.0) as u128,
        covered,
    }
}

/// Deterministic fingerprint of eligible candidate set for cache invalidation (v2 multi-offset estimator).
pub fn fingerprint(candidates: &[Candidate]) -> String {
    let mut items: Vec<_> = candidates
        .iter()
        .filter(|c| !c.wof)
        .map(|c| (&c.rel, c.logical, c.mtime))
        .collect();
    items.sort_unstable();
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in b"v2:" {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    for (rel, len, mtime) in items {
        for b in rel
            .as_bytes()
            .iter()
            .copied()
            .chain(std::iter::once(0u8))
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
    let mut outcomes = Vec::with_capacity(picks.len());
    for pick in picks {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let full = root.join(&pick.rel);
        if let Ok((before, after)) =
            crate::compact::measure_estimate_sample(&full, method, cancel, scratch_root)
        {
            outcomes.push(SampleOutcome {
                group: pick.group(),
                rel: pick.rel,
                logical: pick.logical,
                before,
                after,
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
                rel: "a.pak".into(),
                group: ("pak".into(), SizeClass::Small),
                logical: 1000,
                before: 100,
                after: 60,
            },
            SampleOutcome {
                rel: "b.ucas".into(),
                group: ("ucas".into(), SizeClass::Small),
                logical: 9000,
                before: 100,
                after: 100,
            },
        ];
        let res = extrapolate(&pop, &outcomes);
        assert_eq!(res.potential, 400);
        assert_eq!(res.covered, 10000);
    }

    #[test]
    fn v2_byte_proportional_and_size_weighted_accuracy() {
        // Dominant group: 6 large .pak files (40 GiB total); tiny noise group: 6 .dll files (6 MiB total)
        let mut pop = Vec::new();
        for i in 0..6 {
            pop.push(cand(
                &format!("pak/main_{i}.pak"),
                (5 + i as u64) << 30,
                1,
                false,
            ));
        }
        for i in 0..6 {
            pop.push(cand(&format!("bin/lib_{i}.dll"), 1 << 20, 1, false));
        }
        // Small .pak file in a different size class (should inherit .pak extension ratio)
        pop.push(cand("pak/tiny_patch.pak", 4 << 20, 1, false));

        let picks = select_samples(&pop, 6);
        assert_eq!(picks.len(), 6);
        // Dominant .pak Large group gets all 6 slots (tiny 0.01% .dll does not steal precious slots!)
        assert!(picks.iter().all(|c| c.rel.ends_with(".pak")));

        // Size-weighted extrapolation: 40 GiB file saves 40%, 300 MiB outlier saves 0%
        let pop2 = vec![
            cand("big.pak", 40_000, 1, false),
            cand("small_outlier.pak", 300, 1, false),
            cand("unsampled.pak", 10_000, 1, false),
            cand("marginal.bin", 10_000, 1, false),
        ];
        let outcomes2 = vec![
            SampleOutcome {
                rel: "big.pak".into(),
                group: ("pak".into(), SizeClass::Small),
                logical: 40_000,
                before: 1000,
                after: 600, // 40%
            },
            SampleOutcome {
                rel: "small_outlier.pak".into(),
                group: ("pak".into(), SizeClass::Small),
                logical: 300,
                before: 1000,
                after: 1000, // 0%
            },
            SampleOutcome {
                rel: "marginal.bin".into(),
                group: ("bin".into(), SizeClass::Small),
                logical: 10_000,
                before: 1000,
                after: 990, // 1.0% < 1.5% WOF floor -> 0
            },
        ];
        let res2 = extrapolate(&pop2, &outcomes2);
        // big.pak: exact 16_000; small_outlier: exact 0; unsampled.pak: ~39.7% * 10_000 = 3_970; marginal.bin: 0
        assert!(
            res2.potential >= 19_900 && res2.potential <= 20_000,
            "got {}",
            res2.potential
        );
        assert_eq!(res2.covered, 60_300);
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
