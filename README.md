# GameSqueeze

Aplikasi desktop Windows (Rust + Slint) untuk mengelola kompresi transparan Windows Overlay Filter (WOF) provider `FILE` pada instalasi game lokal di drive NTFS.

## Fitur utama
- **Kompresi transparan WOF (`FILE`)**: `XPRESS4K`, `XPRESS8K` (default), `XPRESS16K`, dan `LZX` via handle Windows tervalidasi (`WofSetFileDataLocation` / `FSCTL_DELETE_EXTERNAL_BACKING`).
- **Deteksi otomatis & manual**: Steam multi-library (`libraryfolders.vdf` + `appmanifest_*.acf`), Epic Games Launcher (`*.item`), serta penambahan satu folder per game via dialog atau drag-and-drop.
- **Estimasi sampel & rekomendasi**: Pengambilan sampel deterministik 1 MiB berbobot per ekstensi & kelas ukuran pada salinan sementara privat, cache SQLite per fingerprint, serta uji 4 metode dan rekomendasi Smart.
- **Keselamatan & pemulihan**: Validasi volume NTFS lokal, tolak junction/symlink/hardlink ganda/EFS/sparse/proses aktif, pemeriksaan ruang kosong berbasis cluster + cadangan 512 MiB sebelum dekompresi, jurnal SQLite dengan pemulihan pasca-crash, serta pemulihan khusus file terkelola aplikasi.
- **DirectStorage**: Deteksi indikasi `dstorage.dll` / `dstoragecore.dll` dan sumber terdokumentasi tanpa memuat DLL, default dilewati dengan persetujuan eksplisit per batch.
- **System tray & mulai otomatis**: Opsi `--tray`, single-instance restore, dan `HKCU\...\Run` opt-in. Mode `--portable` menyimpan basis data di folder aplikasi dan menonaktifkan autostart.

## Lokasi data
- Mode standar: `%LOCALAPPDATA%\GameSqueeze\library.db`
- Mode portable (`--portable` atau berkas `portable.flag` di sebelah `gamesqueeze.exe`): `<folder-aplikasi>\library.db`

## Batas dukungan
- Windows 10/11 x64, akun standar, volume lokal NTFS.
- Tidak menyentuh `WindowsApps`, cloud saves, drive jaringan/UNC, atau file yang dikelola WOF di luar GameSqueeze (ditampilkan sebagai *Dikelola di luar aplikasi*).
- Offline penuh: tanpa akun, layanan Windows, telemetri, atau pembaruan otomatis.

## Cara pemulihan
1. Buka halaman **Dekompresi** untuk memulihkan seluruh berkas terkelola suatu game, atau buka **Riwayat → Detail pekerjaan → Pulihkan hasil kompresi ini**.
2. Pemulihan manual lewat Windows: `compact.exe /U /EXE "<path-berkas>"` atau verifikasi berkas lewat Steam/Epic.

## Metode ukur
- **Ukuran asli**: panjang konten logis berkas.
- **Hemat saat ini**: `logical.saturating_sub(GetCompressedFileSizeW)` untuk berkas WOF provider `FILE`, diverifikasi terhadap perubahan ruang bebas volume NTFS melalui uji `os_allocation`.

## Lisensi
- UI: Slint (Royalty-free / GPLv3 sesuai model distribusi).
- Basis data: SQLite (Public Domain via `rusqlite` bundled).
- Dependensi Rust: MIT / Apache-2.0.
