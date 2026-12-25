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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveTopology {
    pub disk_key: String,
    pub is_hdd: bool,
}

/// Detect physical disk identity (`IOCTL_STORAGE_GET_DEVICE_NUMBER`) and rotational media
/// seek penalty (`IOCTL_STORAGE_QUERY_PROPERTY`) without administrator privileges (`access = 0`).
pub fn drive_topology(drive: &str) -> DriveTopology {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE},
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY,
                PropertyStandardQuery, STORAGE_DEVICE_NUMBER, STORAGE_PROPERTY_QUERY,
                StorageDeviceSeekPenaltyProperty,
            },
        },
    };
    let clean = drive
        .trim_start_matches(r"\\?\")
        .trim_end_matches('\\')
        .to_ascii_uppercase();
    let fallback = DriveTopology {
        disk_key: clean.clone(),
        is_hdd: false,
    };
    if clean.len() != 2 || !clean.ends_with(':') {
        return fallback;
    }
    let vol_path = format!(r"\\.\{clean}");
    let Ok(handle) = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&vol_path)
    else {
        return fallback;
    };
    let raw = handle.as_raw_handle();

    let mut is_hdd = false;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    #[repr(C)]
    #[derive(Default)]
    struct SeekPenaltyOut {
        version: u32,
        size: u32,
        incurs_seek_penalty: u8,
        _pad: [u8; 3],
    }
    let mut sp = SeekPenaltyOut::default();
    let mut returned = 0u32;
    let ok_sp = unsafe {
        DeviceIoControl(
            raw,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            (&raw mut sp).cast(),
            std::mem::size_of::<SeekPenaltyOut>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok_sp != 0 && returned >= 9 {
        is_hdd = sp.incurs_seek_penalty != 0;
    }

    let mut dev = STORAGE_DEVICE_NUMBER {
        DeviceType: 0,
        DeviceNumber: 0,
        PartitionNumber: 0,
    };
    let mut dev_ret = 0u32;
    let ok_dev = unsafe {
        DeviceIoControl(
            raw,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            std::ptr::null(),
            0,
            (&raw mut dev).cast(),
            std::mem::size_of::<STORAGE_DEVICE_NUMBER>() as u32,
            &mut dev_ret,
            std::ptr::null_mut(),
        )
    };
    let disk_key = if ok_dev != 0 && dev_ret >= 8 {
        format!("disk:{}:{}", dev.DeviceType, dev.DeviceNumber)
    } else {
        clean
    };
    DriveTopology { disk_key, is_hdd }
}

#[test]
fn local_topology() {
    let exe = std::env::current_exe().unwrap();
    let drive = exe
        .components()
        .next()
        .unwrap()
        .as_os_str()
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_owned();
    let topo = drive_topology(&drive);
    assert!(!topo.disk_key.is_empty());
    assert_eq!(drive_topology("").disk_key, "");
}
