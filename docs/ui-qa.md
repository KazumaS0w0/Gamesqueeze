# GameSqueeze — Catatan Validasi & QA

## Gate Otomatis
- Format: `cargo fmt --all -- --check`
- Lint: `cargo clippy --locked --all-targets -- -D warnings`
- Unit suite: `cargo test --locked`
- Native NTFS OS suite: `cargo test --locked --bin gamesqueeze os_ -- --ignored --test-threads=1 --nocapture`
- Release build: `cargo build --release --locked`

## Catatan Pengujian Native NTFS
- `compact::os_allocation`: memverifikasi penurunan alokasi `GetCompressedFileSizeW` terhadap kenaikan free bytes volume NTFS pada berkas repetitif 64 MiB.
- `compact::os_roundtrip`: memverifikasi keempat metode WOF (`XPRESS4K`, `XPRESS8K`, `XPRESS16K`, `LZX`) + pemulihan `/U /EXE` dengan isi identik pada nama berkas Unicode `Ruang & ü.bin`.
- `compact::os_sample` & `catalog::os_estimate`: memverifikasi sampling 1 MiB hanya menyentuh salinan scratch dan menjaga berkas sumber tidak berubah.
- `engine::os_handle`, `engine::os_review`, `engine::os_batch`, `engine::os_cancel`, `engine::os_lifecycle`, `engine::os_gaming_resume`: memverifikasi handle WOF, pembatalan di batas berkas, ownership, dan jeda Gaming.

## Daftar QA Manual (Windows 10/11 Akun Standar)
- [ ] Skala DPI 100%, 125%, 150%, 200% pada lebar minimum `800×540` dan layar penuh.
- [ ] Mode `--tray`: 1 proses tanpa jendela terlihat, launch kedua membuka Dashboard, count tetap `1`.
- [ ] Idle tersembunyi 60 detik: target CPU `<0,5%`, working set `<80 MiB`; idle UI terbuka: CPU `<1%`, working set `<150 MiB`.
- [ ] Uji drive dilepas (offline cache), DB read-only, file terkunci, dan dekompresi ruang kurang.
- [ ] Uji Narrator & navigasi keyboard (`Ctrl+K`, `Ctrl+F`, `F5`, `Esc`, `Tab`/`Space`/`Enter`).
