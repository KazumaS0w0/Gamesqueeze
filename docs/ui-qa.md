# GameSqueeze — Catatan Validasi & QA

## Gate Otomatis (`v2.0.0`)
- Format: `cargo fmt --all -- --check` — **LULUS**
- Lint: `cargo clippy --locked --all-targets -- -D warnings` — **LULUS** (0 warning)
- Unit suite: `cargo test --locked` — **LULUS** (`76 passed; 0 failed`)
- DirectStorage v1.0 gate: `cargo test --locked h0` — **LULUS** (`4 passed; 0 failed`)
- Native NTFS & GUI OS suite: `cargo test --locked --bin gamesqueeze os_ -- --ignored --test-threads=1 --nocapture` — **LULUS** (`14 passed; 0 failed`)
- Fallback renderer software (`SLINT_BACKEND=winit-software`): `os_queue_view` — **LULUS** (`1 passed; 0 failed`)
- Release build: `cargo build --release --locked` — **LULUS** (`target/release/gamesqueeze.exe`, `24.891.392` byte)

## Catatan Pengujian Native NTFS & OS
- `compact::os_allocation`: memverifikasi penurunan alokasi `GetCompressedFileSizeW` terhadap kenaikan free bytes volume NTFS pada berkas repetitif 64 MiB.
- `compact::os_roundtrip`: memverifikasi keempat metode WOF (`XPRESS4K`, `XPRESS8K`, `XPRESS16K`, `LZX`) + pemulihan `/U /EXE` dengan isi identik pada nama berkas Unicode `Ruang & ü.bin`.
- `compact::os_sample` & `catalog::os_estimate`: memverifikasi sampling 1 MiB (`WofSetFileDataLocation` handle API pada salinan scratch bersama: `XPRESS8K` turun dari `20,6 ms` → `6,0 ms`, 4 metode total `89,6 ms` → `29,3 ms`) menjaga berkas sumber tidak berubah.
- `catalog::b09_fid_matches_handle`, `catalog::os_scan_perf_and_accuracy`, `engine::managed_walk_parity`, `estimate::c11_cache_by_game_id`: memverifikasi `FileIdBothDirectoryInfo` 64 KiB tanpa `File::open`, kesamaan format `FileId`, O(1) `managed_from_walk`, cache estimasi berbasis `game.id`, serta pemindaian 1.202 berkas (plain + hardlink + WOF + `dstorage.dll`) dalam **`14 ms`** (debug build).
- `desktop::f05_icon_ico`, `desktop::f09_restart_msg`, `desktop::os_runkey`: memverifikasi frame multi-ukuran `16/20/24/32 px` pada `assets/gamesqueeze.ico`, paritas `assets/tray-icon.png`, registrasi pesan `TaskbarCreated` + retry pemulihan tray, dan tulis/baca/hapus registry uji `HKCU`.
- `engine::os_handle`, `engine::os_review`, `engine::os_batch`, `engine::os_cancel`, `engine::os_lifecycle`, `engine::os_gaming_resume`, `engine::k02_any_game_running`: memverifikasi handle WOF, pembatalan di batas berkas, ownership, siklus 2 game pasca-patch, deteksi proses game aktif, dan jeda Gaming.
- `os_queue_view`: memverifikasi navigasi keyboard (`Ctrl+K`, `Esc`), 5 tema (`Midnight/Graphite/OLED/Light/Sistem`), penyusunan ulang antrean, grafik CPU/IO proses lokal, gerak dikurangi (`reduce` & `system_reduce`), terjemahan terbundel ID/EN (`Analytics`/`Settings`), serta tangkapan screenshot visual.

## Pengukuran Performa & Tray Live (Build Release)
**Lingkungan uji:** Microsoft Windows 11 Pro (`10.0.26300 Build 26300`), AMD Ryzen 5 5600 (6 core / 12 thread), RAM `15,9 GiB`, `target/release/gamesqueeze.exe`.

- **Mode `--tray` & single-instance:**
  - Launch `--tray`: `Count = 1`, `MainWindowTitle = ''` (tanpa jendela terlihat).
  - Launch kedua `--tray`: keluar langsung (`ExitCode = 0`), `Count = 1`, tetap tersembunyi.
  - Launch kedua normal: keluar langsung (`ExitCode = 0`), `Count = 1`, `MainWindowTitle = 'GameSqueeze'` (Dashboard terbuka).
  - Setelah tutup bersih: `Count = 0`.
- **Idle tersembunyi 60 detik (`--tray`):** CPU **`0,000%`** (target `<0,5%`) · Working Set **`67,9 MiB`** (target `<80 MiB`) — **LULUS**.
- **Idle UI terbuka 60 detik:** CPU **`0,271%`** (target `<1%`) · Working Set **`99,7 MiB`** (target `<150 MiB`) — **LULUS**.
- **Cold start 3× hingga frame pertama (`GameSqueeze`):** `471 ms`, `517 ms`, `481 ms` → median **`481 ms` (`0,48 dtk`)** (target `≤1,5 dtk`) — **LULUS**.

## Bukti QA Visual (`evidence/` lokal, di-gitignore)
- `evidence/u04-dashboard-1240x800-id.png`: Dashboard `1240×800` tema `Midnight` bahasa Indonesia — KPI 3 kolom (`3 game`), dropdown `Semua drive ▼`, batang drive 3-segmen (sisa / potensi bergaris / hemat solid), grafik tren harian, dan `NavRail` terkelompok.
- `evidence/u08-library-1040x700-compact-rail.png`: Library `1040×700` — rail menyusut ke `68px` ikon-saja, badge `DS · Indikasi` hanya tampil pada game terindikasi, angka rata kanan tanpa tumpang tindih.
- `evidence/k05-dashboard-800x540-light-en.png`: Dashboard lebar minimum `800×540` tema `Light` bahasa Inggris — seluruh label Slint & angka IEC (`26.0 GiB`, `3 games`, `All drives ▼`) konsisten bahasa Inggris, KPI tersusun vertikal, `NavRail` tinggi `540px` rapi tanpa tumpang tindih dengan footer.

## Daftar QA (Windows 10/11 Akun Standar)
- [x] Mode `--tray`: 1 proses tanpa jendela terlihat, launch kedua membuka Dashboard, count tetap `1` (terukur di Windows 11 Pro Build 26300).
- [x] Idle tersembunyi 60 detik (`0,000%` CPU, `67,9 MiB` WS) & idle UI terbuka 60 detik (`0,271%` CPU, `99,7 MiB` WS) memenuhi anggaran.
- [x] Cold start median `481 ms` (`≤1,5 dtk`) dan fallback renderer software (`winit-software`) lulus.
- [x] Tata letak responsif `1240×800`, `1040×700` (rail kompak), dan `800×540` (minimum), tema gelap/terang, serta bahasa ID/EN terverifikasi lewat tangkapan `evidence/*.png`.
- [ ] Uji manual skala DPI fisik 100%, 125%, 150%, 200% di Windows 10 & Windows 11 akun standar + sign-out/sign-in autostart.
- [ ] Uji manual PresentMon scroll aktif 30 detik (p95 interval frame `≤20 ms`, tanpa stall `>100 ms`).
- [ ] Uji manual screen reader Narrator, drive dilepas fisik, DB read-only, file terkunci aplikasi lain, dan dekompresi ruang kurang pada volume nyata.
