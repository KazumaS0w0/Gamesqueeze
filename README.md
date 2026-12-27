<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="ui/mark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="ui/mark-light.svg" />
  <img src="ui/mark.svg" alt="GameSqueeze Logo" width="84" height="84" />
</picture>

# GameSqueeze

**Reclaim tens of gigabytes from your PC game library — transparently, safely, and natively on Windows NTFS.**

[![Release v1.0.0](https://img.shields.io/github/v/release/KazumaS0w0/Gamesqueeze?label=Release&color=84cc16&style=flat-square)](https://github.com/KazumaS0w0/Gamesqueeze/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0ea5e9?style=flat-square)](#installation)
[![Built With](https://img.shields.io/badge/Built%20with-Rust%20%2B%20Slint-f97316?style=flat-square)](#building-from-source)
[![Engine](https://img.shields.io/badge/Engine-NTFS%20WOF%20(LZX%20%2F%20XPRESS)-a855f7?style=flat-square)](#how-it-works)
[![Integrity](https://img.shields.io/badge/Integrity-SHA--256%20Verified-10b981?style=flat-square)](#does-compression-temporarily-use-free-disk-space)

🌐 **English** · [🇮🇩 Bahasa Indonesia](README.id.md)

<br />

<img src="docs/screenshots/dashboard.png" alt="GameSqueeze Dashboard Telemetry" width="960" />

</div>

---

## What is GameSqueeze?

**GameSqueeze** is a lightweight, native Windows desktop application built with **Rust** and **Slint** that shrinks installed PC games using Windows' built-in **Windows Overlay Filter (WOF)** NTFS transparent compression.

Unlike `.zip` or `.rar` archives, **your games stay 100% playable at all times**:
- No extracting before launching — Windows decompresses game assets on the fly in RAM as you play.
- File paths, saves, mods, and Steam/Epic/GOG/Ubisoft/Rockstar/Xbox/Non-Launcher installations remain untouched.
- Every compressed file can be verified bit-for-bit with **SHA-256** and restored to full uncompressed size in **1 click** at any time.

---

## Screenshots

### Game Library & Instant Method Picker
Automatic multi-launcher discovery (Steam, Epic Games, GOG, Ubisoft, Rockstar, Xbox) plus smart Non-Launcher folder detection — with Steam software/tools automatically filtered out and instant SQLite v5 icon caching.

<p align="center">
  <img src="docs/screenshots/library.png" alt="GameSqueeze Game Library" width="940" />
</p>

### Structured Game Detail Inspector (Dark & Light Themes)
Click any game to inspect actual savings vs. estimated potential, visual compression coverage, real-time volume free space, clean folder path with **Copy / Explorer**, progressive **DirectStorage** safety indicators, and direct compression controls.

<table>
  <tr>
    <td width="58%" align="center">
      <img src="docs/screenshots/game-detail.png" alt="Game Detail Inspector — Obsidian Dark" />
      <br /><sub><b>Obsidian Dark</b> — Normal Game Inspector</sub>
    </td>
    <td width="42%" align="center">
      <img src="docs/screenshots/game-detail-light.png" alt="Game Detail Inspector — Light Theme (DirectStorage)" />
      <br /><sub><b>Light Theme (800×540)</b> — DirectStorage Indicator</sub>
    </td>
  </tr>
</table>

### Dynamic Multi-Game Queue & Live Telemetry
Queue multiple games with real-time throughput, CPU, and disk I/O charts, SHA-256 integrity status, and automatic **per-physical-disk gaming deferral** (pauses compression on a drive while you play a game on that same physical disk, while other drives keep running).

<p align="center">
  <img src="docs/screenshots/queue.png" alt="GameSqueeze Dynamic Queue and Live Telemetry" width="940" />
</p>

---

## How It Works

GameSqueeze calls Windows' native NTFS **WOF (`WofSetFileDataLocation`, `FILE` provider)** API directly via validated file handles — the same OS-level mechanism built into Windows 10 and Windows 11.

```mermaid
flowchart LR
    A["1. Scan Game Folder\n(NTFS FileId walk)"] --> B["2. Filter Safe Assets\n(Skip locks, symlinks, dense files)"]
    B --> C["3. Hash Original File\n(Streaming SHA-256 in RAM)"]
    C --> D["4. Compress File-by-File\n(NTFS WOF LZX / XPRESS)"]
    D --> E["5. Read-Back Verify\n(SHA-256 bit-for-bit match)"]
    E --> F["6. Free Original Blocks\n(Instant disk space reclaimed)"]
```

### Compression Methods

| Method | Typical Savings | Speed | CPU Overhead While Playing | Best For |
| :--- | :---: | :---: | :---: | :--- |
| **`LZX ★`** *(Default)* | **~35–55%** | Slower | Low–Moderate | Modern SSDs & maximum space savings |
| **`XPRESS16K`** | ~25–45% | Fast | Low | Balanced savings & faster compression |
| **`XPRESS8K`** | ~20–38% | Faster | Very Low | Older CPUs / HDD + SSD mix |
| **`XPRESS4K`** | ~15–30% | Fastest | Minimal | Latency-sensitive or low-power CPUs |
| **`Smart`** | Adaptive | Auto | Adaptive | Samples 1 MiB slices to auto-pick the best ratio/speed method |

> **Why don't all games compress equally?**
> Games with uncompressed textures, audio, or raw assets (e.g., *Cyberpunk 2077*, *Baldur's Gate 3*, *Forza*) often save **20–50%**. Games whose archives are already heavily compressed/encrypted (e.g., modern Ubisoft `.forge` or pre-compressed video files) are detected automatically — GameSqueeze estimates savings beforehand and skips incompressible files so you don't waste time or SSD writes.

---

## Does Compression Temporarily Use Free Disk Space?

**Yes — briefly, on a per-file basis, NOT for the whole game at once.**

This is one of the most common misconceptions about game compression, so here is exactly how disk space behaves during compression, decompression, and SHA-256 verification:

### 1. During Compression: Only 1 Active File at a Time
GameSqueeze does **not** duplicate the entire game folder. Instead, NTFS WOF compresses **one file at a time**:
1. While compressing a single file, Windows writes the smaller compressed stream alongside the original file so your data remains completely safe if power is lost or the job is cancelled.
2. The moment that single file finishes, NTFS atomically switches to the compressed backing and **immediately releases the original uncompressed blocks**.
3. Your drive's free space therefore **increases step-by-step** as each file finishes.

> **Concrete Example**
>
> Suppose a **60 GB** game consists of three **20 GB** `.pak` files, each compressing down to **12 GB** (saving **8 GB** per file), and your drive starts with **15 GB free**:
>
> | Step | What Happens on Disk | Temporary Lowest Free Space | Free Space After File Finishes |
> | :--- | :--- | :---: | :---: |
> | **Start** | 3 uncompressed files (`20 GB` each) | — | **15 GB** |
> | **File 1** | Writes `~12 GB` compressed copy → frees original `20 GB` | `3 GB` (`15 − 12`) | **23 GB** (`+8 GB`) |
> | **File 2** | Writes `~12 GB` compressed copy → frees original `20 GB` | `11 GB` (`23 − 12`) | **31 GB** (`+16 GB`) |
> | **File 3** | Writes `~12 GB` compressed copy → frees original `20 GB` | `19 GB` (`31 − 12`) | **39 GB** (`+24 GB` total saved!) |
>
> **Takeaway:** Shrinking a **60 GB** game did **not** require 60 GB of free space — only enough temporary headroom for the **single largest active file's compressed output** (typically a few hundred MB to ~1–6 GB for giant `.pak`/`.rpf` archives).

### 2. During Decompression (Restore): Full Uncompressed Space Required
When restoring a compressed game back to uncompressed files, Windows expands the compressed files back to their full original size. GameSqueeze checks that your volume has enough free space (`compressed logical size + 512 MiB safety buffer`) before starting and warns you right inside the Game Detail panel if free space is tight.

### 3. Does SHA-256 Anti-Corruption Verification Use Disk Space?
**No — 0 bytes of extra disk space.**
SHA-256 verification runs completely in streaming RAM buffers:
- Before compressing a file, GameSqueeze computes its SHA-256 hash in memory.
- After WOF compresses the file, GameSqueeze reads it back through Windows' transparent decompression layer and verifies that the SHA-256 hash matches **100% bit-for-bit**.
- It uses only brief read I/O and CPU cycles — never extra disk copies.

---

## Key Features

- **Multi-Launcher + Non-Launcher Detection**: Automatically scans Steam multi-library folders (`libraryfolders.vdf` + `appmanifest_*.acf`, excluding Steam software/tools/runtimes like Wallpaper Engine or DSX), Epic Games, plus smart automatic & custom folder detection for portable/Non-Launcher games.
- **DirectStorage Safety**: Detects local `dstorage.dll` / `dstoragecore.dll` and documented titles without loading DLLs. DirectStorage titles require an explicit amber 2-tap confirmation because some titles may see slightly longer load times (always 1-click restorable).
- **Post-Update Smart Recompression**: Tracks managed file baselines in SQLite and detects launcher patches so **Updates** only recompresses newly added or modified files.
- **Crash-Safe & Strict Ownership**: Local NTFS validation, automatic rejection of junctions/symlinks/multi-hardlinks/EFS/sparse/in-use files, SQLite WAL crash recovery journal, and strict ownership tracking (never touches WindowsApps or files compressed outside GameSqueeze).
- **Instant Icon Cache & Themes**: SQLite v5 persistent RGBA icon cache loads icons instantly on startup; includes **Obsidian**, **Midnight**, **OLED**, **Light**, and **System** themes, plus **Indonesian & English** UI localization.
- **System Tray, Auto-Schedule & GitHub Auto-Update**: Run quietly via `--tray` (`<0.5%` idle CPU), schedule idle/AC overnight compression, and update seamlessly from GitHub Releases with SHA-256 verification.

---

## Installation

### Option 1 — Windows Installer *(Recommended)*
1. Download **`GameSqueeze-1.0.0-Setup.exe`** from [GitHub Releases](https://github.com/KazumaS0w0/Gamesqueeze/releases/latest).
2. Run the installer — default installation path is **`C:\Program Files\GameSqueeze`**.
3. Includes Start Menu shortcut, optional Desktop shortcut, optional Windows startup (`--tray`), and standard Windows Add/Remove Programs uninstaller.

### Option 2 — Portable Standalone
1. Download **`GameSqueeze.exe`** from [GitHub Releases](https://github.com/KazumaS0w0/Gamesqueeze/releases/latest).
2. Run with `--portable` or place an empty `portable.flag` file beside `GameSqueeze.exe` to store `library.db` in the same folder.

### Data Storage Locations
- **Standard installation**: `%LOCALAPPDATA%\GameSqueeze\library.db`
- **Portable mode**: `<app-folder>\library.db`

---

## Recovery & Safety

If you ever want to revert a game back to standard uncompressed files:
1. **In GameSqueeze**: Click any game → **Restore**, use the **Decompress** page, or open **History → Job details → Restore this compression job**.
2. **Manual Windows CLI fallback** (works even if GameSqueeze is uninstalled):
   ```powershell
   compact.exe /U /EXE /S:"D:\Games\YourGame"
   ```
   Or run **Verify integrity of game files** in Steam / Epic Games Launcher.

---

## Building from Source

**Requirements:** Windows 10/11 x64, Rust toolchain (`edition = 2024`), and optionally [Inno Setup 6](https://jrsoftware.org/isinfo.php) to build the installer.

```powershell
# Run automated tests
cargo test --locked

# Build optimized release binary
cargo build --release --locked

# Build Windows x64 installer (outputs dist\GameSqueeze-1.0.0-Setup.exe)
iscc installer\GameSqueeze.iss
```

---

## License

- **UI Framework**: Slint (Royalty-free / GPLv3 per distribution model)
- **Database**: SQLite (Public Domain via bundled `rusqlite`)
- **Rust Dependencies**: MIT / Apache-2.0
