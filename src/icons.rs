use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub const NORMALIZED_ICON_SIZE: u32 = 72;
pub const NORMALIZED_ICON_RADIUS: u32 = 16;

#[derive(Clone, Debug)]
pub enum RawIcon {
    File(PathBuf),
    Rgba {
        width: u32,
        height: u32,
        data: Vec<u8>,
    },
}

const SKIP_EXE_TOKENS: [&str; 22] = [
    "unins",
    "uninstall",
    "crash",
    "reporter",
    "redist",
    "vcredist",
    "dxsetup",
    "directx",
    "easyanticheat",
    "battleye",
    "beservice",
    "updater",
    "update",
    "setup",
    "install",
    "prereq",
    "unitycrashhandler",
    "ue4prereq",
    "ueprereq",
    "vc_redist",
    "dotnet",
    "cefprocess",
];

pub fn is_helper_exe(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SKIP_EXE_TOKENS.iter().any(|tok| lower.contains(tok))
}

/// Score candidate `.exe` files discovered during catalog walk (0 extra syscalls)
/// so helper binaries (crash handlers, uninstallers, anti-cheat) are skipped in favor
/// of the main game executable.
pub fn score_exe_candidate(rel: &Path, size: u64) -> i64 {
    let Some(name) = rel.file_name().and_then(|n| n.to_str()) else {
        return i64::MIN;
    };
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".exe") {
        return i64::MIN;
    }
    if is_helper_exe(&lower) {
        return -10_000;
    }
    let depth = rel.components().count() as i64;
    let mut score: i64 = 1000 - depth * 120;
    if lower.contains("win64-shipping") || lower.contains("shipping") {
        score += 450;
    }
    if lower.contains("launcher") {
        score -= 220;
    }
    let mb = (size / (1024 * 1024)).min(500) as i64;
    score + mb * 8 + if size >= 256 * 1024 { 120 } else { 0 }
}

pub fn pick_best_exe(candidates: &[(PathBuf, PathBuf, u64)]) -> Option<PathBuf> {
    candidates
        .iter()
        .map(|(full, rel, sz)| (score_exe_candidate(rel, *sz), full))
        .filter(|(s, _)| *s > 0)
        .max_by_key(|(s, _)| *s)
        .map(|(_, p)| p.clone())
}

pub fn monogram(title: &str) -> (String, i32) {
    let words: Vec<char> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|w| w.chars().next())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let label = if words.len() >= 2 {
        format!("{}{}", words[0], words[1])
    } else {
        title
            .chars()
            .filter(|c| c.is_alphanumeric())
            .take(2)
            .map(|c| c.to_ascii_uppercase())
            .collect::<String>()
    };
    let hash: u32 = title.bytes().fold(2166136261u32, |acc, b| {
        acc.wrapping_mul(16777619) ^ u32::from(b)
    });
    let tone = (hash % 6) as i32;
    (if label.is_empty() { "GS".into() } else { label }, tone)
}

fn read_up_to(f: &mut File, buf: &mut [u8]) -> Option<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        match f.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    Some(total)
}

struct StackReader<'a> {
    f: &'a mut File,
    buf: &'a mut [u8; 1024],
    pos: usize,
    len: usize,
}

impl StackReader<'_> {
    fn next_byte(&mut self) -> Option<u8> {
        if self.pos >= self.len {
            let got = loop {
                match self.f.read(self.buf) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => return None,
                }
            };
            if got == 0 {
                return None;
            }
            self.pos = 0;
            self.len = got;
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Some(b)
    }

    fn read_u16_be(&mut self) -> Option<u16> {
        let hi = self.next_byte()?;
        let lo = self.next_byte()?;
        Some(u16::from_be_bytes([hi, lo]))
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        let avail = self.len - self.pos;
        if n <= avail {
            self.pos += n;
            return Some(());
        }
        let rem = i64::try_from(n - avail).ok()?;
        self.f.seek(SeekFrom::Current(rem)).ok()?;
        self.pos = 0;
        self.len = 0;
        Some(())
    }
}

/// Zero-dependency, zero-heap-allocation header sniffer for PNG, JPEG, ICO, and BMP dimensions.
pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut f = File::open(path).ok()?;
    let mut buf = [0u8; 1024];
    let n = read_up_to(&mut f, &mut buf)?;
    if n < 12 {
        return None;
    }

    // PNG: 8-byte signature + IHDR chunk (width at 16..20, height at 20..24)
    if n >= 24 && &buf[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]);
        let h = u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }

    // ICO: 00 00 01 00 + image count (pick largest entry)
    if n >= 22 && buf[0] == 0 && buf[1] == 0 && buf[2] == 1 && buf[3] == 0 {
        let count = u16::from_le_bytes([buf[4], buf[5]]) as usize;
        let mut best: Option<(u32, u32)> = None;
        for i in 0..count.min(64) {
            let off = 6 + i * 16;
            if off + 4 > n {
                break;
            }
            let w = if buf[off] == 0 {
                256
            } else {
                u32::from(buf[off])
            };
            let h = if buf[off + 1] == 0 {
                256
            } else {
                u32::from(buf[off + 1])
            };
            if best.is_none_or(|(bw, bh)| w.min(h) > bw.min(bh)) {
                best = Some((w, h));
            }
        }
        return best;
    }

    // BMP: 'BM' + BITMAPINFOHEADER
    if n >= 26 && &buf[0..2] == b"BM" {
        let w = i32::from_le_bytes([buf[18], buf[19], buf[20], buf[21]]).unsigned_abs();
        let h = i32::from_le_bytes([buf[22], buf[23], buf[24], buf[25]]).unsigned_abs();
        return (w > 0 && h > 0).then_some((w, h));
    }

    // JPEG: FF D8 ... stream through segments (skipping large APP1/EXIF/ICC blocks > 64 KiB) until SOF
    if buf[0] == 0xFF && buf[1] == 0xD8 {
        let mut r = StackReader {
            f: &mut f,
            buf: &mut buf,
            pos: 2,
            len: n,
        };
        let mut scanned_segments = 0u32;
        while scanned_segments < 512 {
            let mut b = r.next_byte()?;
            let mut non_ff = 0usize;
            while b != 0xFF {
                non_ff += 1;
                if non_ff > 65_536 {
                    return None;
                }
                b = r.next_byte()?;
            }
            while b == 0xFF {
                b = r.next_byte()?;
            }
            let marker = b;
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if marker == 0x00 || matches!(marker, 0x01 | 0xD0..=0xD7) {
                continue;
            }
            scanned_segments += 1;
            let seg_len = usize::from(r.read_u16_be()?);
            if seg_len < 2 {
                break;
            }
            if matches!(
                marker,
                0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
            ) {
                if seg_len < 7 {
                    break;
                }
                let _precision = r.next_byte()?;
                let h = u32::from(r.read_u16_be()?);
                let w = u32::from(r.read_u16_be()?);
                return (w > 0 && h > 0).then_some((w, h));
            }
            r.skip(seg_len - 2)?;
        }
    }
    None
}

fn is_rejected_steam_asset_name(lower: &str) -> bool {
    lower.contains("header")
        || lower.contains("capsule")
        || lower.contains("hero")
        || lower.contains("library_")
        || lower.contains("logo")
        || lower.contains("background")
        || lower.contains("banner")
        || lower.contains("screenshot")
}

fn square_icon_side(path: &Path) -> Option<u32> {
    let (w, h) = image_dimensions(path)?;
    if w < 32 || h < 32 {
        return None;
    }
    // Reject non-square banners/wordmarks (aspect ratio must stay within 0.85..=1.18)
    if u64::from(w) * 100 < u64::from(h) * 85 || u64::from(h) * 100 < u64::from(w) * 85 {
        return None;
    }
    Some(w.min(h))
}

fn find_steam_icon_scored(steam_root: &Path, app_id: &str) -> Option<(PathBuf, u32)> {
    if app_id.is_empty() || !app_id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let cache = steam_root.join("appcache").join("librarycache");
    let mut best: Option<(u32, u8, PathBuf)> = None;

    for ext in ["png", "jpg", "ico"] {
        let direct = cache.join(format!("{app_id}_icon.{ext}"));
        if direct.is_file()
            && let Some(side) = square_icon_side(&direct)
            && best.as_ref().is_none_or(|(s, r, _)| (side, 2u8) > (*s, *r))
        {
            best = Some((side, 2, direct));
        }
    }

    // Newer Steam clients store icons inside librarycache/<app_id>/<sha1>.jpg
    let subdir = cache.join(app_id);
    if let Ok(rd) = std::fs::read_dir(&subdir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let ok_ext = name.ends_with(".png") || name.ends_with(".jpg") || name.ends_with(".ico");
            if !ok_ext || is_rejected_steam_asset_name(&name) {
                continue;
            }
            let Some(side) = square_icon_side(&p) else {
                continue;
            };
            let rank = if name.contains("icon") { 2u8 } else { 1u8 };
            if best
                .as_ref()
                .is_none_or(|(s, r, _)| (side, rank) > (*s, *r))
            {
                best = Some((side, rank, p));
            }
        }
    }

    best.map(|(side, _, p)| (p, side))
}

/// Look up cached Steam local square game icon on disk (100% offline, rejects wide banners/logos).
#[cfg(test)]
pub fn find_steam_icon(steam_root: &Path, app_id: &str) -> Option<PathBuf> {
    find_steam_icon_scored(steam_root, app_id).map(|(p, _)| p)
}

/// Bilinear premultiplied-alpha sampler at floating-point pixel coordinates `(fx, fy)`.
fn sample_premul_bilinear(src: &[u8], w: u32, h: u32, fx: f32, fy: f32) -> [f32; 4] {
    if fx < -0.5 || fy < -0.5 || fx > w as f32 - 0.5 || fy > h as f32 - 0.5 {
        return [0.0; 4];
    }
    let cx = fx.clamp(0.0, (w - 1) as f32);
    let cy = fy.clamp(0.0, (h - 1) as f32);
    let x0 = cx.floor() as u32;
    let y0 = cy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = cx - x0 as f32;
    let ty = cy - y0 as f32;

    let fetch = |x: u32, y: u32| -> [f32; 4] {
        let idx = ((y * w + x) * 4) as usize;
        let a = f32::from(src[idx + 3]) / 255.0;
        [
            f32::from(src[idx]) * a,
            f32::from(src[idx + 1]) * a,
            f32::from(src[idx + 2]) * a,
            a,
        ]
    };

    let c00 = fetch(x0, y0);
    let c10 = fetch(x1, y0);
    let c01 = fetch(x0, y1);
    let c11 = fetch(x1, y1);

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    [
        c00[0] * w00 + c10[0] * w10 + c01[0] * w01 + c11[0] * w11,
        c00[1] * w00 + c10[1] * w10 + c01[1] * w01 + c11[1] * w11,
        c00[2] * w00 + c10[2] * w10 + c01[2] * w01 + c11[2] * w11,
        c00[3] * w00 + c10[3] * w10 + c01[3] * w01 + c11[3] * w11,
    ]
}

fn rounded_rect_coverage(x: u32, y: u32, size: u32, radius: u32) -> f32 {
    if radius == 0 {
        return 1.0;
    }
    let half = size as f32 * 0.5;
    let r = (radius as f32).min(half);
    let px = (x as f32 + 0.5 - half).abs();
    let py = (y as f32 + 0.5 - half).abs();
    let bx = half - r;
    let by = half - r;
    let qx = px - bx;
    let qy = py - by;
    let out_dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let in_dist = qx.max(qy).min(0.0);
    let sd = out_dist + in_dist - r;
    (0.5 - sd).clamp(0.0, 1.0)
}

/// Normalize ANY RGBA bitmap into a crisp `out_size x out_size` RGBA icon:
/// - Transparent silhouettes (most Windows `.exe` / `.ico` emblems): trims excess transparent
///   margins, preserves aspect ratio, optically centers with 10% safe inner padding.
/// - Full-bleed opaque icons (Steam square icons / solid tiles): exact 1:1 center-crop,
///   bilinear scale to fill, and bakes an anti-aliased rounded-rect alpha mask directly into RGBA.
pub fn normalize_rgba_icon(src: &[u8], w: u32, h: u32, out_size: u32, radius: u32) -> Vec<u8> {
    let out_len = (out_size as usize) * (out_size as usize) * 4;
    if w == 0 || h == 0 || out_size == 0 || src.len() < (w as usize) * (h as usize) * 4 {
        return vec![0u8; out_len];
    }

    // Classify source as transparent silhouette vs full-bleed opaque tile by sampling perimeter
    let mut border_total = 0u32;
    let mut border_trans = 0u32;
    for x in 0..w {
        for y in [0, h - 1] {
            border_total += 1;
            if src[((y * w + x) * 4 + 3) as usize] < 180 {
                border_trans += 1;
            }
        }
    }
    for y in 1..h.saturating_sub(1) {
        for x in [0, w - 1] {
            border_total += 1;
            if src[((y * w + x) * 4 + 3) as usize] < 180 {
                border_trans += 1;
            }
        }
    }
    let is_silhouette = border_total > 0 && border_trans * 100 >= border_total * 15;

    let mut out = vec![0u8; out_len];

    if is_silhouette {
        let mut min_x = w;
        let mut min_y = h;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        for y in 0..h {
            for x in 0..w {
                if src[((y * w + x) * 4 + 3) as usize] > 16 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        if min_x > max_x || min_y > max_y {
            return out;
        }
        let cw = (max_x - min_x + 1) as f32;
        let ch = (max_y - min_y + 1) as f32;
        let pad = (out_size as f32 * 0.10).round();
        let avail = (out_size as f32 - 2.0 * pad).max(1.0);
        let scale = (avail / cw).min(avail / ch);
        let dw = cw * scale;
        let dh = ch * scale;
        let ox = (out_size as f32 - dw) * 0.5;
        let oy = (out_size as f32 - dh) * 0.5;

        for dy in 0..out_size {
            for dx in 0..out_size {
                let fx = min_x as f32 + ((dx as f32 + 0.5) - ox) / scale - 0.5;
                let fy = min_y as f32 + ((dy as f32 + 0.5) - oy) / scale - 0.5;
                if fx < min_x as f32 - 0.5
                    || fx > max_x as f32 + 0.5
                    || fy < min_y as f32 - 0.5
                    || fy > max_y as f32 + 0.5
                {
                    continue;
                }
                let p = sample_premul_bilinear(src, w, h, fx, fy);
                let cov = rounded_rect_coverage(dx, dy, out_size, radius);
                let a = (p[3] * cov).clamp(0.0, 1.0);
                if a <= 0.002 {
                    continue;
                }
                let inv_a = if p[3] > 0.002 { 1.0 / p[3] } else { 0.0 };
                let idx = ((dy * out_size + dx) * 4) as usize;
                out[idx] = (p[0] * inv_a).clamp(0.0, 255.0).round() as u8;
                out[idx + 1] = (p[1] * inv_a).clamp(0.0, 255.0).round() as u8;
                out[idx + 2] = (p[2] * inv_a).clamp(0.0, 255.0).round() as u8;
                out[idx + 3] = (a * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
    } else {
        // Full-bleed opaque tile: 1:1 center-crop + bilinear scale + anti-aliased rounded corners
        let side = w.min(h) as f32;
        let sx0 = (w as f32 - side) * 0.5;
        let sy0 = (h as f32 - side) * 0.5;
        let scale = side / out_size as f32;

        for dy in 0..out_size {
            for dx in 0..out_size {
                let cov = rounded_rect_coverage(dx, dy, out_size, radius);
                if cov <= 0.002 {
                    continue;
                }
                let fx = sx0 + (dx as f32 + 0.5) * scale - 0.5;
                let fy = sy0 + (dy as f32 + 0.5) * scale - 0.5;
                let p = sample_premul_bilinear(src, w, h, fx, fy);
                let a = (p[3] * cov).clamp(0.0, 1.0);
                let inv_a = if p[3] > 0.002 { 1.0 / p[3] } else { 0.0 };
                let idx = ((dy * out_size + dx) * 4) as usize;
                out[idx] = (p[0] * inv_a).clamp(0.0, 255.0).round() as u8;
                out[idx + 1] = (p[1] * inv_a).clamp(0.0, 255.0).round() as u8;
                out[idx + 2] = (p[2] * inv_a).clamp(0.0, 255.0).round() as u8;
                out[idx + 3] = (a * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
    }

    out
}

/// Extract a crisp high-res (64x64 / 48x48 -> normalized 72x72) RGBA bitmap from a Windows `.exe`
/// or `.ico` file via `PrivateExtractIconsW` (fallback `ExtractIconExW`) with guaranteed GDI cleanup.
pub fn extract_exe_icon_rgba(path: &Path) -> Option<RawIcon> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
            DeleteDC, DeleteObject, GetDIBits, GetObjectW,
        },
        UI::{
            Shell::ExtractIconExW,
            WindowsAndMessaging::{
                DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW,
            },
        },
    };
    if !path.is_file() {
        return None;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut hicon: HICON = std::ptr::null_mut();
    for want in [64i32, 48i32] {
        let mut icon_id = 0u32;
        let got = unsafe {
            PrivateExtractIconsW(wide.as_ptr(), 0, want, want, &mut hicon, &mut icon_id, 1, 0)
        };
        if got != 0 && got != u32::MAX && !hicon.is_null() {
            break;
        }
        hicon = std::ptr::null_mut();
    }
    if hicon.is_null() {
        let extracted =
            unsafe { ExtractIconExW(wide.as_ptr(), 0, &mut hicon, std::ptr::null_mut(), 1) };
        if extracted == 0 || hicon.is_null() {
            return None;
        }
    }

    struct IconGuard(HICON);
    impl Drop for IconGuard {
        fn drop(&mut self) {
            unsafe {
                DestroyIcon(self.0);
            }
        }
    }
    let _icon_guard = IconGuard(hicon);

    let mut ii = ICONINFO::default();
    if unsafe { GetIconInfo(hicon, &mut ii) } == 0 {
        return None;
    }
    struct BitmapGuard(
        windows_sys::Win32::Graphics::Gdi::HBITMAP,
        windows_sys::Win32::Graphics::Gdi::HBITMAP,
    );
    impl Drop for BitmapGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.0.is_null() {
                    DeleteObject(self.0);
                }
                if !self.1.is_null() {
                    DeleteObject(self.1);
                }
            }
        }
    }
    let _bmp_guard = BitmapGuard(ii.hbmColor, ii.hbmMask);

    let target_bmp = if !ii.hbmColor.is_null() {
        ii.hbmColor
    } else {
        return None;
    };

    let mut bm = BITMAP::default();
    if unsafe {
        GetObjectW(
            target_bmp,
            std::mem::size_of::<BITMAP>() as i32,
            (&raw mut bm).cast(),
        )
    } == 0
    {
        return None;
    }
    let w = u32::try_from(bm.bmWidth)
        .ok()
        .filter(|&v| v > 0 && v <= 512)?;
    let h = u32::try_from(bm.bmHeight.abs())
        .ok()
        .filter(|&v| v > 0 && v <= 512)?;

    let hdc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
    if hdc.is_null() {
        return None;
    }
    struct DcGuard(windows_sys::Win32::Graphics::Gdi::HDC);
    impl Drop for DcGuard {
        fn drop(&mut self) {
            unsafe {
                DeleteDC(self.0);
            }
        }
    }
    let _dc_guard = DcGuard(hdc);

    let make_bmi = || BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bi = make_bmi();

    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    let lines = unsafe {
        GetDIBits(
            hdc,
            target_bmp,
            0,
            h,
            bgra.as_mut_ptr().cast(),
            &mut bi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return None;
    }

    let has_alpha = bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
    if !has_alpha {
        let mut applied_mask = false;
        if !ii.hbmMask.is_null() {
            let mut mask_bgra = vec![0u8; (w as usize) * (h as usize) * 4];
            let mut mbi = make_bmi();
            let mlines = unsafe {
                GetDIBits(
                    hdc,
                    ii.hbmMask,
                    0,
                    h,
                    mask_bgra.as_mut_ptr().cast(),
                    &mut mbi,
                    DIB_RGB_COLORS,
                )
            };
            if mlines > 0 {
                for (px, mpx) in bgra
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(mask_bgra.as_chunks::<4>().0)
                {
                    px[3] = if mpx[0] == 0 { 255 } else { 0 };
                }
                applied_mask = true;
            }
        }
        if !applied_mask {
            for px in bgra.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
    }

    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }

    let norm = normalize_rgba_icon(&bgra, w, h, NORMALIZED_ICON_SIZE, NORMALIZED_ICON_RADIUS);
    Some(RawIcon::Rgba {
        width: NORMALIZED_ICON_SIZE,
        height: NORMALIZED_ICON_SIZE,
        data: norm,
    })
}

/// Fast shallow `.exe` finder (top-level + common binary subdirs up to depth 2, capped entries)
/// used only as fallback when cached metadata has neither `launch_exe` nor `walk_exe` yet
/// (e.g. first startup right after upgrading from DB v4 before initial scan completes).
pub fn find_shallow_exe(game_root: &Path) -> Option<PathBuf> {
    const COMMON_SUBDIRS: [&str; 9] = [
        "bin", "binaries", "win64", "win32", "x64", "x86", "x86_64", "game", "shipping",
    ];
    let mut candidates: Vec<(PathBuf, PathBuf, u64)> = Vec::new();
    let mut queue: Vec<(PathBuf, PathBuf, usize)> = vec![(game_root.to_owned(), PathBuf::new(), 0)];
    while let Some((dir, rel_dir, depth)) = queue.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten().take(4096) {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let path = entry.path();
            let rel = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                rel_dir.join(&name)
            };
            if ft.is_file() {
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                {
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    candidates.push((path, rel, size));
                }
            } else if ft.is_dir() && depth < 2 {
                let low = name.to_string_lossy().to_ascii_lowercase();
                if COMMON_SUBDIRS.contains(&low.as_str()) {
                    queue.push((path, rel, depth + 1));
                }
            }
        }
    }
    pick_best_exe(&candidates)
}

fn load_steam_icon_raw(p: &Path) -> Option<RawIcon> {
    if p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ico"))
    {
        extract_exe_icon_rgba(p)
    } else {
        Some(RawIcon::File(p.to_path_buf()))
    }
}

/// Resolve the best local square icon for a game (100% offline):
/// 1. High-res (>=64px) Steam square icon (`librarycache`; `.ico` extracted to RGBA)
/// 2. High-res `64x64` / `48x48` icon extracted from launch or main `.exe`
/// 3. Shallow `.exe` fallback when `launch_exe` / `walk_exe` are absent or fail icon extraction
/// 4. Legacy `32x32` Steam square icon
/// 5. Root `.ico` file
pub fn resolve_game_icon(
    steam_root: Option<&Path>,
    app_id: Option<&str>,
    launch_exe: Option<&Path>,
    walk_exe: Option<&Path>,
    game_root: &Path,
) -> Option<RawIcon> {
    let steam_match = steam_root
        .zip(app_id)
        .and_then(|(sr, id)| find_steam_icon_scored(sr, id));

    if let Some((ref p, side)) = steam_match
        && side >= 64
        && let Some(raw) = load_steam_icon_raw(p)
    {
        return Some(raw);
    }
    if let Some(exe) = launch_exe
        && let Some(raw) = extract_exe_icon_rgba(exe)
    {
        return Some(raw);
    }
    if let Some(exe) = walk_exe
        && let Some(raw) = extract_exe_icon_rgba(exe)
    {
        return Some(raw);
    }
    if let Some(exe) = find_shallow_exe(game_root)
        && launch_exe != Some(exe.as_path())
        && walk_exe != Some(exe.as_path())
        && let Some(raw) = extract_exe_icon_rgba(&exe)
    {
        return Some(raw);
    }
    if let Some((ref p, side)) = steam_match
        && side < 64
        && let Some(raw) = load_steam_icon_raw(p)
    {
        return Some(raw);
    }
    if let Ok(rd) = std::fs::read_dir(game_root) {
        for entry in rd.flatten().take(256) {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ico"))
                && let Some(raw) = extract_exe_icon_rgba(&p)
            {
                return Some(raw);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_png_header(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(24);
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&h.to_be_bytes());
        out
    }

    #[test]
    fn pick_best_exe_filters_helpers() {
        let list = vec![
            (
                PathBuf::from(r"D:\Game\unins000.exe"),
                PathBuf::from("unins000.exe"),
                2_000_000,
            ),
            (
                PathBuf::from(r"D:\Game\UnityCrashHandler64.exe"),
                PathBuf::from("UnityCrashHandler64.exe"),
                1_500_000,
            ),
            (
                PathBuf::from(r"D:\Game\Binaries\Win64\MyGame-Win64-Shipping.exe"),
                PathBuf::from(r"Binaries\Win64\MyGame-Win64-Shipping.exe"),
                85_000_000,
            ),
            (
                PathBuf::from(r"D:\Game\Launcher.exe"),
                PathBuf::from("Launcher.exe"),
                500_000,
            ),
        ];
        let best = pick_best_exe(&list).unwrap();
        assert!(best.to_string_lossy().contains("MyGame-Win64-Shipping.exe"));
    }

    #[test]
    fn monogram_initials() {
        assert_eq!(monogram("Cyberpunk 2077").0, "C2");
        assert_eq!(monogram("Red Dead Redemption 2").0, "RD");
        assert_eq!(monogram("Control").0, "CO");
        assert_eq!(monogram("   ").0, "GS");
        assert_eq!(monogram("Hades II").1, monogram("Hades II").1);
    }

    #[test]
    fn rejects_wide_steam_banners() {
        let tmp = tempfile::tempdir().unwrap();
        let sub = tmp.path().join(r"appcache\librarycache\1091500");
        std::fs::create_dir_all(&sub).unwrap();
        // Wide banner (460x215) & wide logo (600x200) must be rejected
        std::fs::write(sub.join("header.png"), minimal_png_header(460, 215)).unwrap();
        std::fs::write(sub.join("logo.png"), minimal_png_header(600, 200)).unwrap();
        std::fs::write(sub.join("random_wide.png"), minimal_png_header(460, 215)).unwrap();
        assert!(find_steam_icon(tmp.path(), "1091500").is_none());

        // Real square icon (64x64) is accepted
        let sq = sub.join("a1b2c3d4.png");
        std::fs::write(&sq, minimal_png_header(64, 64)).unwrap();
        assert_eq!(find_steam_icon(tmp.path(), "1091500"), Some(sq));
    }

    #[test]
    fn normalize_trims_and_centers_silhouette() {
        // Off-center 16x16 bright square placed in top-left corner of a 64x64 transparent canvas
        let mut src = vec![0u8; 64 * 64 * 4];
        for y in 2..18 {
            for x in 2..18 {
                let idx = (y * 64 + x) * 4;
                src[idx] = 213;
                src[idx + 1] = 252;
                src[idx + 2] = 101;
                src[idx + 3] = 255;
            }
        }
        let out = normalize_rgba_icon(&src, 64, 64, 72, 16);
        assert_eq!(out.len(), 72 * 72 * 4);
        // Center pixel must now be opaque lime, while outer safe-padding corners must be transparent!
        let center = (36 * 72 + 36) * 4;
        assert!(out[center + 3] > 240, "center alpha={}", out[center + 3]);
        assert!(out[center] > 180 && out[center + 1] > 220);
        // Outer corner (1,1) and safe-padding edge (3,36) must be transparent
        assert_eq!(out[(72 + 1) * 4 + 3], 0);
        assert_eq!(out[(36 * 72 + 3) * 4 + 3], 0);
    }

    #[test]
    fn normalize_rounds_opaque_tile_corners() {
        let mut src = vec![0u8; 64 * 64 * 4];
        for px in src.as_chunks_mut::<4>().0 {
            *px = [40, 120, 220, 255];
        }
        let out = normalize_rgba_icon(&src, 64, 64, 72, 16);
        // Exact corner (0,0) is masked out; center (36,36) is fully opaque
        assert_eq!(out[3], 0);
        assert_eq!(out[(36 * 72 + 36) * 4 + 3], 255);
    }

    #[test]
    fn extract_icon_from_system_exe() {
        let sys_exe = PathBuf::from(r"C:\Windows\explorer.exe");
        if sys_exe.is_file() {
            let icon = extract_exe_icon_rgba(&sys_exe).expect("explorer.exe should have icon");
            match icon {
                RawIcon::Rgba {
                    width,
                    height,
                    data,
                } => {
                    assert_eq!(width, NORMALIZED_ICON_SIZE);
                    assert_eq!(height, NORMALIZED_ICON_SIZE);
                    assert_eq!(data.len(), (width * height * 4) as usize);
                }
                RawIcon::File(_) => panic!("expected RGBA"),
            }
        }
    }

    #[test]
    fn shallow_exe_fallback_finds_main_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("SampleGame");
        std::fs::create_dir_all(root.join(r"Binaries\Win64")).unwrap();
        std::fs::write(root.join("unins000.exe"), vec![0u8; 4096]).unwrap();
        std::fs::write(root.join("UnityCrashHandler64.exe"), vec![0u8; 4096]).unwrap();
        let main_bin = root.join(r"Binaries\Win64\SampleGame-Win64-Shipping.exe");
        std::fs::write(&main_bin, vec![0u8; 512 * 1024]).unwrap();

        let found = find_shallow_exe(&root).expect("should find main binary");
        assert_eq!(found, main_bin);
    }

    #[test]
    fn jpeg_dimensions_past_64k_exif() {
        let tmp = tempfile::tempdir().unwrap();
        let jpg = tmp.path().join("exif_heavy.jpg");
        let mut data = Vec::new();
        data.extend_from_slice(&[0xFF, 0xD8]); // SOI
        // Two 40 KiB APP1 EXIF blocks (80 KiB total > 64 KiB) before SOF0
        for _ in 0..2 {
            data.extend_from_slice(&[0xFF, 0xE1]);
            let payload_len = 40_000usize;
            data.extend_from_slice(&((payload_len + 2) as u16).to_be_bytes());
            data.resize(data.len() + payload_len, 0xAB);
        }
        // SOF0 marker: 96x128
        data.extend_from_slice(&[0xFF, 0xC0]);
        data.extend_from_slice(&11u16.to_be_bytes());
        data.push(8); // precision
        data.extend_from_slice(&96u16.to_be_bytes()); // height
        data.extend_from_slice(&128u16.to_be_bytes()); // width
        data.extend_from_slice(&[1, 1, 0x11, 0]);
        data.extend_from_slice(&[0xFF, 0xD9]); // EOI
        std::fs::write(&jpg, &data).unwrap();

        assert_eq!(image_dimensions(&jpg), Some((128, 96)));
    }

    fn build_valid_32bpp_ico(side: u8) -> Vec<u8> {
        let s = u32::from(side);
        let xor_bytes = (s * s * 4) as usize;
        let and_stride = (s as usize).div_ceil(32) * 4;
        let and_bytes = and_stride * s as usize;
        let dib_size = 40 + xor_bytes + and_bytes;

        let mut ico = Vec::with_capacity(22 + dib_size);
        // ICONDIR (6 bytes)
        ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
        // ICONDIRENTRY (16 bytes)
        ico.push(side);
        ico.push(side);
        ico.push(0); // color count
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bpp
        ico.extend_from_slice(&(dib_size as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes()); // image offset
        // BITMAPINFOHEADER (40 bytes; biHeight is 2 * height for ICO XOR+AND)
        ico.extend_from_slice(&40u32.to_le_bytes());
        ico.extend_from_slice(&(s as i32).to_le_bytes());
        ico.extend_from_slice(&((s * 2) as i32).to_le_bytes());
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
        ico.extend_from_slice(&(xor_bytes as u32).to_le_bytes());
        ico.extend_from_slice(&[0u8; 16]);
        // Opaque blue BGRA pixels + all-zero AND mask
        for _ in 0..(s * s) {
            ico.extend_from_slice(&[220, 120, 40, 255]);
        }
        ico.resize(ico.len() + and_bytes, 0);
        ico
    }

    #[test]
    fn steam_ico_routes_to_rgba_and_falls_back_on_corrupt_ico() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join(r"appcache\librarycache");
        let game_dir = tmp.path().join("SomeGame");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir_all(&game_dir).unwrap();

        // 1. Valid Steam 64x64 .ico must be decoded to RawIcon::Rgba, never RawIcon::File(.ico)
        std::fs::write(cache.join("55555_icon.ico"), build_valid_32bpp_ico(64)).unwrap();
        let res = resolve_game_icon(Some(tmp.path()), Some("55555"), None, None, &game_dir)
            .expect("valid Steam .ico should decode to RGBA");
        assert!(
            matches!(
                res,
                RawIcon::Rgba {
                    width: NORMALIZED_ICON_SIZE,
                    height: NORMALIZED_ICON_SIZE,
                    ..
                }
            ),
            "expected RawIcon::Rgba for .ico, got {res:?}"
        );

        // 2. Corrupt Steam .ico (valid 64x64 header only) must NOT return RawIcon::File(.ico),
        //    and must fall through to subsequent fallbacks (e.g. launch_exe or None).
        let mut bad_ico = vec![0u8; 22];
        bad_ico[2] = 1;
        bad_ico[4] = 1;
        bad_ico[6] = 64;
        bad_ico[7] = 64;
        std::fs::write(cache.join("66666_icon.ico"), &bad_ico).unwrap();
        assert!(
            resolve_game_icon(Some(tmp.path()), Some("66666"), None, None, &game_dir).is_none()
        );
        let sys_exe = PathBuf::from(r"C:\Windows\explorer.exe");
        if sys_exe.is_file() {
            let fallback = resolve_game_icon(
                Some(tmp.path()),
                Some("66666"),
                Some(&sys_exe),
                None,
                &game_dir,
            );
            assert!(matches!(fallback, Some(RawIcon::Rgba { .. })));
        }
    }
}
