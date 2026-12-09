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
- **M1 — GUI proxy: LULUS** (9 Desember 2026). CI Arch hijau dan job
  integrasi-proxy membuktikan register + SOCKS + trace `warp=on` dengan
  core terpatch; artifact dev + size-report terbit (PRD §13).
- **M2 — TUN helper: implementasi selesai, gate menunggu tes nyata**
  (9 Desember 2026). Helper polkit/systemd men-spawn core `nativetun`
  sebagai root, snapshot/journal, route endpoint + default, DNS per-link,
  cleanup paksa, dan deteksi konflik TUN generik sudah diimplementasikan
  beserta packaging dan kit tesnya. Gate M2 lulus setelah tes TUN nyata
  di mesin pengguna hijau — panduan dan kriteria buktinya di
  [docs/M2-TEST.md](docs/M2-TEST.md).

## Struktur

```
crates/usque-logic/    logika murni: state machine, status/trace, settings,
                       diagnosa otomatis, builder argumen core, redaksi secret
crates/usque-gui/      GUI egui/glow: Beranda, Proxy, Pengaturan, Diagnostik, Tentang
crates/usque-helper/   scaffold helper M2 (journal route/DNS, runner mockable)
core/usque/            submodule Diniboy1123/usque (pin commit PRD)
patches/               patch fork core (status JSON per baris + redaksi secret)
scripts/               apply-core-patches.sh (idempotent); install/uninstall
                       helper dev; kit tes M2 (m2-test-*.sh, lihat docs/M2-TEST.md)
packaging/             unit systemd usque-helper + policy polkit (M2)
docs/M2-TEST.md        panduan gate M2: tes TUN, kill -9, konflik TUN, rollback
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
- Tes TUN di mesin pengguna wajib persetujuan dulu per tes (TUN/VPN lain
  harus mati, kecuali tes konflik); urutan dan rollback-nya di
  [docs/M2-TEST.md](docs/M2-TEST.md). Install dev helper:
  `sudo bash scripts/install-helper-dev.sh ./dist`, copot dengan
  `sudo bash scripts/uninstall-helper-dev.sh`.

## Lisensi & atribusi

MIT. Core MASQUE © Diniboy1123. Referensi UI © GeorgeXie2333.
Proyek tidak resmi, tidak berafiliasi dengan Cloudflare.
