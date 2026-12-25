#[test]
fn m02_iec() {
    assert_eq!(iec(1536), "1,5 KiB");
    assert_eq!(iec(0), "0 B");
    assert_eq!(iec(1610612736), "1,5 GiB");
}
pub fn iec(n: u128) -> String {
    let mut v = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
        if v < 1024.0 {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{v:.1} {unit}").replace('.', ",")
            };
        }
        v /= 1024.0;
    }
    format!("{n} B")
}
