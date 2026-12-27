use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const REPO_URL: &str = "https://github.com/KazumaS0w0/Gamesqueeze";
pub const RELEASES_URL: &str = "https://github.com/KazumaS0w0/Gamesqueeze/releases";
const API_LATEST_URL: &str = "https://api.github.com/repos/KazumaS0w0/Gamesqueeze/releases/latest";

const ALLOWED_HOSTS: [&str; 4] = [
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// Pure-Rust FIPS 180-4 SHA-256 streaming hasher (zero external crate dependencies).
#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bits: u64,
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bits: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        let add = [a, b, c, d, e, f, g, h];
        for (s, v) in self.state.iter_mut().zip(add) {
            *s = s.wrapping_add(v);
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self
            .total_bits
            .wrapping_add((data.len() as u64).wrapping_mul(8));
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = need.min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let blk = self.buf;
                self.compress(&blk);
                self.buf_len = 0;
            }
        }
        let (chunks, rem) = data.as_chunks::<64>();
        for blk in chunks {
            self.compress(blk);
        }
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bits = self.total_bits;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let blk = self.buf;
            self.compress(&blk);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bits.to_be_bytes());
        let blk = self.buf;
        self.compress(&blk);
        let mut out = [0u8; 32];
        for (i, w) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
        }
        out
    }
}

#[cfg(test)]
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[derive(Clone, Debug)]
pub struct ReleaseInfo {
    #[allow(dead_code)]
    pub tag: String,
    pub version: String,
    pub notes: String,
    #[allow(dead_code)]
    pub asset_name: String,
    pub download_url: String,
    pub sha256_url: Option<String>,
    #[allow(dead_code)]
    pub published_at: String,
    #[allow(dead_code)]
    pub html_url: String,
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn semver_newer(remote: &str, local: &str) -> bool {
    match (parse_semver(remote), parse_semver(local)) {
        (Some(r), Some(l)) => r > l,
        _ => false,
    }
}

fn parse_https_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let host = host_port.split(':').next()?.to_ascii_lowercase();
    if host.is_empty() || host.contains('@') || host.contains('\\') {
        return None;
    }
    Some((host, path.to_owned()))
}

pub fn is_allowed_host(url: &str) -> bool {
    let Some((host, _)) = parse_https_url(url) else {
        return false;
    };
    ALLOWED_HOSTS.iter().any(|allowed| *allowed == host)
}

fn winhttp_get_bytes(url: &str, mut on_chunk: impl FnMut(&[u8], u64)) -> Result<(), String> {
    use windows_sys::Win32::Networking::WinHttp::*;
    let en = crate::metrics::is_english();
    if !is_allowed_host(url) {
        return Err(if en {
            "Update URL host is not allowed (official GitHub only)"
        } else {
            "Host URL pembaruan tidak diizinkan (hanya GitHub resmi)"
        }
        .into());
    }
    let (host, path) =
        parse_https_url(url).ok_or(if en { "Invalid URL" } else { "URL tidak valid" })?;
    let agent: Vec<u16> = format!("GameSqueeze/{}\0", env!("CARGO_PKG_VERSION"))
        .encode_utf16()
        .collect();
    let host_w: Vec<u16> = host.encode_utf16().chain([0]).collect();
    let path_w: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let verb_w: Vec<u16> = "GET\0".encode_utf16().collect();
    let headers_w: Vec<u16> = "Accept: application/vnd.github+json\r\n\0"
        .encode_utf16()
        .collect();

    struct HandleGuard(*mut core::ffi::c_void);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    let session = HandleGuard(unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err(if en {
            "Failed to initialize WinHTTP"
        } else {
            "Gagal menginisialisasi WinHTTP"
        }
        .into());
    }
    unsafe {
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
    }

    let connect = HandleGuard(unsafe { WinHttpConnect(session.0, host_w.as_ptr(), 443, 0) });
    if connect.0.is_null() {
        return Err(if en {
            "Failed to connect to GitHub"
        } else {
            "Gagal terhubung ke server GitHub"
        }
        .into());
    }

    let request = HandleGuard(unsafe {
        WinHttpOpenRequest(
            connect.0,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    });
    if request.0.is_null() {
        return Err(if en {
            "Failed to create HTTPS request"
        } else {
            "Gagal membuat permintaan HTTPS"
        }
        .into());
    }

    let sent = unsafe {
        WinHttpSendRequest(
            request.0,
            headers_w.as_ptr(),
            u32::MAX,
            std::ptr::null(),
            0,
            0,
            0,
        )
    };
    if sent == 0 || unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
        return Err(if en {
            "Cannot reach GitHub (check your internet connection)"
        } else {
            "Tidak dapat menjangkau GitHub (periksa koneksi internet)"
        }
        .into());
    }

    let mut status_code = 0u32;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&raw mut status_code).cast(),
            &mut status_len,
            std::ptr::null_mut(),
        );
    }
    if status_code == 404 {
        return Err(if en {
            "No public releases found yet on GitHub KazumaS0w0/Gamesqueeze"
        } else {
            "Belum ada rilis publik di GitHub KazumaS0w0/Gamesqueeze"
        }
        .into());
    }
    if status_code != 200 {
        return Err(if en {
            format!("GitHub returned HTTP status {status_code}")
        } else {
            format!("GitHub mengembalikan status HTTP {status_code}")
        });
    }

    // Read Content-Length if available
    let mut cl_buf = [0u16; 32];
    let mut cl_bytes = (cl_buf.len() * 2) as u32;
    let total_len: u64 = if unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_CONTENT_LENGTH,
            std::ptr::null(),
            cl_buf.as_mut_ptr().cast(),
            &mut cl_bytes,
            std::ptr::null_mut(),
        )
    } != 0
    {
        let units = (cl_bytes as usize) / 2;
        String::from_utf16_lossy(&cl_buf[..units])
            .trim()
            .parse::<u64>()
            .unwrap_or(0)
    } else {
        0
    };

    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut avail = 0u32;
        if unsafe { WinHttpQueryDataAvailable(request.0, &mut avail) } == 0 {
            return Err("Koneksi terputus saat mengunduh pembaruan".into());
        }
        if avail == 0 {
            break;
        }
        let want = (avail as usize).min(buf.len()) as u32;
        let mut read = 0u32;
        if unsafe { WinHttpReadData(request.0, buf.as_mut_ptr().cast(), want, &mut read) } == 0 {
            return Err("Gagal membaca data dari GitHub".into());
        }
        if read == 0 {
            break;
        }
        on_chunk(&buf[..read as usize], total_len);
    }
    Ok(())
}

/// Check GitHub Releases for a newer version of GameSqueeze.
/// Returns `Ok(Some(info))` if an update is available, or `Ok(None)` if already up to date.
pub fn check_latest(current_version: &str) -> Result<Option<ReleaseInfo>, String> {
    let mut raw = Vec::new();
    winhttp_get_bytes(API_LATEST_URL, |chunk, _| {
        if raw.len() < 1024 * 1024 {
            raw.extend_from_slice(chunk);
        }
    })?;
    let json: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|_| "Respon JSON GitHub tidak valid")?;
    let tag = json["tag_name"]
        .as_str()
        .ok_or("Tag rilis GitHub tidak ditemukan")?
        .to_owned();
    let version = tag.trim_start_matches(['v', 'V']).to_owned();
    if !semver_newer(&version, current_version) {
        return Ok(None);
    }
    let notes = json["body"].as_str().unwrap_or("").to_owned();
    let published_at = json["published_at"]
        .as_str()
        .unwrap_or("")
        .split('T')
        .next()
        .unwrap_or("")
        .to_owned();
    let html_url = json["html_url"]
        .as_str()
        .filter(|u| is_allowed_host(u))
        .unwrap_or(RELEASES_URL)
        .to_owned();

    let assets = json["assets"].as_array().cloned().unwrap_or_default();
    let mut setup_asset: Option<(String, String)> = None;
    let mut portable_asset: Option<(String, String)> = None;
    let mut sha_url: Option<String> = None;
    for a in &assets {
        let name = a["name"].as_str().unwrap_or("");
        let url = a["browser_download_url"].as_str().unwrap_or("");
        if !is_allowed_host(url) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if is_setup_installer_name(&lower) && setup_asset.is_none() {
            setup_asset = Some((name.to_owned(), url.to_owned()));
        } else if lower.ends_with(".exe") && portable_asset.is_none() {
            portable_asset = Some((name.to_owned(), url.to_owned()));
        } else if (lower.ends_with(".sha256") || lower.contains("sha256")) && sha_url.is_none() {
            sha_url = Some(url.to_owned());
        }
    }
    let chosen = if prefer_installer_asset() {
        setup_asset.or(portable_asset)
    } else {
        portable_asset.or(setup_asset)
    };
    let (asset_name, download_url) =
        chosen.unwrap_or_else(|| ("GameSqueeze.exe".into(), html_url.clone()));

    Ok(Some(ReleaseInfo {
        tag,
        version,
        notes,
        asset_name,
        download_url,
        sha256_url: sha_url,
        published_at,
        html_url,
    }))
}

fn is_setup_installer_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.ends_with(".exe") && (low.contains("setup") || low.contains("installer"))
}

fn prefer_installer_asset() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let low = exe.to_string_lossy().to_ascii_lowercase();
    low.contains(r"\program files\") || low.contains(r"\program files (x86)\")
}

fn extract_sha256_token(text: &str) -> Option<String> {
    for tok in text.split(|c: char| !c.is_ascii_hexdigit()) {
        if tok.len() == 64 && tok.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(tok.to_ascii_lowercase());
        }
    }
    None
}

fn extract_sha256_for_asset(text: &str, asset_name: &str) -> Option<String> {
    let needle = asset_name.to_ascii_lowercase();
    if !needle.is_empty() {
        for line in text.lines() {
            if line.to_ascii_lowercase().contains(&needle)
                && let Some(tok) = extract_sha256_token(line)
            {
                return Some(tok);
            }
        }
    }
    extract_sha256_token(text)
}

/// Download a release `.exe` into `dest_dir`, verify PE `MZ` header and optional SHA-256 checksum.
pub fn download_update(
    info: &ReleaseInfo,
    dest_dir: &Path,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    if !info.download_url.to_ascii_lowercase().ends_with(".exe") {
        return Err("Rilis belum menyertakan file .exe; buka halaman GitHub Releases".into());
    }
    if !is_allowed_host(&info.download_url) {
        return Err("URL unduhan tidak berasal dari GitHub resmi".into());
    }
    fs::create_dir_all(dest_dir).map_err(|e| format!("Gagal membuat folder unduhan: {e}"))?;
    let is_setup = is_setup_installer_name(&info.asset_name);
    let tmp_path = dest_dir.join(if is_setup {
        "GameSqueeze-setup-update.exe.tmp"
    } else {
        "GameSqueeze-update.exe.tmp"
    });
    let final_path = dest_dir.join(if is_setup {
        "GameSqueeze-setup-update.exe"
    } else {
        "GameSqueeze-update.exe"
    });
    let _ = fs::remove_file(&tmp_path);

    let mut file =
        File::create(&tmp_path).map_err(|e| format!("Gagal membuat file sementara: {e}"))?;
    let mut downloaded = 0u64;
    let mut hasher = Sha256::new();
    let mut write_err: Option<String> = None;

    let dl_res = winhttp_get_bytes(&info.download_url, |chunk, total| {
        if write_err.is_some() {
            return;
        }
        hasher.update(chunk);
        if let Err(e) = file.write_all(chunk) {
            write_err = Some(format!("Gagal menulis file unduhan: {e}"));
            return;
        }
        downloaded += chunk.len() as u64;
        on_progress(downloaded, total);
    });
    drop(file);

    if let Err(e) = dl_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Some(e) = write_err {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if downloaded < 64 * 1024 {
        let _ = fs::remove_file(&tmp_path);
        return Err("File pembaruan terlalu kecil / tidak lengkap".into());
    }

    // Verify PE "MZ" header
    let mut magic = [0u8; 2];
    if File::open(&tmp_path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_err()
        || &magic != b"MZ"
    {
        let _ = fs::remove_file(&tmp_path);
        return Err("File pembaruan bukan executable Windows (.exe) yang valid".into());
    }

    // Optional SHA-256 verification (from .sha256 sidecar asset or release notes)
    let actual_hex = hex_encode(&hasher.finalize());
    let mut expected_hex = extract_sha256_for_asset(&info.notes, &info.asset_name);
    if expected_hex.is_none()
        && let Some(ref sha_url) = info.sha256_url
        && is_allowed_host(sha_url)
    {
        let mut sraw = Vec::new();
        if winhttp_get_bytes(sha_url, |chunk, _| {
            if sraw.len() < 16_384 {
                sraw.extend_from_slice(chunk);
            }
        })
        .is_ok()
            && let Ok(text) = std::str::from_utf8(&sraw)
        {
            expected_hex = extract_sha256_for_asset(text, &info.asset_name);
        }
    }
    if let Some(exp) = expected_hex
        && exp != actual_hex
    {
        let _ = fs::remove_file(&tmp_path);
        return Err("Checksum SHA-256 file pembaruan tidak cocok — unduhan dibatalkan".into());
    }

    let _ = fs::remove_file(&final_path);
    fs::rename(&tmp_path, &final_path)
        .map_err(|e| format!("Gagal memfinalisasi file pembaruan: {e}"))?;
    Ok(final_path)
}

/// Atomically replace the running binary using Windows `.exe.old` rename trick and launch the new version.
/// Never runs while compression/decompression is active (`busy == true`).
pub fn apply_update_and_relaunch(staged_exe: &Path, busy: bool) -> Result<(), String> {
    if busy {
        return Err(if crate::metrics::is_english() {
            "Wait for active compression/decompression to finish before installing update"
        } else {
            "Tunggu kompresi/dekompresi selesai sebelum memasang pembaruan"
        }
        .into());
    }
    if !staged_exe.is_file() {
        return Err(if crate::metrics::is_english() {
            "Update file not found"
        } else {
            "File pembaruan tidak ditemukan"
        }
        .into());
    }
    let staged_name = staged_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if is_setup_installer_name(staged_name) {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let op: Vec<u16> = "runas\0".encode_utf16().collect();
        let file: Vec<u16> = staged_exe
            .to_string_lossy()
            .encode_utf16()
            .chain([0])
            .collect();
        let args: Vec<u16> = "/SILENT /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS\0"
            .encode_utf16()
            .collect();
        let res = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                args.as_ptr(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (res as isize) <= 32 {
            return Err("Gagal menjalankan installer pembaruan (izin UAC dibatalkan)".into());
        }
        return Ok(());
    }
    let current = std::env::current_exe()
        .map_err(|e| format!("Lokasi aplikasi saat ini tidak terbaca: {e}"))?;
    let old = current.with_extension("exe.old");
    let _ = fs::remove_file(&old);
    fs::rename(&current, &old).map_err(|e| {
        format!("Gagal mencadangkan biner lama (coba jalankan di folder yang dapat ditulis): {e}")
    })?;
    if let Err(e) =
        fs::rename(staged_exe, &current).or_else(|_| fs::copy(staged_exe, &current).map(|_| ()))
    {
        let _ = fs::rename(&old, &current);
        return Err(format!("Gagal menyalin biner baru: {e}"));
    }
    let _ = fs::remove_file(staged_exe);
    std::process::Command::new(&current)
        .spawn()
        .map_err(|e| format!("Pembaruan terpasang, tetapi gagal membuka ulang otomatis: {e}"))?;
    Ok(())
}

/// Clean up leftover `GameSqueeze.exe.old` from a previous self-update on startup.
pub fn cleanup_old_binary() {
    if let Ok(current) = std::env::current_exe() {
        let old = current.with_extension("exe.old");
        if old.is_file() {
            let _ = fs::remove_file(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_rules() {
        assert!(semver_newer("v2.2.0", "2.1.0"));
        assert!(semver_newer("2.1.1", "2.1.0"));
        assert!(semver_newer("3.0.0", "2.9.9"));
        assert!(!semver_newer("v2.1.0", "2.1.0"));
        assert!(!semver_newer("2.0.9", "2.1.0"));
        assert!(!semver_newer("invalid", "2.1.0"));
    }

    #[test]
    fn allowlisted_github_hosts_only() {
        assert!(is_allowed_host(API_LATEST_URL));
        assert!(is_allowed_host(
            "https://github.com/KazumaS0w0/Gamesqueeze/releases/download/v2.2.0/GameSqueeze.exe"
        ));
        assert!(is_allowed_host(
            "https://objects.githubusercontent.com/github-production-release-asset/123"
        ));
        assert!(!is_allowed_host("http://github.com/KazumaS0w0/Gamesqueeze"));
        assert!(!is_allowed_host("https://evil.example.com/GameSqueeze.exe"));
        assert!(!is_allowed_host("https://github.com@evil.com/a.exe"));
    }

    #[test]
    fn sha256_matches_specific_asset_line() {
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let sums = format!("{a}  GameSqueeze-1.0.0-Setup.exe\n{b}  GameSqueeze.exe\n");
        assert_eq!(
            extract_sha256_for_asset(&sums, "GameSqueeze-1.0.0-Setup.exe").as_deref(),
            Some(a)
        );
        assert_eq!(
            extract_sha256_for_asset(&sums, "GameSqueeze.exe").as_deref(),
            Some(b)
        );
        assert!(is_setup_installer_name("GameSqueeze-1.0.0-Setup.exe"));
        assert!(!is_setup_installer_name("GameSqueeze.exe"));
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            hex_encode(&sha256_bytes(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_encode(&sha256_bytes(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let msg = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(
            hex_encode(&sha256_bytes(msg)),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }
}
