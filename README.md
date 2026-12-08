# Usque GUI untuk CachyOS

GUI WARP gratis (MASQUE) untuk Linux/CachyOS: core Go dari
[Diniboy1123/usque](https://github.com/Diniboy1123/usque) (MIT),
tampilan mengikuti [GeorgeXie2333/usque-app](https://github.com/GeorgeXie2333/usque-app) (MIT),
ditulis ulang dalam Rust (egui).

**Baca [PRD.md](PRD.md) dulu.** Dokumen itu adalah kontrak proyek ini:
arsitektur, budget ukuran, gate verifikasi, dan milestone.

## Status

Fase PRD. Belum ada kode GUI. Milestone pertama adalah **M0**: membuktikan
CLI Diniboy bekerja di jaringan target (proxy + TUN manual `warp=on`).
Tanpa M0 hijau, scaffold GUI tidak ditulis.

## Cara kerja proyek ini

- Build hanya di GitHub Actions (container Arch). Tidak ada build lokal besar.
- Build DEV tanpa kompresi (simbol utuh) agar error terlihat apa adanya.
- Kompresi release (strip, LTO, dll.) hanya pada tag `v*` setelah CI hijau,
  dengan size budget sebagai gate (lihat PRD §9).
- Git: `main` selalu hijau, tag per milestone adalah rollback point.

## Lisensi & atribusi

MIT. Core MASQUE © Diniboy1123. Referensi UI © GeorgeXie2333.
Proyek tidak resmi, tidak berafiliasi dengan Cloudflare.
