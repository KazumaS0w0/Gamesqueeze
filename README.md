# GameSqueeze

Aplikasi desktop Windows (Rust + Slint) untuk mengelola kompresi transparan Windows Overlay Filter (WOF) provider `FILE` pada instalasi game lokal di drive NTFS.

## Fitur utama
- **Kompresi transparan WOF (`FILE`)**: `LZX ★` (rekomendasi & default), `XPRESS16K`, `XPRESS8K`, `XPRESS4K`, serta mode `Smart` via handle Windows tervalidasi (`WofSetFileDataLocation` / `FSCTL_DELETE_EXTERNAL_BACKING`).
- **Deteksi otomatis & Non-Launcher**: Steam multi-library (`libraryfolders.vdf` + `appmanifest_*.acf`, menyaring otomatis kategori software/tool/runtime Steam), Epic Games Launcher (`*.item`), serta deteksi otomatis & folder kustom untuk game Non-Launcher.
- **Panel Detail Game & Ikon Instan**: Cache ikon SQLite v5 untuk muat ikon seketika saat aplikasi dibuka, inspektur detail game terstruktur (cakupan kompresi, ruang bebas volume, status DirectStorage progresif, salin/buka folder, dan kontrol metode kompresi langsung).
- **Antrean Dinamis & Proteksi Disk**: Antrean multi-game dengan grafik telemetri CPU/IO live, jeda otomatis per disk fisik saat bermain game, dan verifikasi anti-korup SHA-256.
- **Keselamatan & pemulihan**: Validasi volume NTFS lokal, tolak junction/symlink/hardlink ganda/EFS/sparse/proses aktif, pemeriksaan ruang kosong berbasis cluster + cadangan 512 MiB sebelum dekompresi, jurnal SQLite dengan pemulihan pasca-crash, serta pemulihan 1-klik khusus file terkelola aplikasi.
- **DirectStorage**: Deteksi indikasi `dstorage.dll` / `dstoragecore.dll` dan sumber terdokumentasi tanpa memuat DLL, dengan konfirmasi aman 2-ketuk.
- **System tray, ID/EN & Auto-Update**: Opsi `--tray`, single-instance restore, `HKCU\...\Run` opt-in, bahasa Indonesia & Inggris, tema Obsidian/Midnight/OLED/Light, serta pembaruan langsung dari GitHub Releases.

## Instalasi
- **Installer Windows (disarankan)**: Unduh `GameSqueeze-1.0.0-Setup.exe` dari halaman [Releases](https://github.com/KazumaS0w0/Gamesqueeze/releases). Lokasi pemasangan default berada di `C:\Program Files\GameSqueeze`.
- **Portable**: Unduh `GameSqueeze.exe` dan jalankan dengan `--portable` (atau buat berkas kosong `portable.flag` di folder yang sama).

## Lokasi data
- Mode standar: `%LOCALAPPDATA%\GameSqueeze\library.db`
- Mode portable (`--portable` atau berkas `portable.flag` di sebelah `gamesqueeze.exe`): `<folder-aplikasi>\library.db`

## Batas dukungan
- Windows 10/11 x64, volume lokal NTFS.
- Tidak menyentuh `WindowsApps`, cloud saves, drive jaringan/UNC, atau file yang dikelola WOF di luar GameSqueeze (ditampilkan sebagai *Dikelola di luar aplikasi*).

## Cara pemulihan
1. Buka halaman **Dekompresi** (atau klik game → **Pulihkan**) untuk memulihkan seluruh berkas terkelola suatu game, atau buka **Riwayat → Detail pekerjaan → Pulihkan hasil kompresi ini**.
2. Pemulihan manual lewat Windows: `compact.exe /U /EXE "<path-berkas>"` atau verifikasi berkas lewat Steam/Epic.

## Membangun dari sumber
```powershell
cargo build --release --locked
# Bangun installer Windows (Inno Setup 6):
iscc installer\GameSqueeze.iss
```

## Lisensi
- UI: Slint (Royalty-free / GPLv3 sesuai model distribusi).
- Basis data: SQLite (Public Domain via `rusqlite` bundled).
- Dependensi Rust: MIT / Apache-2.0.
