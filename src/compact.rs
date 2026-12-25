use crate::recommend::Measurement;
use std::{io, path::Path};
pub const MODES: [&str; 4] = ["XPRESS4K", "LZX", "XPRESS8K", "XPRESS16K"];
pub const ESTIMATE_SAMPLE_BYTES: usize = 256 * 1024;
#[test]
#[ignore = "requires local NTFS"]
fn os_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path().join("Ruang & ü.bin");
    let bytes = vec![42; 8 << 20];
    std::fs::write(&p, &bytes).unwrap();
    for method in MODES {
        assert_eq!(probe(&p).unwrap(), None);
        apply(&p, Some(method)).unwrap();
        assert_eq!(probe(&p).unwrap(), Some(method));
        assert_eq!(std::fs::read(&p).unwrap(), bytes);
        apply(&p, None).unwrap();
        assert_eq!(probe(&p).unwrap(), None);
        assert_eq!(std::fs::read(&p).unwrap(), bytes);
        println!("{method} ok");
    }
}

use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::Storage::FileSystem::*;
fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}
pub(crate) fn probe(p: &Path) -> io::Result<Option<&'static str>> {
    let mut info = [0u32; 64];
    let mut length = std::mem::size_of_val(&info) as u32;
    let (mut ext, mut provider) = (0, 0);
    // The aligned output buffer stays live for the duration of the call.
    let hr = unsafe {
        WofIsExternalFile(
            wide(p).as_ptr(),
            &mut ext,
            &mut provider,
            info.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if hr < 0 {
        return Err(io::Error::other(format!("WOF {hr:x}")));
    }
    if ext == 0 {
        return Ok(None);
    }
    if provider != WOF_PROVIDER_FILE || length < 4 {
        return Err(io::Error::other(format!(
            "provider {provider} {:?}",
            &info[..3]
        )));
    }
    MODES
        .get(info[0] as usize)
        .copied()
        .map(Some)
        .ok_or(io::Error::other("Unknown method"))
}

fn probe_handle(
    handle: windows_sys::Win32::Foundation::HANDLE,
) -> io::Result<Option<&'static str>> {
    use windows_sys::Win32::{
        Foundation::{
            ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_A_REPARSE_POINT,
            ERROR_NOT_SUPPORTED, ERROR_OBJECT_NOT_FOUND, GetLastError,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                FILE_PROVIDER_EXTERNAL_INFO_V1, FSCTL_GET_EXTERNAL_BACKING, WOF_EXTERNAL_INFO,
            },
        },
    };
    #[repr(C)]
    #[derive(Default)]
    struct BackingInfo {
        ext: WOF_EXTERNAL_INFO,
        file: FILE_PROVIDER_EXTERNAL_INFO_V1,
        _extra: [u32; 4],
    }
    let mut out = BackingInfo::default();
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_GET_EXTERNAL_BACKING,
            std::ptr::null(),
            0,
            (&raw mut out).cast(),
            std::mem::size_of::<BackingInfo>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if matches!(
            err,
            ERROR_OBJECT_NOT_FOUND
                | ERROR_NOT_A_REPARSE_POINT
                | ERROR_NOT_SUPPORTED
                | ERROR_INVALID_FUNCTION
                | ERROR_INVALID_PARAMETER
        ) {
            return Ok(None);
        }
        return Err(io::Error::from_raw_os_error(err as i32));
    }
    if returned < 16 {
        return Err(io::Error::other("Truncated WOF backing info"));
    }
    if out.ext.Provider != WOF_PROVIDER_FILE {
        return Err(io::Error::other(format!("provider {}", out.ext.Provider)));
    }
    MODES
        .get(out.file.Algorithm as usize)
        .copied()
        .map(Some)
        .ok_or_else(|| io::Error::other("Unknown method"))
}

fn compressed_size_handle(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u64> {
    let mut info = FILE_COMPRESSION_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileCompressionInfo,
            (&raw mut info).cast(),
            std::mem::size_of::<FILE_COMPRESSION_INFO>() as u32,
        )
    };
    (ok != 0 && info.CompressedFileSize > 0).then_some(info.CompressedFileSize as u64)
}

/// Probe WOF backing and read compressed allocation size using ONE metadata-only
/// `FILE_READ_ATTRIBUTES` handle (no `FILE_READ_DATA`, avoiding AV content scans
/// and cutting per-file kernel opens by 50-67% compared to `probe` + `allocation`).
pub(crate) fn probe_and_alloc(p: &Path) -> io::Result<Option<(&'static str, Option<u64>)>> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    let handle = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(p)?;
    let raw = handle.as_raw_handle();
    match probe_handle(raw) {
        Ok(Some(method)) => {
            let alloc = compressed_size_handle(raw).or_else(|| wof_backing_allocation(p));
            Ok(Some((method, alloc)))
        }
        Ok(None) => Ok(None),
        Err(_) => {
            drop(handle);
            match probe(p)? {
                Some(method) => Ok(Some((method, allocation(p)))),
                None => Ok(None),
            }
        }
    }
}
#[cfg(test)]
pub(crate) fn arguments(p: &Path, method: Option<&str>) -> io::Result<[std::ffi::OsString; 4]> {
    let (a, b) = match method {
        Some(m) if MODES.contains(&m) => ("/C", format!("/EXE:{m}")),
        None => ("/U", "/EXE".to_owned()),
        _ => return Err(io::Error::other("Invalid algorithm")),
    };
    Ok([a.into(), b.into(), "/Q".into(), p.as_os_str().to_owned()])
}

#[cfg(test)]
fn apply(p: &Path, method: Option<&str>) -> io::Result<()> {
    use std::os::windows::{ffi::OsStringExt, process::CommandExt};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 512];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(io::Error::last_os_error());
    }
    let system = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    let args = arguments(p, method)?;
    let out = std::process::Command::new(system.join("compact.exe"))
        .args(args)
        .creation_flags(0x08000000)
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }
    Ok(())
}

#[test]
fn c07_arguments() {
    let p = Path::new(r"D:\Games\Ruang & ü\data.pak");
    for m in MODES {
        let a = arguments(p, Some(m)).unwrap();
        assert_eq!(a[0], "/C");
        assert_eq!(a[1], format!("/EXE:{m}").as_str());
        assert_eq!(a[2], "/Q");
        assert_eq!(a[3], p.as_os_str());
    }
    let u = arguments(p, None).unwrap();
    assert_eq!(u, ["/U", "/EXE", "/Q", r"D:\Games\Ruang & ü\data.pak"]);
    assert!(arguments(p, Some("INVALID")).is_err());
}

#[test]
#[ignore = "requires local NTFS"]
fn os_sample() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("source.bin");
    let bytes = vec![43; 2 << 20];
    std::fs::write(&file, &bytes).unwrap();
    let before = file.metadata().unwrap().modified().unwrap();
    let results = benchmark(&file).unwrap();
    println!("{results:?}");
    assert_eq!(results.len(), 4);
    for Measurement { size, micros, .. } in results {
        assert!(micros > 0);
        assert!((1..1048576).contains(&size));
    }
    assert_eq!(probe(&file).unwrap(), None);
    assert_eq!(file.metadata().unwrap().modified().unwrap(), before);
    assert_eq!(std::fs::read(file).unwrap(), bytes);
}

#[cfg(test)]
pub fn benchmark(src: &Path) -> io::Result<Vec<Measurement>> {
    samples_cancellable(src, &MODES, &std::sync::atomic::AtomicBool::new(false))
}

pub fn benchmark_cancellable(
    src: &Path,
    cancel: &std::sync::atomic::AtomicBool,
) -> io::Result<Vec<Measurement>> {
    samples_cancellable(src, &MODES, cancel)
}

pub fn samples(src: &Path, modes: &[&'static str]) -> io::Result<Vec<Measurement>> {
    samples_cancellable(src, modes, &std::sync::atomic::AtomicBool::new(false))
}

pub fn samples_cancellable(
    src: &Path,
    modes: &[&'static str],
    cancel: &std::sync::atomic::AtomicBool,
) -> io::Result<Vec<Measurement>> {
    let d = scratch_dir()?;
    let res = samples_in_dir(src, modes, cancel, d.path(), true, 1_048_576);
    let _ = d.close();
    res
}

/// Fast scratch estimation using a caller-owned shared TempDir, 256 KiB slice, and
/// single-handle `WofSetFileDataLocation` + `FileCompressionInfo` (no compact.exe spawn,
/// no redundant path-based `probe` or `GetCompressedFileSizeW` opens).
pub fn samples_for_estimate(
    src: &Path,
    modes: &[&'static str],
    cancel: &std::sync::atomic::AtomicBool,
    scratch_root: &Path,
) -> io::Result<Vec<Measurement>> {
    samples_in_dir(
        src,
        modes,
        cancel,
        scratch_root,
        false,
        ESTIMATE_SAMPLE_BYTES,
    )
}

fn samples_in_dir(
    src: &Path,
    modes: &[&'static str],
    cancel: &std::sync::atomic::AtomicBool,
    scratch_root: &Path,
    verify_content: bool,
    sample_bytes: usize,
) -> io::Result<Vec<Measurement>> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    use std::sync::atomic::Ordering;
    if cancel.load(Ordering::Acquire) {
        return Err(io::Error::other("Uji dibatalkan"));
    }
    let min_len = sample_bytes as u64;
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(src)?;
    let m = f.metadata()?;
    if !m.is_file()
        || m.len() < min_len
        || m.file_attributes()
            & (FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_ENCRYPTED
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_SYSTEM
                | FILE_ATTRIBUTE_HIDDEN)
            != 0
    {
        return Err(io::Error::other("Pilih file data biasa minimal 1 MiB"));
    }
    f.seek(SeekFrom::Start((m.len() - min_len) / 2))?;
    let mut data = vec![0; sample_bytes];
    f.read_exact(&mut data)?;
    let mut results = vec![];
    for &mode in modes {
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::other(
                "Uji dibatalkan; salinan sementara dibersihkan",
            ));
        }
        let file = scratch_root.join(format!("{mode}.bin"));
        std::fs::write(&file, &data)?;
        let start = std::time::Instant::now();
        let handle = std::fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&file)?;
        let wof_res = crate::engine::apply_wof_handle(&handle, Some(mode));
        let micros = start.elapsed().as_micros().max(1) as u64;
        let size = match wof_res {
            Ok(()) => {
                if verify_content {
                    drop(handle);
                    let actual = probe(&file)?;
                    if actual != Some(mode) || std::fs::read(&file)? != data {
                        let _ = std::fs::remove_file(&file);
                        return Err(io::Error::other(
                            "Metode atau isi salinan tidak terverifikasi",
                        ));
                    }
                    let measured = unsafe {
                        GetCompressedFileSizeW(wide(&file).as_ptr(), std::ptr::null_mut())
                    };
                    if measured == 0 || measured == u32::MAX {
                        let _ = std::fs::remove_file(&file);
                        return Err(io::Error::other(format!("Ukuran tidak valid: {measured}")));
                    }
                    measured
                } else {
                    let measured = compressed_size_handle(handle.as_raw_handle())
                        .and_then(|v| u32::try_from(v).ok());
                    drop(handle);
                    match measured {
                        Some(v) if v > 0 && v != u32::MAX => v,
                        _ => {
                            let fallback = unsafe {
                                GetCompressedFileSizeW(wide(&file).as_ptr(), std::ptr::null_mut())
                            };
                            if fallback == 0 || fallback == u32::MAX {
                                let _ = std::fs::remove_file(&file);
                                return Err(io::Error::other(format!(
                                    "Ukuran tidak valid: {fallback}"
                                )));
                            }
                            fallback
                        }
                    }
                }
            }
            Err(e) => {
                let is_plain = matches!(probe_handle(handle.as_raw_handle()), Ok(None));
                drop(handle);
                if is_plain {
                    // WOF rejected compression as not beneficial (incompressible asset): 0% savings.
                    sample_bytes as u32
                } else {
                    let _ = std::fs::remove_file(&file);
                    return Err(e);
                }
            }
        };
        let _ = std::fs::remove_file(&file);
        results.push(Measurement { mode, size, micros });
    }
    Ok(results)
}

#[test]
fn j01_cancel_cleanup() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("asset.pak");
    std::fs::write(&p, vec![7u8; 2 << 20]).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(true);
    let err = benchmark_cancellable(&p, &cancel).unwrap_err();
    assert!(err.to_string().contains("dibatalkan"));
}
#[test]
#[ignore = "NTFS"]
fn os_saved() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("level.pak");
    let data = vec![50; 8388608];
    std::fs::write(&p, &data).unwrap();
    apply(&p, Some("LZX")).unwrap();
    let g = crate::catalog::inspect(t.path());
    assert!(g.saved > 0 && g.saved < g.size);
    assert_eq!(std::fs::read(&p).unwrap(), data);
    apply(&p, None).unwrap();
    assert_eq!(crate::catalog::inspect(t.path()).saved, 0);
}

/// Inspect NTFS alternate stream `:WofCompressedData:$DATA` size if present.
pub fn wof_backing_allocation(path: &Path) -> Option<u64> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    let mut data = WIN32_FIND_STREAM_DATA::default();
    let h = unsafe {
        FindFirstStreamW(
            wide(path).as_ptr(),
            FindStreamInfoStandard,
            (&raw mut data).cast(),
            0,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut found = None;
    loop {
        let end = data
            .cStreamName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(data.cStreamName.len());
        let name = String::from_utf16_lossy(&data.cStreamName[..end]);
        if name.eq_ignore_ascii_case(":WofCompressedData:$DATA") && data.StreamSize > 0 {
            found = Some(data.StreamSize as u64);
            break;
        }
        if unsafe { FindNextStreamW(h, (&raw mut data).cast()) } == 0 {
            break;
        }
    }
    unsafe { FindClose(h) };
    found
}

pub fn allocation(path: &Path) -> Option<u64> {
    use windows_sys::Win32::Foundation::{GetLastError, NO_ERROR, SetLastError};
    let mut high = 0;
    unsafe { SetLastError(NO_ERROR) };
    let low = unsafe { GetCompressedFileSizeW(wide(path).as_ptr(), &mut high) };
    if low == u32::MAX && unsafe { GetLastError() } != NO_ERROR {
        return wof_backing_allocation(path);
    }
    let n = (u64::from(high) << 32) | u64::from(low);
    if n > 0 {
        Some(n)
    } else {
        wof_backing_allocation(path)
    }
}

#[test]
fn c06_alloc() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("plain.bin");
    std::fs::write(&p, vec![9u8; 65536]).unwrap();
    let a = allocation(&p).unwrap();
    assert!(a >= 65536);
    assert_eq!(wof_backing_allocation(&p), None);
    assert_eq!(allocation(&t.path().join("missing.bin")), None);
}

pub fn cleanup_stale_scratch() {
    let base = std::env::temp_dir();
    let Ok(entries) = std::fs::read_dir(&base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(s) = name.to_str()
            && s.starts_with("GameSqueeze-scratch-")
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub fn scratch_dir() -> io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix("GameSqueeze-scratch-")
        .tempdir()
}

#[test]
#[ignore = "requires local NTFS"]
fn os_allocation() {
    use std::io::Write;
    let t = scratch_dir().unwrap();
    let p = t.path().join("alloc64m.bin");
    {
        let mut f = std::fs::File::create(&p).unwrap();
        let chunk = vec![0x5Au8; 1 << 20];
        for _ in 0..64 {
            f.write_all(&chunk).unwrap();
        }
        f.sync_all().unwrap();
    }
    let alloc_before = allocation(&p).unwrap();
    let free_before = crate::storage::capacity(&t.path().to_string_lossy())
        .unwrap()
        .1;
    apply(&p, Some("LZX")).unwrap();
    let alloc_after = allocation(&p).unwrap();
    let free_after = crate::storage::capacity(&t.path().to_string_lossy())
        .unwrap()
        .1;
    let alloc_drop = alloc_before.saturating_sub(alloc_after);
    let free_gain = free_after.saturating_sub(free_before);
    assert!(alloc_drop > (32 << 20), "alloc_drop={alloc_drop}");
    assert!(free_gain > 0, "free_gain={free_gain}");
    let diff = alloc_drop.abs_diff(free_gain);
    assert!(
        diff <= (4 << 20),
        "alloc_drop={alloc_drop}, free_gain={free_gain}, diff={diff}"
    );
}
