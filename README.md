# Usque GUI untuk CachyOS

GUI WARP gratis (MASQUE) untuk Linux/CachyOS: core Go dari
[Diniboy1123/usque](https://github.com/Diniboy1123/usque) (MIT),
tampilan mengikuti [GeorgeXie2333/usque-app](https://github.com/GeorgeXie2333/usque-app) (MIT),
ditulis ulang dalam Rust (egui, renderer glow).

**Baca [PRD.md](PRD.md) dulu.** Dokumen itu adalah kontrak proyek ini:
arsitektur, budget ukuran, gate verifikasi, dan milestone.

## Status milestone

- **M0 — CLI terbukti: LULUS** (9 Desember 2026). Proxy dan TUN manual
  `warp=on` di jaringan target lewat HTTP/2 + SNI bug kuota aplikasi;
  DNS dan UDP terbukti di dalam tunnel; route bersih setelah cleanup.
  Tag: `m0-cli-verified`.
- **M1 — GUI proxy: scaffold berjalan.** Workspace Rust tiga crate
  (`usque-logic`, `usque-gui`, `usque-helper`), core Diniboy sebagai
  submodule terpin + patch status JSON, CI memeriksa semuanya.
  Gate M1 penuh (F2/F4/F9/F14 terbukti di CI + laporan ukuran dev)
  belum dinyatakan lulus.
- **M2 — TUN helper:** scaffold journal/plan perintah sudah ada di
  `usque-helper`; pemasangan route sungguhan menyusul setelah tes VM.

## Struktur

```
crates/usque-logic/    logika murni: state machine, status/trace, settings,
                       diagnosa otomatis, builder argumen core, redaksi secret
crates/usque-gui/      GUI egui/glow: Beranda, Proxy, Pengaturan, Diagnostik, Tentang
crates/usque-helper/   scaffold helper M2 (journal route/DNS, runner mockable)
core/usque/            submodule Diniboy1123/usque (pin commit PRD)
patches/               patch fork core (status JSON per baris + redaksi secret)
scripts/               apply-core-patches.sh (idempotent)
```

## Build dev (lokal, bukti awal)

Build resmi tetap di GitHub Actions; lokal cukup untuk verifikasi cepat:

```bash
git submodule update --init
bash scripts/apply-core-patches.sh
cargo test -p usque-logic -p usque-helper
cargo check -p usque-gui
cargo build            # profile dev PRD §9.1: tanpa kompresi
(cd core/usque && CGO_ENABLED=0 go build -o ../../usque .)
```

GUI mencari binary core dari env `USQUE_CORE`, lalu `usque` di samping
executable GUI, lalu PATH. Config WARP disimpan di
`~/.config/usque-gui/config.json` (0600) dan tidak pernah ditampilkan UI.

## Cara kerja proyek ini

- Build DEV tanpa kompresi (simbol utuh) agar error terlihat apa adanya.
- Kompresi release (strip, LTO, dll.) hanya pada tag `v*` setelah CI hijau,
  dengan size budget sebagai gate (lihat PRD §9).
- Git: `main` selalu hijau, tag per milestone adalah rollback point.
- Tes TUN di mesin pengguna wajib persetujuan dulu (konflik TUN lain).

## Lisensi & atribusi

MIT. Core MASQUE © Diniboy1123. Referensi UI © GeorgeXie2333.
Proyek tidak resmi, tidak berafiliasi dengan Cloudflare.
