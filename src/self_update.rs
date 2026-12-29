use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const REPO_URL: &str = "https://github.com/KazumaS0w0/Gamesqueeze";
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
    pub version: String,
    pub notes: String,
    pub asset_name: String,
    pub download_url: String,
    pub sha256_url: Option<String>,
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
    if rest.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() || host_port.contains(['@', '\\', '?', '#']) {
        return None;
    }
    let host = match host_port.split_once(':') {
        Some((h, port)) => {
            if port != "443" {
                return None;
            }
            h.to_ascii_lowercase()
        }
        None => host_port.to_ascii_lowercase(),
    };
    if host.is_empty() {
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

const MAX_API_BYTES: u64 = 1024 * 1024;
const MAX_SHA256_BYTES: u64 = 64 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

fn winhttp_get_bytes(
    url: &str,
    max_bytes: u64,
    mut on_chunk: impl FnMut(&[u8], u64) -> Result<(), String>,
) -> Result<(), String> {
    use windows_sys::Win32::Networking::WinHttp::*;
    let en = crate::metrics::is_english();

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

    let agent: Vec<u16> = format!("GameSqueeze/{}\0", env!("CARGO_PKG_VERSION"))
        .encode_utf16()
        .collect();
    let verb_w: Vec<u16> = "GET\0".encode_utf16().collect();
    let headers_w: Vec<u16> = "Accept: application/vnd.github+json\r\n\0"
        .encode_utf16()
        .collect();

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

    let mut current_url = url.to_owned();
    for hop in 0..=MAX_REDIRECTS {
        if !is_allowed_host(&current_url) {
            return Err(if en {
                "Update URL host is not allowed (official GitHub only)"
            } else {
                "Host URL pembaruan tidak diizinkan (hanya GitHub resmi)"
            }
            .into());
        }
        let (host, path) = parse_https_url(&current_url).ok_or(if en {
            "Invalid URL"
        } else {
            "URL tidak valid"
        })?;
        let host_w: Vec<u16> = host.encode_utf16().chain([0]).collect();
        let path_w: Vec<u16> = path.encode_utf16().chain([0]).collect();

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

        // Disable automatic redirects so every redirect hop is explicitly verified against ALLOWED_HOSTS.
        let no_redirect: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        unsafe {
            WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&raw const no_redirect).cast(),
                std::mem::size_of::<u32>() as u32,
            );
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
        if matches!(status_code, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECTS {
                return Err(if en {
                    "Too many redirects while contacting GitHub"
                } else {
                    "Terlalu banyak pengalihan saat menghubungi GitHub"
                }
                .into());
            }
            let mut loc_buf = vec![0u16; 4096];
            let mut loc_bytes = (loc_buf.len() * 2) as u32;
            let ok = unsafe {
                WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_LOCATION,
                    std::ptr::null(),
                    loc_buf.as_mut_ptr().cast(),
                    &mut loc_bytes,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || loc_bytes == 0 {
                return Err("Header Location pengalihan tidak valid".into());
            }
            let units = (loc_bytes as usize) / 2;
            let loc = String::from_utf16_lossy(&loc_buf[..units])
                .trim()
                .to_owned();
            let next_url = if loc.starts_with('/') {
                format!("https://{host}{loc}")
            } else {
                loc
            };
            if !is_allowed_host(&next_url) {
                return Err(if en {
                    "Redirect host is not allowed (official GitHub only)"
                } else {
                    "Host pengalihan tidak diizinkan (hanya GitHub resmi)"
                }
                .into());
            }
            current_url = next_url;
            continue;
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

        // Read Content-Length if available and reject oversized responses upfront.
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
        if total_len > max_bytes {
            return Err(if en {
                "Remote response exceeds maximum allowed size"
            } else {
                "Ukuran unduhan melebihi batas keamanan maksimum"
            }
            .into());
        }

        let mut buf = vec![0u8; 64 * 1024];
        let mut received = 0u64;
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
            if unsafe { WinHttpReadData(request.0, buf.as_mut_ptr().cast(), want, &mut read) } == 0
            {
                return Err("Gagal membaca data dari GitHub".into());
            }
            if read == 0 {
                break;
            }
            received = received.saturating_add(u64::from(read));
            if received > max_bytes {
                return Err(if en {
                    "Remote response exceeds maximum allowed size"
                } else {
                    "Ukuran unduhan melebihi batas keamanan maksimum"
                }
                .into());
            }
            on_chunk(&buf[..read as usize], total_len)?;
        }
        return Ok(());
    }
    Err("Pengalihan tidak selesai".into())
}

fn pick_sha256_url(sha_assets: &[(String, String)], asset_name: &str) -> Option<String> {
    if sha_assets.is_empty() {
        return None;
    }
    let target = asset_name.to_ascii_lowercase();
    let target_stem = target.strip_suffix(".exe").unwrap_or(&target);
    // 1. Exact asset-specific sidecar (e.g. "GameSqueeze-1.0.0-Setup.exe.sha256")
    if let Some((_, u)) = sha_assets.iter().find(|(n, _)| {
        let low = n.to_ascii_lowercase();
        low.starts_with(&target) || low.contains(target_stem)
    }) {
        return Some(u.clone());
    }
    // 2. Combined checksum manifest (e.g. "SHA256SUMS.txt", "checksums.sha256")
    if let Some((_, u)) = sha_assets.iter().find(|(n, _)| {
        let low = n.to_ascii_lowercase();
        low.contains("sums") || low.contains("checksum")
    }) {
        return Some(u.clone());
    }
    // 3. Single sidecar fallback only when there is unambiguously one file
    (sha_assets.len() == 1).then(|| sha_assets[0].1.clone())
}

/// Check GitHub Releases for a newer version of GameSqueeze.
/// Returns `Ok(Some(info))` if an update is available, or `Ok(None)` if already up to date.
pub fn check_latest(current_version: &str) -> Result<Option<ReleaseInfo>, String> {
    let mut raw = Vec::new();
    winhttp_get_bytes(API_LATEST_URL, MAX_API_BYTES, |chunk, _| {
        raw.extend_from_slice(chunk);
        Ok(())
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
    let assets = json["assets"].as_array().cloned().unwrap_or_default();
    let mut setup_asset: Option<(String, String)> = None;
    let mut portable_asset: Option<(String, String)> = None;
    let mut sha_assets: Vec<(String, String)> = Vec::new();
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
        } else if lower.ends_with(".sha256") || lower.contains("sha256") {
            sha_assets.push((name.to_owned(), url.to_owned()));
        }
    }
    let (asset_name, download_url) =
        choose_release_asset(setup_asset, portable_asset, prefer_installer_asset()).ok_or_else(
            || {
                if crate::metrics::is_english() {
                    "The latest GitHub release has no valid .exe update asset".to_owned()
                } else {
                    "Rilis GitHub terbaru tidak memiliki aset pembaruan .exe yang valid".to_owned()
                }
            },
        )?;
    let sha_url = pick_sha256_url(&sha_assets, &asset_name);

    Ok(Some(ReleaseInfo {
        version,
        notes,
        asset_name,
        download_url,
        sha256_url: sha_url,
    }))
}

fn choose_release_asset(
    setup: Option<(String, String)>,
    portable: Option<(String, String)>,
    prefer_setup: bool,
) -> Option<(String, String)> {
    if prefer_setup {
        setup.or(portable)
    } else {
        portable.or(setup)
    }
}

fn is_setup_installer_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.ends_with(".exe") && (low.contains("setup") || low.contains("installer"))
}

fn prefer_installer_asset() -> bool {
    !crate::store::is_portable()
}

fn restore_old_binary(current: &Path, old: &Path) -> std::io::Result<()> {
    match fs::remove_file(current) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::rename(old, current)
}

fn extract_sha256_token(text: &str) -> Option<String> {
    for tok in text.split(|c: char| !c.is_ascii_hexdigit()) {
        if tok.len() == 64 && tok.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(tok.to_ascii_lowercase());
        }
    }
    None
}

fn extract_sha256_for_asset(
    text: &str,
    asset_name: &str,
    allow_single_line_bare: bool,
) -> Option<String> {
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
    // Only fall back to a bare hash for dedicated single-line .sha256 sidecar files,
    // never for multi-line manifests or arbitrary release notes (prevents picking commit SHAs or wrong asset).
    if allow_single_line_bare && text.lines().filter(|l| !l.trim().is_empty()).count() == 1 {
        return extract_sha256_token(text);
    }
    None
}

fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

fn staged_digest_path(staged_exe: &Path) -> PathBuf {
    let mut os = staged_exe.as_os_str().to_os_string();
    os.push(".verified.sha256");
    PathBuf::from(os)
}

/// Download a release `.exe` into `dest_dir`, verify PE `MZ` header and SHA-256 checksum.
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

    let dl_res = winhttp_get_bytes(&info.download_url, MAX_DOWNLOAD_BYTES, |chunk, total| {
        hasher.update(chunk);
        file.write_all(chunk)
            .map_err(|e| format!("Gagal menulis file unduhan: {e}"))?;
        downloaded += chunk.len() as u64;
        on_progress(downloaded, total);
        Ok(())
    });
    drop(file);

    if let Err(e) = dl_res {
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

    // SHA-256 verification: prefer official .sha256 sidecar (fail-closed when published),
    // falling back to asset-matched line in release notes only if no sidecar exists.
    let actual_hex = hex_encode(&hasher.finalize());
    let expected_hex = if let Some(ref sha_url) = info.sha256_url {
        if !is_allowed_host(sha_url) {
            let _ = fs::remove_file(&tmp_path);
            return Err("URL checksum SHA-256 tidak berasal dari GitHub resmi".into());
        }
        let mut sraw = Vec::new();
        if let Err(e) = winhttp_get_bytes(sha_url, MAX_SHA256_BYTES, |chunk, _| {
            sraw.extend_from_slice(chunk);
            Ok(())
        }) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Gagal mengunduh checksum SHA-256: {e}"));
        }
        let text = std::str::from_utf8(&sraw).map_err(|_| {
            let _ = fs::remove_file(&tmp_path);
            "File checksum SHA-256 tidak valid (bukan UTF-8)".to_owned()
        })?;
        match extract_sha256_for_asset(text, &info.asset_name, true) {
            Some(exp) => Some(exp),
            None => {
                let _ = fs::remove_file(&tmp_path);
                return Err("Checksum SHA-256 untuk aset ini tidak ditemukan di sidecar".into());
            }
        }
    } else {
        extract_sha256_for_asset(&info.notes, &info.asset_name, false)
    };
    if let Some(exp) = expected_hex
        && exp != actual_hex
    {
        let _ = fs::remove_file(&tmp_path);
        return Err("Checksum SHA-256 file pembaruan tidak cocok — unduhan dibatalkan".into());
    }

    let _ = fs::remove_file(&final_path);
    fs::rename(&tmp_path, &final_path)
        .map_err(|e| format!("Gagal memfinalisasi file pembaruan: {e}"))?;
    let _ = fs::write(staged_digest_path(&final_path), &actual_hex);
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
    // Re-hash staged binary right before execution/swap to close TOCTOU window in %TEMP%.
    let digest_path = staged_digest_path(staged_exe);
    if let Ok(expected) = fs::read_to_string(&digest_path) {
        let expected = expected.trim().to_ascii_lowercase();
        let actual = sha256_file_hex(staged_exe)
            .map_err(|e| format!("Gagal memverifikasi ulang file pembaruan: {e}"))?;
        if expected.len() == 64 && actual != expected {
            return Err("File pembaruan berubah setelah diunduh (SHA-256 tidak cocok)".into());
        }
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
        return match restore_old_binary(&current, &old) {
            Ok(()) => Err(format!("Gagal menyalin biner baru: {e}")),
            Err(restore_error) => Err(format!(
                "Gagal menyalin biner baru: {e}; pemulihan biner lama gagal: {restore_error}"
            )),
        };
    }
    let _ = fs::remove_file(staged_exe);
    let _ = fs::remove_file(&digest_path);
    std::process::Command::new(&current)
        .arg("--after-update")
        .spawn()
        .map_err(|e| format!("Pembaruan terpasang, tetapi gagal membuka ulang otomatis: {e}"))?;
    Ok(())
}

/// Clean up leftover `GameSqueeze.exe.old` from a previous self-update on startup.
pub fn cleanup_old_binary() {
    if let Ok(current) = std::env::current_exe() {
        let old = current.with_extension("exe.old");
        if old.is_file() {
            for _ in 0..5 {
                if fs::remove_file(&old).is_ok() || !old.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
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
        assert!(!is_allowed_host("https://github.com:x@evil.com/a.exe"));
        assert!(!is_allowed_host("https://github.com:8443/a.exe"));
        assert!(!is_allowed_host("https://github.com/a.exe\r\nEvil: 1"));
        assert!(is_allowed_host(
            "https://github.com:443/KazumaS0w0/Gamesqueeze"
        ));
    }

    #[test]
    fn release_asset_selection_requires_a_real_executable() {
        let setup = Some((
            "GameSqueeze-Setup.exe".into(),
            "https://github.com/setup.exe".into(),
        ));
        let portable = Some((
            "GameSqueeze.exe".into(),
            "https://github.com/app.exe".into(),
        ));
        assert_eq!(choose_release_asset(None, None, false), None);
        assert_eq!(
            choose_release_asset(setup.clone(), portable.clone(), true),
            setup
        );
        assert_eq!(
            choose_release_asset(setup.clone(), portable.clone(), false),
            portable
        );
        assert_eq!(choose_release_asset(None, portable.clone(), true), portable);
    }

    #[test]
    fn failed_update_copy_restores_old_binary_over_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("GameSqueeze.exe");
        let old = dir.path().join("GameSqueeze.exe.old");
        fs::write(&current, b"partial new binary").unwrap();
        fs::write(&old, b"known good old binary").unwrap();

        restore_old_binary(&current, &old).unwrap();

        assert_eq!(fs::read(&current).unwrap(), b"known good old binary");
        assert!(!old.exists());
    }

    #[test]
    fn sha256_matches_specific_asset_line() {
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let sums = format!("{a}  GameSqueeze-1.0.0-Setup.exe\n{b}  GameSqueeze.exe\n");
        assert_eq!(
            extract_sha256_for_asset(&sums, "GameSqueeze-1.0.0-Setup.exe", true).as_deref(),
            Some(a)
        );
        assert_eq!(
            extract_sha256_for_asset(&sums, "GameSqueeze.exe", true).as_deref(),
            Some(b)
        );
        // Unknown asset in multi-line manifest must NOT fall back to first asset's hash
        assert_eq!(extract_sha256_for_asset(&sums, "Other.exe", true), None);
        // Single-line bare sidecar works for sidecar files, but NOT arbitrary notes
        assert_eq!(
            extract_sha256_for_asset(a, "GameSqueeze.exe", true).as_deref(),
            Some(a)
        );
        assert_eq!(extract_sha256_for_asset(a, "GameSqueeze.exe", false), None);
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
