# Usque GUI

[![CI](https://github.com/BlueHat358/usque-gui/actions/workflows/ci.yml/badge.svg)](https://github.com/BlueHat358/usque-gui/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/BlueHat358/usque-gui)](https://github.com/BlueHat358/usque-gui/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

*[English](README.md)*

GUI desktop untuk Cloudflare WARP lewat MASQUE di Linux, dibangun di
atas core [Diniboy1123/usque](https://github.com/Diniboy1123/usque).
Tunnel-nya membawa UDP (tidak seperti setup Xray yang TCP saja),
mendukung SNI bug untuk jaringan kuota aplikasi, banyak akun dan
profil jaringan, serta enrollment Zero Trust dengan penangkapan
token otomatis.

> Usque GUI adalah klien open-source independen. Proyek ini tidak
> berafiliasi, didukung, atau disponsori oleh Cloudflare. WARP dan
> Cloudflare adalah merek dagang Cloudflare, Inc.

## Fitur

- **Dua mode**: Proxy (SOCKS5/HTTP, tanpa root) dan TUN (seluruh
  sistem, termasuk UDP dan DNS) lewat helper privileged.
- **Profil SNI bug**: SNI yang bisa diganti + transport HTTP/2 di
  atas TCP untuk jaringan yang hanya meloloskan SNI whitelist,
  mengubah kuota aplikasi menjadi trafik reguler. Diagnosa otomatis
  mencari kombinasi endpoint/SNI/transport yang lulus dan
  mengingatnya per profil.
- **Akun & profil**: banyak akun WARP (gratis, WARP+, Zero Trust)
  dan banyak profil jaringan per akun — satu per bug host, masing-
  masing dengan setting dan hasil diagnosanya sendiri.
- **Zero Trust**: enrollment lewat callback `com.cloudflare.warp://`
  — login di browser dan token terisi sendiri. Profil ZT memakai
  endpoint Zero Trust (162.159.197.x) dari hasil enrollment, dengan
  SNI bug dicoba lebih dulu.
- **Wizard first-run**: enam langkah terpandu (intro, izin,
  ketentuan, identitas, pengaturan, tes koneksi) yang bisa
  dilanjutkan sesudah GUI ditutup.
- **Tray**: X menyembunyikan jendela ke tray, hubungkan/putuskan/
  stop & keluar dari tray, ganti profil, laju trafik di tooltip.
- **Proxy sistem**: satu checkbox memasang proxy lokal ke setting
  GNOME/KDE dan memulihkannya bersih saat putus.
- **Indikator trafik**: laju unduh/unggah dan total sesi di mode
  TUN, latensi trace di mode Proxy.
- **Watchdog auto-reconnect**: saat terhubung, trace kesehatan
  plus sampler trafik mengawasi tunnel yang benar-benar macet
  (terhubung tetapi trafik tidak mengalir) dan menyambung ulang
  profil yang sama otomatis, maksimum 5 percobaan dengan backoff
  5/15/30/60 detik. Sensitivitas bisa diatur di Pengaturan:
  *Santai* (bawaan) tidak pernah memutus koneksi yang trafiknya
  mengalir — rx rata-rata di atas 32 KB/detik memveto kegagalan
  trace — perlu 3 trace gagal beruntun saat trafik rendah
  (interval 10 detik, timeout 5 detik) atau stall 10 detik plus
  dua trace konfirmasi gagal, dan ada cooldown 5 menit sesudah
  tiap auto-reconnect yang hanya ditembus macet keras (rx nol
  total 15 detik). *Cepat* mempertahankan angka agresif lama
  (deteksi sekitar 8-13 detik). Bisa dimatikan, bawaan aktif;
  jaringan fisik hilang (hotspot mati) menundanya tanpa
  menghabiskan percobaan.
- **Diagnostik berlevel**: filter log Error/Warning/Info/Debug,
  salin/ekspor, redaksi rahasia di semua tempat.
- **Uninstall bersih**: dari GUI — memutus tunnel, mencabut helper,
  unit, policy polkit, dan binary; config WARP dipertahankan kecuali
  kamu memilih menghapusnya.

## Instalasi

### AUR (Arch / CachyOS)

```bash
paru -S usque-gui   # atau: yay -S usque-gui
usque-gui
```

### Zip rilis

Unduh `usque-gui-v0.1.0-linux-amd64.zip` dari
[Releases](https://github.com/BlueHat358/usque-gui/releases),
verifikasi checksum, lalu ekstrak. Mode Proxy langsung jalan:

```bash
./dist/usque-gui
```

Mode TUN memasang helper sekali (satu password sudo; sesudahnya
connect/stop tanpa prompt):

```bash
sudo bash scripts/install-helper-dev.sh ./dist
usque-gui
```

AppImage juga dilampirkan di tiap rilis untuk pemakaian mode Proxy.

### Build dari source

```bash
git clone --recurse-submodules https://github.com/BlueHat358/usque-gui.git
cd usque-gui
bash scripts/apply-core-patches.sh
cargo build --release
(cd core/usque && CGO_ENABLED=0 go build -ldflags="-s -w" -o ../../usque-core .)
mkdir -p dist && cp target/release/usque-gui target/release/usque-helper usque-core dist/
./dist/usque-gui
```

## Pemakaian cepat

1. Jalankan `usque-gui`. Wizard memandu register, pilihan mode,
   pengaturan, dan tes koneksi.
2. **Mode Proxy** langsung bisa dipakai. Aktifkan *Proxy sistem*
   agar aplikasi desktop ikut memakainya tanpa setting per aplikasi.
3. **Mode TUN** meminta satu prompt password grafis untuk memasang
   helper; sesudah itu connect/stop tanpa prompt.
4. Di jaringan kuota aplikasi, isi bug host ke field SNI profil
   (misalnya `vn-oc.ruangguru.com`) dan jalankan *Diagnosa otomatis*
   bila connect pertama gagal.
5. Buat satu profil per bug host di *Akun & Profil* dan berganti
   dari Beranda atau tray.
6. Zero Trust: tambah akun, isi nama tim, tekan *Dapatkan token*,
   login di browser, setujui membuka Usque GUI, lalu *Register*.

## Update

Pengaturan > *Update* memeriksa rilis GitHub terbaru dari dalam
aplikasi: versi + catatan rilis, *Install update* atau *Tetap di
versi ini*, progress unduhan, verifikasi SHA256 terhadap checksum
rilis sebelum apa pun diganti, lalu tombol *Restart sekarang*.
Tidak perlu browser atau terminal, dan tidak ada yang terinstall
tanpa klik kamu (periksa otomatis saat GUI dibuka bersifat
opsional, bawaan mati, dan hanya memberi tahu). Pemeriksaan ini
tidak memakai API GitHub (kuota per IP tanpa auth habis di IP
bersama seperti egress WARP): versi dibaca dari redirect
`releases/latest` dan catatan dari feed atom.

Selagi TUN terhubung, unduhan + verifikasi berjalan sambil kamu
tetap online; install sesudahnya meminta konfirmasi karena TUN
diputus sebentar: putuskan dengan cleanup terverifikasi, update
komponen + GUI, sambung kembali profil yang sama otomatis, dan
laporkan tiap tahap. Komponen terpasang tidak pernah diperbarui di
tengah sesi TUN aktif — helper memegang state sesi dan journal
pemulihan, me-restart-nya berisiko cleanup yatim, dan core yang
berjalan tetap versi lama sampai reconnect. *Update GUI saja,
komponen nanti* tersedia sebagai opsi sekunder; pemberitahuan
komponen tertinggal tetap tampil sampai komponen diperbarui saat
TUN putus. Restart GUI saja tidak pernah memutus TUN: daemon
helper menjaga sesi dan GUI baru mengadopsinya.

Bila kamu justru mengunduh paket baru manual dan menjalankannya
langsung, Beranda mendeteksi helper/core terpasang yang lebih lama
dan menawarkan *Perbarui komponen terpasang*.

## Arsitektur

GUI (Rust, egui/glow) tidak pernah berjalan sebagai root. Perubahan
route/DNS TUN dilakukan helper root lewat Unix socket yang dijaga
polkit: helper memvalidasi UID peer, menerima enum perintah
tertutup, menulis journal pemulihan sebelum menyentuh route, dan
memverifikasi cleanup sesudahnya. Core-nya submodule Diniboy
v4.2.1 dengan patch kecil (`patches/`) untuk status JSON dan
redaksi rahasia.

## Keamanan

- Otorisasi diminta sekali saat install helper (rule polkit untuk
  user penginstall di sesi lokal aktif); helper tetap memvalidasi
  setiap permintaan. Ingin prompt per aksi? Install dengan
  `--prompt-polkit` atau hapus
  `/etc/polkit-1/rules.d/49-usque-gui.rules`.
- Config akun di `~/.config/usque-gui/` mode `0600` (folder
  `0700`). License key dan token Zero Trust dipakai sekali, tidak
  disimpan dan tidak masuk log.
- Proxy lokal hanya bind `127.0.0.1`.

## FAQ

**Kenapa SNI default gagal di jaringan saya?**
Operator kuota aplikasi hanya meloloskan SNI whitelist. Isi bug host
yang diizinkan operatormu ke field SNI profil dan pakai transport
HTTP/2; diagnosa otomatis bisa mencarikan kombinasinya.

**Zero Trust bisa di aplikasi mobile tapi tidak di sini?**
Zero Trust memakai rentang endpoint sendiri (162.159.197.x) dari
hasil enrollment. Usque GUI menyinkronkan endpoint itu ke config
akun dan mencoba SNI bug-mu dulu, lalu
`zt-masque.cloudflareclient.com`. Bila tetap gagal, tekan
*Perbarui enrollment* di akunnya.

**Menutup jendela tidak keluar?**
Memang begitu: X menyembunyikan jendela ke tray dan tunnel tetap
jalan. Pakai *Stop & Keluar* di tray untuk memutus, membersihkan,
dan keluar.

**Bagaimana cara uninstall?**
Pengaturan → *Uninstall Usque*, atau
`sudo bash scripts/uninstall-helper-dev.sh --yes`. Config WARP
dipertahankan kecuali kamu memilih menghapusnya.

## Kredit

- [Diniboy1123/usque](https://github.com/Diniboy1123/usque) — core
  MASQUE yang digerakkan GUI ini.
- [GeorgeXie2333/usque-app](https://github.com/GeorgeXie2333/usque-app)
  — acuan UI, onboarding, akun/profil, dan callback Zero Trust.

## Lisensi

[MIT](LICENSE). Submodule `core/usque` memakai lisensinya sendiri
(lihat `core/usque/LICENSE.md`).
