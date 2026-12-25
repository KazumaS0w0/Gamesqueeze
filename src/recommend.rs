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
pub fn choose(results: &[Measurement]) -> Advice {
    const PRIORITY: [&str; 4] = ["XPRESS4K", "XPRESS8K", "XPRESS16K", "LZX"];
    if results.len() != 4
        || PRIORITY.iter().any(|mode| {
            !results
                .iter()
                .any(|r| r.mode == *mode && r.micros > 0 && r.size > 0)
        })
    {
        return Advice::Unknown;
    }
    let best = results.iter().map(|r| r.size).min().unwrap();
    if u64::from(best) * 100 > 97 * 1048576 {
        return Advice::Skip;
    }
    let choice = results
        .iter()
        .filter(|r| r.size - best <= 1048576 * 2 / 100)
        .min_by_key(|r| (r.micros, PRIORITY.iter().position(|v| r.mode == *v)))
        .unwrap();
    Advice::Use(choice.mode)
}
