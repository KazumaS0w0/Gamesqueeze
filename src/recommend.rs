#[derive(Clone, Copy, Debug)]
pub struct Measurement {
    pub mode: &'static str,
    pub size: u32,
    pub micros: u64,
}
#[derive(Debug, PartialEq)]
pub enum Advice {
    Unknown,
    Skip,
    Use(&'static str),
}
#[test]
fn best_near_max() {
    let mut v = crate::compact::MODES.map(|mode| Measurement {
        mode,
        size: 1048576,
        micros: 100,
    });
    assert_eq!(choose(&v), Advice::Skip);
    v[1].size = 500000;
    v[2].size = 520000;
    v[2].micros = 70;
    assert_eq!(choose(&v), Advice::Use("XPRESS8K"));
    v[2].size = 521000;
    assert_eq!(choose(&v), Advice::Use("LZX"));
    assert_eq!(choose(&v[..2]), Advice::Unknown);
    v[3].size = 500000;
    assert_eq!(choose(&v), Advice::Use("XPRESS16K"));
}

#[test]
fn choose_with_dynamic_base_bytes() {
    // 4 MiB composite sample: 98% size (2% savings) -> Skip
    let base_4m: u64 = 4 << 20;
    let skip_v = crate::compact::MODES.map(|mode| Measurement {
        mode,
        size: (base_4m * 98 / 100) as u32,
        micros: 500,
    });
    assert_eq!(choose_with_base(&skip_v, base_4m), Advice::Skip);

    // 4 MiB sample: LZX saves 35% (2.6 MiB), 16K saves 33.5% (2.66 MiB, within 2% of best) and faster -> XPRESS16K
    let mut v = crate::compact::MODES.map(|mode| Measurement {
        mode,
        size: (base_4m * 75 / 100) as u32,
        micros: 100,
    });
    v[1].size = (base_4m * 65 / 100) as u32; // LZX: 35% saved
    v[1].micros = 400;
    v[3].size = (base_4m * 665 / 1000) as u32; // 16K: 33.5% saved (1.5pp diff <= 2pp)
    v[3].micros = 120;
    assert_eq!(choose_with_base(&v, base_4m), Advice::Use("XPRESS16K"));

    // 512 KiB sample: LZX beats 16K by 5pp -> LZX
    let base_512k: u64 = 512 << 10;
    let mut v2 = crate::compact::MODES.map(|mode| Measurement {
        mode,
        size: (base_512k * 80 / 100) as u32,
        micros: 100,
    });
    v2[1].size = (base_512k * 60 / 100) as u32; // LZX: 40%
    v2[1].micros = 300;
    v2[3].size = (base_512k * 65 / 100) as u32; // 16K: 35% (5pp diff > 2pp)
    v2[3].micros = 90;
    assert_eq!(choose_with_base(&v2, base_512k), Advice::Use("LZX"));
}

pub fn choose(results: &[Measurement]) -> Advice {
    choose_with_base(results, 1_048_576)
}

pub fn choose_with_base(results: &[Measurement], base_bytes: u64) -> Advice {
    const PRIORITY: [&str; 4] = ["XPRESS4K", "XPRESS8K", "XPRESS16K", "LZX"];
    if base_bytes == 0
        || results.len() != 4
        || PRIORITY.iter().any(|mode| {
            !results
                .iter()
                .any(|r| r.mode == *mode && r.micros > 0 && r.size > 0)
        })
    {
        return Advice::Unknown;
    }
    let best = results.iter().map(|r| r.size).min().unwrap();
    if u64::from(best) * 100 > 97 * base_bytes {
        return Advice::Skip;
    }
    let tol = (base_bytes * 2 / 100).max(1);
    let choice = results
        .iter()
        .filter(|r| u64::from(r.size.saturating_sub(best)) <= tol)
        .min_by_key(|r| (r.micros, PRIORITY.iter().position(|v| r.mode == *v)))
        .unwrap();
    Advice::Use(choice.mode)
}
