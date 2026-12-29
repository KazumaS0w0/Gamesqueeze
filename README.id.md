<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="ui/mark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="ui/mark-light.svg" />
  <img src="ui/mark.svg" alt="Logo GameSqueeze" width="84" height="84" />
</picture>

# GameSqueeze

**Bebaskan puluhan gigabyte dari koleksi game PC Anda — secara transparan, aman, dan native di Windows NTFS.**

[![Rilis v1.0.1](https://img.shields.io/github/v/release/KazumaS0w0/Gamesqueeze?label=Rilis&color=84cc16&style=flat-square)](https://github.com/KazumaS0w0/Gamesqueeze/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0ea5e9?style=flat-square)](#instalasi)
[![Teknologi](https://img.shields.io/badge/Dibuat%20dengan-Rust%20%2B%20Slint-f97316?style=flat-square)](#membangun-dari-sumber)
[![Mesin](https://img.shields.io/badge/Mesin-NTFS%20WOF%20(LZX%20%2F%20XPRESS)-a855f7?style=flat-square)](#cara-kerja)
[![Integritas](https://img.shields.io/badge/Integritas-Verifikasi%20SHA--256-10b981?style=flat-square)](#apakah-proses-kompresi-membutuhkan-ruang-kosong-sementara)

🌐 [🇬🇧 English](README.md) · **🇮🇩 Bahasa Indonesia**

<br />

<img src="docs/screenshots/dashboard.png" alt="Dashboard Telemetri GameSqueeze" width="960" />

</div>

---

## Apa itu GameSqueeze?

**GameSqueeze** adalah aplikasi desktop Windows ringan (dibangun dengan **Rust** + **Slint**) untuk mengecilkan ukuran instalasi game PC menggunakan kompresi transparan bawaan Windows: **Windows Overlay Filter (WOF)** pada filesystem NTFS.

Berbeda dengan arsip `.zip` atau `.rar`, **game tetap 100% bisa dimainkan langsung kapan saja**:
- Tidak perlu ekstrak ulang sebelum bermain — Windows mendekompresi data game secara otomatis di RAM saat game berjalan.
- Lokasi file, save data, mod, serta integrasi Steam, Epic Games, GOG, Ubisoft, Rockstar, Xbox, maupun game Non-Launcher tetap utuh.
- Setiap file yang dikompres dapat diverifikasi bit-per-bit dengan **SHA-256** dan dipulihkan ke ukuran penuh dalam **1 klik** kapan saja.

---

## Tangkapan Layar

### Library Game & Pemilih Metode 1-Klik
Deteksi otomatis berbagai launcher (Steam, Epic Games, GOG, Ubisoft, Rockstar, Xbox) sekaligus deteksi cerdas folder game Non-Launcher — otomatis menyaring kategori software/utilitas Steam dan memuat ikon game secara instan dari cache SQLite v5.

<p align="center">
  <img src="docs/screenshots/library.png" alt="Library Game GameSqueeze" width="940" />
</p>

### Panel Detail Game Terstruktur (Tema Gelap & Terang)
Klik baris game mana saja untuk melihat ringkasan penghematan vs. estimasi potensi, bilah cakupan kompresi visual, ruang bebas drive secara real-time, path bersih dengan tombol **Salin / Explorer**, status **DirectStorage** progresif, serta pemilih metode dan aksi kompresi langsung.

<table>
  <tr>
    <td width="58%" align="center">
      <img src="docs/screenshots/game-detail.png" alt="Panel Detail Game — Tema Obsidian Gelap" />
      <br /><sub><b>Obsidian Dark</b> — Panel Detail Game Normal</sub>
    </td>
    <td width="42%" align="center">
      <img src="docs/screenshots/game-detail-light.png" alt="Panel Detail Game — Tema Terang (DirectStorage)" />
      <br /><sub><b>Light Theme (800×540)</b> — Indikator DirectStorage</sub>
    </td>
  </tr>
</table>

### Antrean Multi-Game Dinamis & Telemetri Langsung
Kompres beberapa game beruntun lengkap dengan grafik laju, CPU, dan Baca/Tulis disk real-time, status verifikasi SHA-256, serta **penundaan otomatis per disk fisik saat bermain game** (menjeda kompresi pada disk tempat Anda bermain, sementara disk fisik lain tetap berjalan).

<p align="center">
  <img src="docs/screenshots/queue.png" alt="Antrean Dinamis dan Telemetri GameSqueeze" width="940" />
</p>

---

## Cara Kerja

GameSqueeze memanggil API native Windows NTFS **WOF (`WofSetFileDataLocation`, provider `FILE`)** secara langsung lewat handle file tervalidasi — mekanisme resmi bawaan sistem operasi Windows 10 & Windows 11.

```mermaid
flowchart LR
    A["1. Pindai Folder Game\n(NTFS FileId walk)"] --> B["2. Saring Aset Aman\n(Lewati file terkunci, symlink, padat)"]
    B --> C["3. Hash File Asli\n(Streaming SHA-256 di RAM)"]
    C --> D["4. Kompres Per File\n(NTFS WOF LZX / XPRESS)"]
    D --> E["5. Baca Ulang & Verifikasi\n(Cocokkan SHA-256 bit-per-bit)"]
    E --> F["6. Bebaskan Blok Lama\n(Ruang disk langsung bertambah)"]
```

### Pilihan Metode Kompresi

| Metode | Estimasi Hemat | Kecepatan | Beban CPU Saat Bermain | Cocok Untuk |
| :--- | :---: | :---: | :---: | :--- |
| **`LZX ★`** *(Default)* | **~35–55%** | Lebih lambat | Rendah–Sedang | SSD modern & penghematan ruang maksimal |
| **`XPRESS16K`** | ~25–45% | Cepat | Rendah | Keseimbangan hemat besar & waktu kompresi cepat |
| **`XPRESS8K`** | ~20–38% | Lebih cepat | Sangat rendah | CPU lama atau kombinasi HDD & SSD |
| **`XPRESS4K`** | ~15–30% | Tercepat | Minimal | Game sensitif latensi atau CPU hemat daya |
| **`Smart`** | Adaptif | Otomatis | Adaptif | Menguji sampel 1 MiB untuk memilih metode terbaik otomatis |

> **Kenapa penghematan tiap game berbeda-beda?**
> Game dengan tekstur, audio, atau aset mentah (mis. *Cyberpunk 2077*, *Baldur's Gate 3*, *Forza*) biasanya hemat **20–50%**. Game yang arsipnya sudah padat/terenkripsi dari developer (mis. sebagian `.forge` modern atau video terkompresi) akan terdeteksi otomatis — GameSqueeze memperkirakan potensi lebih dulu dan melewati file yang sudah padat agar tidak membuang waktu maupun siklus tulis SSD.

---

## Apakah Proses Kompresi Membutuhkan Ruang Kosong Sementara?

**Ya — sementara dan hanya seukuran 1 file yang sedang diproses, BUKAN seukuran seluruh game.**

Banyak yang mengira mengompres game 100 GB butuh ruang kosong 100 GB. Begini cara kerja aslinya di Windows NTFS WOF:

### 1. Saat Kompresi: Diproses Satu File demi Satu File (In-Place)
GameSqueeze **tidak** menyalin seluruh folder game sekaligus. Proses berjalan **file demi file**:
1. Saat 1 file dikompres, Windows menulis versi terkompresi (`:WofCompressedData`) sementara file aslinya tetap utuh agar data 100% aman bila listrik mati atau proses dibatalkan.
2. Begitu 1 file itu selesai, Windows langsung mengganti ke versi terkompresi dan **seketika membebaskan ruang blok aslinya**.
3. Akibatnya, ruang kosong di drive justru **terus bertambah sedikit demi sedikit** setiap satu file selesai.

> **Contoh Sederhana**
>
> Misalkan ada game **60 GB** berisi 3 file aset besar (masing-masing **20 GB**), tiap file mengecil jadi **12 GB** (hemat **8 GB** per file), dan drive Anda awalnya punya **15 GB ruang kosong**:
>
> | Tahap | Yang Terjadi di Disk | Ruang Kosong Terendah (Sementara) | Ruang Kosong Setelah Selesai |
> | :--- | :--- | :---: | :---: |
> | **Awal** | 3 file belum dikompres (`20 GB` × 3) | — | **15 GB** |
> | **File 1** | Tulis hasil kompres `~12 GB` → hapus blok asli `20 GB` | `3 GB` (`15 − 12`) | **23 GB** (`+8 GB`) |
> | **File 2** | Tulis hasil kompres `~12 GB` → hapus blok asli `20 GB` | `11 GB` (`23 − 12`) | **31 GB** (`+16 GB`) |
> | **File 3** | Tulis hasil kompres `~12 GB` → hapus blok asli `20 GB` | `19 GB` (`31 − 12`) | **39 GB** (`+24 GB` total hemat!) |
>
> **Kesimpulan:** Untuk mengompres game **60 GB**, Anda **tidak** butuh ruang kosong 60 GB — cukup ruang sementara sekitar **ukuran hasil kompresi 1 file terbesar** di game tersebut (umumnya beberapa ratus MB hingga ~1–6 GB untuk arsip `.pak`/`.rpf` raksasa).

### 2. Saat Dekompresi (Pulihkan): Butuh Ruang Kosong Penuh
Sebaliknya, saat memulihkan game terkompresi kembali ke ukuran penuh, file akan mengembang kembali ke ukuran aslinya. GameSqueeze memeriksa ketersediaan ruang kosong terlebih dahulu (`total ukuran logis WOF + cadangan aman 512 MiB`) dan menampilkannya langsung di Panel Detail Game jika ruang drive sedang mepet.

### 3. Apakah Verifikasi Anti-Korup SHA-256 Memakan Ruang Disk?
**Tidak — 0 byte ruang disk.**
Verifikasi SHA-256 berjalan murni di memori (RAM) secara streaming:
- Sebelum file dikompres, GameSqueeze menghitung hash SHA-256 file asli di RAM.
- Setelah WOF selesai mengompres, GameSqueeze membaca balik file lewat lapisan dekompresi transparan Windows lalu memastikan hash SHA-256 cocok **100% bit-per-bit**.
- Proses ini hanya memakai sedikit waktu baca disk & CPU, tanpa menyalin file tambahan ke storage.

---

## Fitur Utama

- **Deteksi Multi-Launcher & Non-Launcher**: Memindai otomatis Steam multi-library (`libraryfolders.vdf` + `appmanifest_*.acf`, menyaring otomatis software/tool Steam seperti Wallpaper Engine & DSX), Epic Games, serta deteksi cerdas folder game Non-Launcher/portable.
- **Keamanan DirectStorage**: Mendeteksi `dstorage.dll` / `dstoragecore.dll` dan daftar game terdokumentasi tanpa memuat DLL. Game DirectStorage dilindungi konfirmasi aman 2-ketuk berwarna kuning karena sebagian judul bisa sedikit menambah waktu muat (tetap aman bagi file & bisa dipulihkan 1 klik).
- **Kompres Ulang Pintar Pasca-Update**: Melacak baseline file di SQLite sehingga menu **Pembaruan** hanya memproses file baru atau berubah setelah patch launcher.
- **Tahan Crash & Kepemilikan Ketat**: Validasi volume NTFS lokal, menolak junction/symlink/hardlink ganda/EFS/sparse/file aktif, jurnal SQLite WAL dengan pemulihan pasca-crash, serta tidak menyentuh `WindowsApps` atau file WOF di luar GameSqueeze.
- **Cache Ikon Instan & 5 Tema**: Cache ikon persisten SQLite v5 memuat ikon game seketika saat aplikasi dibuka; tersedia tema **Obsidian**, **Midnight**, **OLED**, **Light**, & **Sistem**, serta bahasa **Indonesia & Inggris**.
- **System Tray, Jadwal Otomatis & Auto-Update GitHub**: Berjalan senyap lewat `--tray` (`<0,5%` CPU idle), jadwal otomatis saat PC idle & tercolok listrik, serta pembaruan langsung dari GitHub Releases terverifikasi SHA-256.

---

## Instalasi

### Opsi 1 — Installer Windows *(Disarankan)*
1. Unduh **`GameSqueeze-1.0.1-Setup.exe`** dari [GitHub Releases](https://github.com/KazumaS0w0/Gamesqueeze/releases/latest).
2. Jalankan installer — lokasi pemasangan default berada di **`C:\Program Files\GameSqueeze`**.
3. Dilengkapi shortcut Start Menu, opsi shortcut Desktop, opsi autostart system tray (`--tray`), serta uninstaller resmi Windows (Add/Remove Programs).

### Opsi 2 — Portable Standalone
1. Unduh **`GameSqueeze.exe`** dari [GitHub Releases](https://github.com/KazumaS0w0/Gamesqueeze/releases/latest).
2. Jalankan dengan argumen `--portable` atau buat file kosong `portable.flag` di sebelah `GameSqueeze.exe` agar `library.db` tersimpan di folder yang sama.

### Lokasi Data
- **Mode instalasi standar**: `%LOCALAPPDATA%\GameSqueeze\library.db`
- **Mode portable**: `<folder-aplikasi>\library.db`

---

## Pemulihan & Keamanan

Jika suatu saat ingin mengembalikan game ke ukuran normal tanpa kompresi:
1. **Dari GameSqueeze**: Klik game → **Pulihkan**, buka halaman **Dekompresi**, atau buka **Riwayat → Detail pekerjaan → Pulihkan hasil kompresi ini**.
2. **Cara manual lewat Windows CLI** (tetap bisa meski GameSqueeze sudah dihapus):
   ```powershell
   compact.exe /U /EXE /S:"D:\Games\NamaGame"
   ```
   Atau gunakan fitur **Verify integrity of game files** di Steam / Epic Games Launcher.

---

## Membangun dari Sumber

**Prasyarat:** Windows 10/11 x64, Rust toolchain (`edition = 2024`), dan opsional [Inno Setup 6](https://jrsoftware.org/isinfo.php) untuk membangun installer.

```powershell
# Jalankan pengujian otomatis
cargo test --locked

# Bangun biner rilis teroptimasi
cargo build --release --locked

# Bangun installer Windows x64 (hasil di dist\GameSqueeze-1.0.1-Setup.exe)
iscc installer\GameSqueeze.iss
```

---

## Lisensi

- **Antarmuka UI**: Slint (Royalty-free / GPLv3 sesuai model distribusi)
- **Basis Data**: SQLite (Public Domain via `rusqlite` bundled)
- **Dependensi Rust**: MIT / Apache-2.0
