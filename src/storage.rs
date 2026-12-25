#[derive(Debug, Default, Clone, Copy)]
pub struct Box2 {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
#[test]
fn proportional() {
    let v = layout(&[70, 20, 10]);
    assert_eq!(v.len(), 3);
    for (i, b) in v.iter().enumerate() {
        assert!(b.x >= 0. && b.y >= 0. && b.x + b.w <= 1.00001 && b.y + b.h <= 1.00001);
        assert!((b.w * b.h - [0.7, 0.2, 0.1][i]).abs() < 0.00001);
        for c in &v[..i] {
            assert!(c.x + c.w <= b.x || b.x + b.w <= c.x || c.y + c.h <= b.y || b.y + b.h <= c.y)
        }
    }
    assert!(layout(&[]).is_empty());
}
pub fn layout(weights: &[u128]) -> Vec<Box2> {
    fn split(w: &[u128], b: Box2, v: &mut Vec<Box2>) {
        if w.is_empty() {
            return;
        }
        if w.len() == 1 {
            v.push(b);
            return;
        }
        let sum = w.iter().sum::<u128>();
        if sum == 0 {
            return;
        }
        let mut acc = w[0];
        let mut k = 1;
        while k < w.len() - 1 && acc + w[k] / 2 < sum / 2 {
            acc += w[k];
            k += 1
        }
        let r = acc as f32 / sum as f32;
        let (left, right) = if b.w * 2.0 >= b.h {
            let part = b.w * r;
            (
                Box2 { w: part, ..b },
                Box2 {
                    x: b.x + part,
                    w: b.w - part,
                    ..b
                },
            )
        } else {
            let part = b.h * r;
            (
                Box2 { h: part, ..b },
                Box2 {
                    y: b.y + part,
                    h: b.h - part,
                    ..b
                },
            )
        };
        split(&w[..k], left, v);
        split(&w[k..], right, v)
    }
    let mut out = vec![];
    split(
        weights,
        Box2 {
            x: 0.,
            y: 0.,
            w: 1.,
            h: 1.,
        },
        &mut out,
    );
    out
}

#[test]
fn local_capacity() {
    let p = std::env::current_exe().unwrap();
    let (total, free) = capacity(&p.parent().unwrap().to_string_lossy()).unwrap();
    assert!(total > 0 && free <= total);
    assert!(capacity("").is_none())
}

pub fn capacity(path: &str) -> Option<(u64, u64)> {
    capacity_with_quota(path).map(|(total, avail, _)| (total, avail))
}

/// Returns (total_bytes, caller_available_bytes, total_free_bytes) to surface quota limits.
pub fn capacity_with_quota(path: &str) -> Option<(u64, u64, u64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    let path = path.encode_utf16().chain([0]).collect::<Vec<_>>();
    let (mut total, mut avail, mut total_free) = (0, 0, 0);
    let ok = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut avail, &mut total, &mut total_free) };
    (ok != 0 && total > 0 && avail <= total).then_some((total, avail, total_free))
}
