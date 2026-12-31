# PRD — Usque GUI untuk CachyOS (Core Diniboy, UI George)

| Item | Isi |
|---|---|
| Versi PRD | 1.0 |
| Tanggal | 9 Desember 2026 |
| Pemilik | BlueHat |
| Status | M0 LULUS 9 Desember 2026; M1 LULUS 9 Desember 2026 (CI hijau + integrasi proxy); M2 implementasi selesai 9 Desember 2026 — gate menunggu tes TUN nyata di mesin BlueHat (kit `docs/M2-TEST.md`); M2.1 proxy sistem + tipe HTTP diimplementasikan 10 Desember 2026 (F18); start_tun helper asinkron + M2.2 tray/CLI/default HTTP diimplementasikan 10 Desember 2026 (F19) |
| Platform utama | Linux, CachyOS (Arch-based), Wayland, x86_64 |
| Core | Fork `Diniboy1123/usque` (Go, MIT) |
| Referensi UI | `GeorgeXie2333/usque-app` (Flutter, MIT) — tampilan & alur, bukan teknologinya |
| Teknologi GUI | Rust + egui/eframe (renderer `glow`) |
| Build | GitHub Actions (container Arch) — bukan build lokal |
| Pelacakan | Git, satu repo, tag per milestone |

---

## 1. Latar Belakang

BlueHat membutuhkan WARP gratis di CachyOS. Dua kandidat bernama "Usque" sudah diuji/dinilai:

1. **Usque GUI George** (`GeorgeXie2333/usque-app`, Flutter + Rust agent/engine).
   - Kelebihan: UI-nya disukai BlueHat — onboarding wizard, home hero, settings, diagnostics.
   - Kegagalan terverifikasi di CachyOS BlueHat (4 Desember 2026):
     - AppImage crash EGL karena library GTK/Wayland Ubuntu 22.04 yang dibundel (diperbaiki dengan wrapper host-first).
     - TUN gagal stage 1 `PREFLIGHT/IO`: agent memverifikasi `/usr/sbin/nft`, padahal di Arch merged-usr `/usr/sbin` adalah symlink ke `bin` sehingga verifikasi trusted-parent gagal. Patch ke `/usr/bin/nft` terbukti melewati stage 1.
     - TUN lalu gagal stage 2 `DNS_PROBE/NO_DNS_BACKEND`: `ResolvConfMode: foreign` ditolak backend Resolved, dan NetworkManager Mode `systemd-resolved` ditolak backend NM. Setup DNS CachyOS BlueHat (NM + systemd-resolved, `/etc/resolv.conf` file NM berisi `127.0.0.53`) tidak diterima agent George.
     - Install service dari AppImage fork gagal karena manifest layanan bertanda tangan upstream tidak ikut dan fork tidak memegang kunci privat upstream.
   - Kesimpulan: melanjutkan fork George berarti memelihara Flutter + agent Rust ~9.600 baris + sistem manifest bertanda tangan, untuk platform yang bukan target resminya.

2. **Usque CLI Diniboy** (`Diniboy1123/usque`, Go, MIT, commit terverifikasi `6aa03fc97d12848dce34eedbd187fb1077b5d1ea`, 20 Juli 2026).
   - Reimplementasi MASQUE (Connect-IP, RFC 9484). Mode: `register`, `enroll`, `socks`, `http-proxy`, `l4-socks`, `l4-http-proxy`, `nativetun`, `portfw`, `version`. Flag global `-c/--config` (default `config.json`).
   - Butuh Go ≥ 1.26.3. Build resmi: `CGO_ENABLED=0 go build -ldflags="-s -w" .`
   - `nativetun` (Linux/Windows) membuat device TUN tetapi **tidak memasang route apa pun**; route endpoint + default route adalah tanggung jawab pemanggil.
   - Menyediakan hook `--on-connect` / `--on-disconnect` dengan env `USQUE_EVENT`, `USQUE_MODE`, `USQUE_IFACE`, `USQUE_IPV4`, `USQUE_IPV6`, `USQUE_ENDPOINT`.
   - Fallback TCP/HTTP/2 tersedia (`--http2`, `endpoint_h2_v4` default `162.159.198.2`).
   - Di AUR hanya ada CLI ini: `usque` 4.2.1-1 (source, nezu) dan `usque-bin` 4.2.1-1 (prebuilt, ftk), isinya hanya `/usr/bin/usque`. Tidak ada GUI George di AUR.
   - **Terbukti di jaringan BlueHat (M0, 9 Desember 2026):** proxy MASQUE `warp=on` dan TUN manual dua tahap `warp=on` lewat **HTTP/2 + SNI bug `io.ruangguru.com`** ke endpoint `162.159.198.2:443` (egress `104.28.219.241`, colo SIN, loc ID); DNS resolve dan UDP (query DNS ke 1.1.1.1:53) lulus di dalam tunnel; cleanup mengembalikan route persis semula. QUIC/UDP luar dan SNI default MASQUE terfilter di jalur kuota aplikasi BlueHat — transport GUI terkunci ke HTTP/2 dengan SNI yang bisa diganti (F16/F17).

**Keputusan produk:** ambil yang terbaik dari keduanya — core MASQUE Diniboy yang kecil dan terpisah, UI/UX George yang disukai, ditulis ulang sebagai GUI Rust native Linux. Rust dipilih karena checker-nya di awal (borrow checker, `match` exhaustive, `Result` wajib ditangani) membuat kesalahan AI ketahuan saat compile, bukan saat runtime — dengan konsekuensi ukuran binary yang diatur lewat budget di §9.

## 2. Tujuan

1. Aplikasi desktop Linux (CachyOS/Wayland terlebih dahulu) untuk WARP gratis via MASQUE, dengan UI setara pengalaman George: onboarding, home Connect/Disconnect, mode VPN (TUN) dan Proxy, settings, diagnostics.
2. Mode Proxy (SOCKS5/HTTP) bekerja tanpa root; mode TUN bekerja lewat helper privileged polkit dengan cleanup route/DNS yang terjamin.
3. Build sepenuhnya di GitHub Actions agar SSD root 128 GB dan PC 30W BlueHat tidak menanggung folder `target/` Cargo (2–6 GB) dan panas build Rust.
4. Setiap langkah terlacak di git dengan tag per milestone sehingga rollback selalu satu perintah.
5. Versi dev sengaja **tanpa kompresi/optimasi ukuran** (simbol utuh, backtrace terbaca) agar AI dan manusia bisa mendiagnosis error; kompresi (strip, LTO, dll.) hanya diterapkan pada build release setelah semua gate verifikasi hijau.

## 3. Non-Tujuan (v1)

- Bukan fork Flutter George; tidak memelihara agent/engine/manifest George.
- Tidak menulis ulang protokol MASQUE di Rust; Rust tidak menyentuh kriptografi MASQUE.
- Fitur George berikut **ditunda** (bukan v1): chain proxy, VPN Gate, Proton VPN, scenarios, per-app proxy, geo-direct, ZeroTrust UI. Alasan: core Diniboy tidak menyediakannya dan v1 harus membuktikan TUN/DNS dulu.
- Windows/macOS/Android bukan target v1 (arsitektur tidak boleh menghalanginya, tapi tidak diuji).
- Bukan pengganti Throne untuk akun Xray berbayar; produk ini khusus WARP gratis.

## 4. Pengguna & Kebutuhan

Pengguna utama: BlueHat (CachyOS, Wayland, Ryzen 3 3200G, RAM 1×16 GB, iGPU Vega 8, SSD root 128 GB, HDD storage 500 GB, PC dibatasi 30W). Pengguna sekunder: pengguna Arch/CachyOS lain dengan masalah yang sama (AppImage George tidak jalan, DNS `foreign` ditolak).

Kebutuhan yang dinyatakan BlueHat:
- UI seperti George (disukai tampilannya).
- Tracking git untuk rollback mudah.
- Build via GitHub Actions untuk mengatasi storage.
- Utamakan Linux (CachyOS).
- Dev tanpa kompresi agar AI tahu kesalahannya; setelah semua OK baru kompresi.
- Sebelum perubahan sistem sensitif (route/DNS/firewall), fungsi, risiko, backup, dan cara kembali harus jelas.

## 5. Referensi UI George — yang Diadopsi

Dari source `apps/usque_gui/lib/screens/` George (terverifikasi 9 Desember 2026), layar yang diadopsi untuk v1:

| Layar George | Adopsi v1 | Catatan |
|---|---|---|
| `onboarding_screen.dart` (4 step) | Ya | 4 langkah: sambutan/terms, izin & install helper, register WARP, selesai. Step izin diadaptasi: polkit helper, bukan manifest George. |
| `home_screen.dart` + `widgets/home/*` (hero, details, traffic, local proxies) | Ya | Hero Connect/Disconnect besar, status, mode VPN/Proxy, traffic naik/turun, alamat proxy lokal, kill switch status. |
| `settings_screen.dart` | Ya | Bahasa (Indonesia/Inggris), tema gelap/terang, autostart, tray. |
| `advanced_settings_screen.dart` (MTU, DNS v4/v6, transport) | Ya | MTU, DNS, transport QUIC vs HTTP/2, endpoint, port proxy. |
| `diagnostics_screen.dart` | Ya | Stage kegagalan terbaca manusia, export diagnostic bundle (tanpa secret), log. |
| `profiles_screen.dart` | Sederhana | Satu profil aktif di v1; multi-profil ditunda. |
| `proxy_screen.dart` | Ya (digabung Home) | Toggle SOCKS5/HTTP, bind address, port, auth opsional. |
| `network_quality_screen.dart` | Ditunda ke v1.1 | Ping/latensi dasar masuk Home; halaman kualitas penuh menyusul. |
| `about_screen.dart` | Ya | Versi, lisensi MIT Diniboy + atribusi UI George, disclaimer tidak resmi. |
| chain/vpngate/scenario/per-app/geo | Tidak (non-tujuan) | Lihat §3. |

Prinsip visual: ikuti hierarki George (hero di tengah, kartu status, navigasi samping/bawah sederhana), tema gelap default, ikon dari aset branding George hanya bila lisensinya mengizinkan (MIT, pertahankan atribusi); bila ragu, gambar ulang ikon sederhana sendiri.

## 6. Arsitektur

```
┌────────────────────────────────────────────────────────┐
│ usque-gui (Rust, egui/glow, user biasa)                │
│  UI George-style · state machine · log viewer          │
│  spawn/monitor core · bicara ke helper via socket      │
└───────┬──────────────────────────────┬─────────────────┘
        │ subprocess + status JSON     │ Unix socket (JSON)
┌───────▼────────────────┐   ┌─────────▼──────────────────┐
│ usque core (Go fork)   │   │ usque-helper (Rust, root   │
│ register/enroll/socks/ │   │ via polkit, systemd)       │
│ http-proxy/nativetun   │   │ route endpoint + default   │
│ MASQUE QUIC / HTTP2    │   │ DNS per-link resolvectl    │
│ config.json (0600)     │   │ journal pemulihan, cleanup │
└────────────────────────┘   └────────────────────────────┘
```

### 6.1 Core Go (fork Diniboy)
- Fork `Diniboy1123/usque` MIT; pertahankan `LICENSE.md` dan copyright Diniboy1123.
- Patch seminimal mungkin, masing-masing commit terpisah agar mudah di-rebase ke upstream:
  1. **Status mesin:** mode tunnel menulis status JSON per baris ke stdout (atau socket lokal): `{"event":"connected","mode":"nativetun","iface":"tun0","ipv4":"...","ipv6":"...","endpoint":"162.159.198.1"}` dan `disconnected`/`error` dengan kode. GUI tidak boleh menebak status dari teks log bebas.
  2. **Path config XDG:** default `~/.config/usque-gui/config.json` bila `-c` tidak diberikan (tetap hormati `-c`).
  3. **Redaksi log:** `private_key`, `license`, `access_token` tidak pernah ditulis ke log/status.
- Tanpa patch protokol. Bila patch status ditolak upstream, patch tetap hidup di fork sebagai commit terpisah.
- Alternatif yang dipertimbangkan dan ditolak untuk v1: embed core sebagai library Go di dalam GUI Go (satu bahasa). Ditolak karena GUI Rust dipilih demi checker; IPC subprocess + JSON cukup dan batasnya bersih.

### 6.2 GUI Rust
- egui/eframe renderer **`glow`** (bukan `wgpu`, demi ukuran binary), satu binary. Backend jendela dipilih sebelum `run_native`: sesi Wayland yang punya XWayland (`WAYLAND_DISPLAY` + `DISPLAY`) menjalankan GUI lewat backend X11 (menghapus `WAYLAND_DISPLAY`/`WAYLAND_SOCKET` dari env proses sebelum `run_native`, karena winit 0.30 memilih backend dari env itu dan `WINIT_UNIX_BACKEND` sudah dihapus sejak winit 0.29 — terbukti 10 Desember 2026: env lama diabaikan, jendela tetap Wayland native dan tidak ditemukan di pohon X11) agar hide-to-tray benar-benar meng-unmap jendela dari panel — `set_visible` winit adalah no-op di Wayland ("Not possible on Wayland"; terbukti di KDE Wayland BlueHat 10 Desember 2026: X hanya minimize, entri panel tetap ada, tray tidak bisa unminimize). Override `USQUE_NATIVE_WAYLAND=1` memaksa Wayland native (hide = minimize). Wayland tanpa XWayland memakai native + minimize dengan log jujur. Keputusan backend adalah fungsi murni teruji di `usque_logic::tray::choose_backend`; log startup GUI mencatat backend + konsekuensinya.
- State machine eksplisit, exhaustive:
  `Disconnected | Registering | Connecting{mode} | Connected{mode,since} | Disconnecting | Error{stage,detail} | CleanupFailed{detail}`.
  Setiap transisi hanya lewat satu fungsi `transition()`; `match` tanpa wildcard untuk state.
- GUI tidak pernah jalan sebagai root dan tidak pernah meminta password sudo di terminal; kebutuhan root hanya lewat helper polkit.
- Tray icon (StatusNotifier) dan notifikasi desktop; autostart opsional via `.desktop` di `~/.config/autostart`.
- Semantik keluar (keputusan BlueHat, 9 Desember 2026; diimplementasikan M2.2/F19): tombol X menyembunyikan jendela ke tray (proses GUI + tray tetap hidup, TUN/proxy tetap jalan, dibuka lagi dari tray/klik ikon). Tanpa StatusNotifier host, tray tidak tersedia dan X menutup proses seperti semula (daemon helper tetap persisten; GUI berikutnya mengadopsi sesi via sinkronisasi startup) — degradasi dicatat di log GUI. Menu tray **Stop & Keluar** bersifat absolut: putuskan TUN/proxy (stop + cleanup terverifikasi) lalu keluar proses; bila CleanupFailed, jendela ditampilkan dengan error dan proses TIDAK keluar. Menu tray **Putuskan** menghentikan TUN/proxy tanpa menutup GUI. Fallback CLI: `usque-gui --stop` (stop TUN lewat helper; kode 0 bersih/2 cleanup gagal/1 tak terjangkau) dan `--status` — hanya untuk TUN helper; mode Proxy berhenti saat proses GUI ditutup.
- Protokol helper (amendemen 10 Desember 2026, bukti Tes 1): `start_tun` asinkron — helper membalas segera `{ok:true,state:"starting",stage:"start"}` dan menjalankan polkit→konflik→snapshot→journal→spawn→apply→verifikasi di thread start; hasil akhir dibaca via polling `status` (stage per tahap: polkit/konflik/snapshot/journal/spawn/apply/verifikasi; kegagalan polkit = Error stage polkit via status). `stop_tun` saat Starting menunggu thread start selesai (join) lalu cleanup. GUI menunggu connected maks 120 detik; skrip tes mempolling status maks 180 detik.
- Bahasa UI: Indonesia default, Inggris tersedia.
- Proxy sistem (F18, M2.1): checkbox di layar Proxy (dicerminkan di Home). Keselamatan sekelas journal TUN pada skala user: snapshot GNOME/KDE ditulis atomik ke `~/.config/usque-gui/system-proxy-backup.json` sebelum apply pertama; backup hanya dihapus setelah perintah restore sukses; apply gagal di tengah di-rollback; backup yang tertinggal saat GUI dibuka (sesi sebelumnya crash/kill) dipulihkan otomatis (stale-restore) kecuali state memang Connected{Proxy}. Env shell global tidak disentuh. Diagnosa F17 tetap memakai SOCKS apa pun tipe proxy terpilih.

### 6.3 Helper privileged (Rust)
- Binary terpisah `usque-helper`, diinstall ke `/usr/lib/usque-gui/usque-helper`, dijalankan systemd sebagai root, diotorisasi polkit action `id.bluehat.usque-gui.helper` (auth_admin_keep untuk start/stop TUN).
- Otorisasi sekali (F20, keputusan BlueHat 10 Desember 2026): install memasang rule `/etc/polkit-1/rules.d/49-usque-gui.rules` (dirender dari `packaging/polkit/49-usque-gui.rules.in`, username penginstall tervalidasi `^[a-z_][a-z0-9_-]*$`) yang mengembalikan `polkit.Result.YES` hanya untuk action helper + user tersebut + sesi lokal aktif. Sesudah install, connect/stop TUN tanpa prompt password (password hanya sekali saat install). Konsekuensi keamanan dinyatakan jujur di skrip install: proses apa pun sebagai user itu di sesi lokal aktif bisa mengendalikan TUN lewat helper; helper tetap memvalidasi peer UID + enum tertutup, setara model privilege sekali-pasang Throne (setcap). Cara kembali ke prompt: install `--prompt-polkit` atau hapus file rule; uninstall menghapus rule + backup-nya. Helper/GUI tidak berubah: pkcheck tetap dipanggil, rule membuatnya lolos seketika.
- Tugasnya hanya empat:
  1. **Snapshot** state awal: `ip route`, `ip -6 route`, gateway fisik, `resolvectl status`, link DNS. Tulis journal pemulihan ke `/var/lib/usque-gui/journal.json` sebelum mengubah apa pun.
  2. **Apply:** host route endpoint (`<endpoint>/32` dan v6 bila ada) lewat gateway fisik, default route lewat TUN, DNS per-link via `resolvectl dns <tun> 1.1.1.1 1.0.0.1` + `resolvectl domain <tun> ~.`. **Tidak pernah menimpa `/etc/resolv.conf`** dan tidak menolak mode `foreign` — justru mode itu yang harus didukung (pelajaran stage 2 George).
  3. **Cleanup:** hapus route/DNS yang dipasang, pulihkan snapshot, hapus journal. Cleanup wajib jalan pada disconnect normal, core crash, GUI crash, helper restart (baca journal), dan shutdown.
  4. **Kill switch (opsional, default OFF) — resmi v1.1, bukan M2:** bila diaktifkan, nftables table khusus `usque_gui` memblokir egress non-TUN selama TUN aktif; path nft di-resolve saat runtime (`/usr/bin/nft` di Arch merged-usr), bukan hardcode `/usr/sbin/nft`. M2 membuktikan TUN/cleanup/conflict dulu; kill switch menyusul setelah TUN stabil.
- Helper men-spawn core `nativetun` sebagai root (TUN butuh root; GUI tetap user biasa dan tidak pernah sudo). Core untuk mode proxy tetap di-spawn GUI sebagai user biasa.
- Helper memvalidasi pemanggil (UID dari socket peer credentials), hanya menerima perintah dari enum tertutup, dan tidak menerima path/argumen bebas dari GUI.
- Deteksi konflik (generik, tanpa asumsi produk tertentu): bila ada TUN/VPN lain yang aktif — terdeteksi dari interface `tun`/`tap` UP selain `usque0` atau default route lewat device TUN — helper menolak StartTun dengan pesan menyebut interface terdeteksi, bukan menimpa route. Repo ini publik dan tidak semua pengguna memakai produk VPN yang sama, jadi deteksi tidak boleh menghardcode nama interface produk tertentu.

### 6.4 Config & secret
- `~/.config/usque-gui/config.json` izin `0600`, direktori `0700`.
- UI tidak pernah menampilkan `private_key`/`access_token`/`license`; export backup adalah salinan file dengan peringatan eksplisit, bukan teks di layar.
- `.gitignore` wajib mengecualikan `config.json`, `*.toml` akun, diagnostic bundle, dan folder `target/`.

## 7. Kebutuhan Fungsional

| ID | Kebutuhan | Prioritas |
|---|---|---|
| F1 | Onboarding 4 langkah: terms → cek/install helper (polkit) → register WARP → selesai | Must |
| F2 | Register: buat akun WARP via core `register`, simpan config 0600, tampilkan status tanpa secret | Must |
| F3 | Enroll/refresh config dengan backup otomatis sebelum menimpa | Should |
| F4 | Mode Proxy SOCKS5 (default bind `127.0.0.1:1080`, bisa diubah, auth opsional) tanpa root | Must |
| F5 | Mode Proxy HTTP CONNECT (default `127.0.0.1:8000`) tanpa root | Should |
| F6 | Mode L4 SOCKS/HTTP (TCP-only) sebagai opsi hemat resource | Should |
| F7 | Mode TUN: connect/disconnect via helper, route + DNS per-link, cleanup terjamin | Must |
| F8 | Transport QUIC default, fallback HTTP/2 (`--http2`) otomatis ditawarkan bila QUIC gagal | Must |
| F9 | Home: hero Connect/Disconnect, mode, status stage, traffic, proxy lokal, kill switch status | Must |
| F10 | Settings: MTU, DNS v4/v6, transport, endpoint, port proxy, autostart, tray, bahasa, tema | Must |
| F11 | Diagnostics: stage kegagalan terbaca, log viewer, export bundle tanpa secret | Must |
| F12 | Deteksi TUN/VPN lain yang aktif (generik, tanpa asumsi produk tertentu) dan penolakan StartTun dengan pesan menyebut interface terdeteksi | Must |
| F13 | Kill switch nftables opsional, default OFF — resmi v1.1 (bukan M2) | Could (v1.1) |
| F14 | Pemeriksaan `warp=on` via `https://www.cloudflare.com/cdn-cgi/trace` setelah connect | Must |
| F15 | Notifikasi desktop saat connect/disconnect/error | Should |
| F16 | Field SNI bug di Advanced Settings: domain SNI kustom untuk koneksi luar MASQUE (`--sni-address`), kosong = SNI default; wajib untuk jalur kuota aplikasi | Must |
| F17 | Diagnosa otomatis: coba berurutan QUIC default → HTTP/2 default → HTTP/2 + SNI kandidat → QUIC + SNI kandidat (port 443/8443/4443), simpan winner (transport/port/endpoint/SNI) dan pakai untuk connect berikutnya | Must |
| F19 | Tray StatusNotifier (ksni): X menyembunyikan jendela ke tray (TUN/proxy tetap jalan) — di backend X11/XWayland jendela benar-benar hilang dari panel (unmap), di Wayland native hide memakai minimize; backend XWayland dipilih default bila tersedia, override `USQUE_NATIVE_WAYLAND=1`; menu Buka/Putuskan/Stop & Keluar dengan Stop & Keluar absolut (putuskan + cleanup terverifikasi, CleanupFailed = tampilkan jendela dan jangan keluar); ikon per state digambar dari kode; tanpa host tray GUI tetap normal dan X menutup proses (daemon persisten). CLI fallback `usque-gui --stop`/`--status` untuk TUN helper | Must (M2.2) |
| F20 | Otorisasi sekali (tanpa prompt berulang): install memasang rule polkit `/etc/polkit-1/rules.d/49-usque-gui.rules` dari template `packaging/polkit/49-usque-gui.rules.in` — YES hanya untuk action helper + username penginstall (tervalidasi `^[a-z_][a-z0-9_-]*$`, dari `$SUDO_USER`/`--user`) + sesi lokal aktif; sesudah install connect/stop TUN tanpa password. Keamanan dinyatakan di skrip install (proses user tersebut bisa mengendalikan TUN; helper tetap validasi peer UID + enum tertutup). Kembali ke prompt: `--prompt-polkit` saat install atau hapus rule; uninstall menghapus rule + backup-nya. Verifikasi install best-effort via `runuser`+`pkcheck` (peringatan jelas bila konteks sesi berbeda, tidak menggagalkan install) | Must (M2.3) |
| F21 | Wizard first-run (onboarding selaras George, 6 langkah): Intro (nama + non-afiliasi Cloudflare) → Izin (mode Proxy tanpa izin; TUN = izin helper root sekali via pkexec install `--yes`, penolakan tidak mengunci — beralih Proxy lanjut) → Ketentuan (checkbox persetujuan ToS + privasi Cloudflare dengan tautan; gerbang keras, resume tanpa persetujuan kembali ke Ketentuan) → Identitas (Register gratis / Register + license key WARP+ via `account set` sesudah register, validasi format `xxxxxxxx-xxxxxxxx-xxxxxxxx` / Zero Trust ditampilkan belum didukung; fase submitting/reconciling/ready/interrupted/failed dengan Periksa hasil sebelum Register lagi + peringatan akun kedua; akun tersimpan valid → Lanjut dengan akun tersimpan) → Pengaturan (SNI bug placeholder contoh, transport HTTP/2 bawaan, tipe proxy + port, validasi settings) → Tes (connect + trace warp aktif, atau lewati). Progres langkah x dari 6 + Berikutnya; langkah tersimpan persisten (`wizard_step` + `terms_accepted`) untuk resume; user existing (registered, settings lama tanpa field) tidak diganggu; env uji `USQUE_WIZARD=1` memaksa tampil. Logika murni `usque_logic::wizard` (gerbang, resume, fase, validasi lisensi, config valid) teruji unit | Must (M3) |
| F22 | Uninstall bersih dari GUI: tombol "Uninstall Usque" di Pengaturan dengan konfirmasi dua langkah yang menyebut persis yang dihapus (daemon helper, unit systemd, policy + rule polkit, binary terpasang, tautan) dan pilihan terpisah "hapus juga config & akun WARP tersimpan" (bawaan tidak). Urutan murni `usque_logic::uninstall::plan_uninstall`: sesi aktif berhenti + cleanup terverifikasi dulu (gagal cleanup = uninstall batal), lalu pkexec skrip uninstall `--yes`; skrip tidak ditemukan = perintah manual + salin; config dihapus hanya sesudah uninstall helper sukses dan hanya bila dicentang. Selesai: ringkasan + tombol Keluar | Must (M5-prep) |
| F23 | Indikator trafik di Beranda saat terhubung: TUN membaca counter `/sys/class/net/usque0/statistics/{rx,tx}_bytes` tiap ±1 detik (laju unduh/unggah + total sesi + sparkline 60 sampel; logika murni `usque_logic::traffic`), tray tooltip menyertakan laju TUN. Proxy: core tanpa counter, ditampilkan jujur "trafik per-byte tidak tersedia di mode proxy" + indikasi aktivitas dari trace berkala ringan ±10 detik (status warp + latensi; kegagalan trace tidak memutus sesi) | Must (M5-prep) |
| F24 | Log diagnostik berlevel Error/Warning/Info/Debug (`usque_logic::log`): log UI (tombol X, tray, hide/show, backend) = Debug, stage helper/koneksi = Info, lisensi ditolak = Warning, kegagalan state = Error. Filter checkbox per level; bawaan release hanya Error+Warning+Info, dev semua. Area log TextEdit multiline read-only dalam ScrollArea (seleksi drag mengikuti scroll, select-all utuh) + gulir otomatis yang bisa dimatikan + Salin semua + Ekspor log ke file (~/Downloads atau home, path ditampilkan). Redaksi rahasia berlaku semua level dan ekspor | Must (M5-prep) |
| F25 | Akun & Profil seperti George: banyak akun WARP (gratis / WARP+ via `account set` / Zero Trust via `register --jwt`; license & JWT sekali pakai, tidak disimpan, ter-redaksi termasuk JWT telanjang) dan banyak profil jaringan (Settings per profil: SNI bug, transport, endpoint, port, mode, proxy, DNS, winner diagnosa). Store `profiles.json` {accounts, profiles, active_profile_id}; config core per akun `accounts/<id>/config.json` (0600, folder 0700). Migrasi layout lama: akun "Akun utama" menunjuk `config.json` existing (file tidak dipindah) + "Profil utama" dari settings.json, user lama tidak kehilangan apa pun. Validasi murni `usque_logic::profiles`: nama unik case-insensitive, hapus akun terblokir bila dipakai profil (profil disebut), profil terakhir tidak bisa dihapus, ganti profil saat sesi aktif = konfirmasi putus dulu. GUI: pemilih profil di Beranda, layar "Akun & Profil" (tambah/register/impor config/ganti nama/hapus akun; tambah/duplikat/ganti nama/hapus/jadikan aktif profil), editor Pengaturan per profil dengan label profil yang diedit, wizard Identitas membuat akun+profil pertama dan Zero Trust kini jalur nyata (field JWT). Panduan enrollment Zero Trust (m7): field Nama tim menerima nama polos (-> <nama>.cloudflareaccess.com), host penuh, atau URL penuh (normalisasi murni normalize_team_domain teruji); tombol Dapatkan token membuka https://<host>/warp via xdg-open (gagal -> URL + tombol salin), lalu fokus ke field JWT + pengingat token berumur singkat; panduan 3 langkah ringkas dengan perintah console resmi core (tombol salin); register cukup JWT valid tanpa nama tim; kegagalan register Zero Trust terklasifikasi (kedaluwarsa/token tidak valid) menampilkan saran ambil token baru, connect Proxy/TUN memakai config+settings profil aktif (helper menerima config_path per request), submenu Profil radio di tray + nama profil di tooltip. Callback otomatis (m8): sesudah login SSO browser diarahkan ke `com.cloudflare.warp://<team>.cloudflareaccess.com/auth?token=<JWT>`; handler `x-scheme-handler/com.cloudflare.warp` (`usque-gui --zt-callback %u`) menangkapnya dengan validasi ketat meniru George (scheme/host/path persis, tepat satu token tidak kosong, tanpa userinfo/port/fragment, ≤64 KiB, hanya diterima bila sesi enrollment menunggu tim yang sama — state `zt-pending.json` 0600, TTL 10 menit). GUI mendaftarkan handler per-user sendiri saat Dapatkan token ditekan (best-effort) dan skrip install memasang versi sistem + default untuk user penginstall; scheme sama dengan klien WARP resmi, handler default hanya sesi user tersebut. GUI berjalan: token diserahkan lewat file handoff `zt-token.txt` (atomik 0600), watcher 300 ms mengisi field JWT + menampilkan jendela + fokus Register, token tidak masuk log (hanya panjangnya). GUI tidak berjalan: handler membuka GUI dengan token terisi. Panduan manual perintah console tetap fallback. Amendemen m9 (temuan lapangan m8, 11 Desember 2026): register Zero Trust wajib diikuti core `enroll` (register --jwt saja tidak mendaftarkan device key; handshake ditolak "unknown certificate"/key mismatch) — alur tambah akun + wizard menjalankan enroll sesudah register sukses (nama device = nama akun tersanitasi), kegagalan enroll menandai akun belum valid (`Account.enrolled`, akun ZT lama terbaca belum enrolled), tombol "Perbarui enrollment" di daftar akun, connect profil ZT belum enrolled menjalankan enroll dulu lalu connect menyusul. Klasifikasi error connect murni `usque_logic::connect_error`: key mismatch pada akun ZT = enrollment belum lengkap (pesan mengarah ke Perbarui enrollment), pada akun personal = transien anycast. Diagnosa profil ZT menambahkan kandidat SNI cloudflareaccess.com. Amendemen m10 (temuan lapangan m9, 11 Desember 2026): enroll saja tidak cukup — ZT tetap gagal karena GUI memaksa endpoint personal 162.159.198.2 + SNI bug ke node tenant personal. Model George (usque-app registration.rs): endpoint ZT dari peers enroll di 162.159.197.0/24 (IPv6 2606:4700:102::/48), SNI khusus zt-masque.cloudflareclient.com. Bukti lapangan penentu: George mobile connect ZT dengan akun + H2 + bug host SNI yang sama — penentunya endpoint IP. Implementasi: sesudah enroll, GUI membaca endpoint_v4 config akun (validasi murni rentang 197, pesan jelas bila tidak ada -> enroll ulang), menulis endpoint_h2_v4 (+endpoint_h2_v6 bila v6 ZT valid) ke config akun, endpoint profil ZT diisi IP yang sama (route /32 helper = IP yang di-dial core). Urutan percobaan connect ZT: (1) endpoint ZT + SNI bug profil (kombinasi terbukti George mobile), (2) fallback endpoint ZT + SNI zt-masque.cloudflareclient.com; winner tersimpan ke profil dengan pemberitahuan jujur SNI yang dipakai (kuota aplikasi mungkin/mungkin tidak terkonversi). Diagnosa ZT urutan sama di endpoint ZT. Stop paksa: helper stop terbatas total 10 dtk (cancel + tunggu thread start maks stop_wait, lalu cleanup darurat journal: SIGTERM grace SIGKILL core, plan cleanup, verifikasi route; thread start terlambat memeriksa cancel sebelum tiap perintah apply dan tidak menghidupkan TUN lagi; perintah sistem helper terbatas 5 dtk); GUI timeout disconnect 20 dtk mengirim stop ulang + status, 10 dtk berikutnya tombol Paksa berhenti (stop+status; helper tidak menjawab = Error dengan saran systemctl restart usque-helper, tidak pernah stuck Disconnecting tanpa jalan keluar); log Info tiap tahap stop. Register adalah operasi akun terpisah dari state machine sesi (tidak ada transisi StartRegister; register saat Connected tidak mengganggu sesi). Ganti profil: terkonfirmasi -> pending, dieksekusi saat Disconnected; Disconnect idempoten di state machine + GUI (stop worker tidak ganda); timeout disconnect 20 dtk -> query status helper, sesi sudah hilang = paksa Disconnected lokal dengan Warning jujur. Helper: stop saat Starting membatalkan spawn-wait via flag cancel (core dibunuh cleanup start yang gagal) lalu cleanup, bukan menunggu deadline connect; error core identik berulang di spawn-wait didedupe (sekali + ringkasan "berulang N kali"). Token callback identik berulang didedupe per sesi (hash token terakhir; duplikat hanya Debug) | Must (M6-prep) |
| F26 | Auto-reconnect watchdog kesehatan koneksi (laporan lapangan BlueHat 15 Desember 2026: status Terhubung + trafik kecil beberapa byte tetapi web hanya berputar; putus-hubung manual memperbaikinya). Health check trace berkala saat Connected (TUN trace langsung, Proxy trace via proxy) tiap 5 detik timeout 3 detik; 2 gagal beruntun -> reconnect (deteksi terburuk ±13 detik). Jalur cepat stall: sampler trafik TUN 1 detik, tx bertambah tetapi rx nyaris nol (<1 KB) selama 5 detik -> trace saat itu juga; trace gagal -> reconnect segera (deteksi ±8 detik); satu trace gagal sesaat tanpa stall tidak memicu reconnect (anti false-positive). Reconnect = putuskan sesi (cleanup jalur disconnect existing) lalu hubungkan profil aktif yang sama; backoff antar percobaan 5/15/30/60 detik, maksimum 5 percobaan, warp aktif lagi mereset counter, habis percobaan berhenti dengan pemberitahuan jelas (tidak loop). Pengaman: Putuskan manual/ganti profil/wizard/uninstall/CleanupFailed membatalkan/tidak memicu reconnect; jaringan fisik hilang (tidak ada default route fisik di /proc/net/route selain usque0) menunda reconnect tanpa menghabiskan percobaan. Toggle global "Auto-reconnect saat koneksi macet" di Pengaturan (ProfileStore.auto_reconnect, bawaan aktif, store lama terbaca aktif); indikator Beranda "Koneksi macet terdeteksi, menyambung ulang (percobaan N)…" + tombol batal; log Info deteksi/percobaan/hasil, Debug trace sehat rutin. Keputusan murni `usque_logic::watchdog` (Healthy/Suspect/Reconnecting/Backoff/Exhausted) teruji; probe di thread pekerja, GUI tersembunyi hanya dibangunkan kejadian berarti (anti remap XWayland m4). Amendemen 31 Desember 2026 (laporan lapangan: hampir selalu reconnecting termasuk di tengah game, false-positive di hotspot jitter) dirilis patch v0.1.7: sensitivitas di Pengaturan (ProfileStore.auto_reconnect_sensitivity), Santai bawaan termasuk store lama — veto trafik sehat (rx rata-rata 10 detik >32 KB/dtk memveto kegagalan trace + reset counter), trace berkala 10 detik timeout 5 detik perlu 3 gagal beruntun + trafik rendah, jalur stall diperketat (stall 10 detik + 2 trace konfirmasi gagal berjarak 3 detik), cooldown 5 menit sesudah satu auto-reconnect sukses yang hanya ditembus macet keras (rx nol total 15 detik + tx bertambah + trace gagal), log Info alasan tiap keputusan reconnect (gagal N, rx rata-rata, stall detik) + Debug tiap veto; Cepat = angka lama v0.1.4 tanpa veto/cooldown. Toggle on/off tetap. Update v0.1.6->v0.1.7 via OTA sekalian bukti OTA penuh pertama | Must (M7-prep) |
| F27 | Update OTA + perbaikan 3 bug lapangan (16 Desember 2026): (1) beda versi paket berjalan vs komponen terpasang tidak diam-diam — install mencatat /usr/lib/usque-gui/VERSION + helper status melaporkan version; GUI membandingkan (keputusan murni usque_logic::update::installed_version_decision, instalasi lama tanpa VERSION terdeteksi), Beranda menampilkan pemberitahuan + tombol Perbarui komponen terpasang, terpasang lebih baru tidak di-downgrade diam-diam. (2) Uninstall/install dari layout apa pun: install memasang skrip+packaging ke /usr/share/usque-gui + discovery ke sana (exe /usr/lib/usque-gui), GUI menyematkan skrip+packaging (include_str/include_bytes) dan men-stage dari sematan bila disk gagal; pesan manual hanya bila kedua lapis gagal dengan path absolut. (3) Single-instance: flock+socket Unix $XDG_RUNTIME_DIR/usque-gui.sock (fallback config), instance kedua mengirim show lalu keluar tanpa tray baru, token --zt-callback diteruskan ke instance berjalan, socket basi diambil alih, restart OTA menunggu kunci lepas (USQUE_INSTANCE_RESTART). OTA: Pengaturan > Update, Periksa update (sejak v0.1.6 tanpa API GitHub: versi dari redirect releases/latest, catatan dari feed atom, asset deterministik diverifikasi HEAD; API tanpa auth 60/jam per IP kena 403 di egress WARP bersama), info versi/catatan, Install/Tetap di versi ini (dismissed tersimpan), progress unduh, verifikasi SHA256 asset .sha256 sebelum apa pun diganti/dijalankan (SHA-256 murni teruji vektor), URL+redirect hanya github.com + host asset GitHub (objects/release-assets.githubusercontent.com), AppImage diganti atomik, komponen via staging+pkexec password sekali, tombol Restart sekarang (GUI saja; TUN aktif tidak diputus, daemon menjaga sesi dan GUI baru mengadopsi; proxy berhenti jujur). Toggle periksa otomatis saat start bawaan mati, hanya cek+beri tahu. Alur TUN aktif (keputusan keamanan): unduh+verifikasi selagi terhubung -> dialog konfirmasi menyebut TUN diputus sebentar -> putuskan cleanup terverifikasi -> update komponen+GUI -> sambung kembali profil sama otomatis -> laporkan tiap tahap; reconnect gagal = error jujur + Hubungkan manual, tidak diklaim sukses. Opsi sekunder Update GUI saja komponen nanti. Komponen tidak diperbarui di tengah TUN aktif (state sesi+journal helper, risiko cleanup/orphan, core lama sampai reconnect) — alasan tertulis di dialog + README. Dirilis patch v0.1.5 | Must (M8-prep) |
| F18 | Proxy sistem (checkbox): saat tercek dan mode Proxy terhubung, arahkan proxy sistem (GNOME gsettings / KDE kioslaverc) ke proxy lokal sesuai tipe (SOCKS5 → field socks; HTTP → field http+https); snapshot nilai lama ke `system-proxy-backup.json` sebelum apply pertama, restore saat uncek/disconnect/error, dan stale-restore saat startup bila backup tertinggal dari crash. Pilihan tipe proxy HTTP (default sejak M2.2 — lebih banyak aplikasi mendukung HTTP; TCP saja) atau SOCKS5 (mendukung UDP) via perintah core `http-proxy`; settings lama dengan nilai eksplisit dipertahankan, field absen terbaca HTTP; ganti tipe saat terhubung me-restart core + re-apply | Must (M2.1, default HTTP M2.2) |

## 8. Kebutuhan Non-Fungsional

- **Platform:** CachyOS/Arch x86_64, Wayland dan X11, systemd, NetworkManager + systemd-resolved (termasuk `ResolvConfMode: foreign`), iproute2, polkit, nftables (hanya untuk kill switch).
- **Kinerja:** GUI idle < 1% CPU; traffic counter update 1 detik; connect proxy < 5 detik pada jaringan normal (target, bukan jaminan — tergantung jaringan).
- **Keamanan:** helper root permukaan sekecil mungkin; tidak ada shell bebas; validasi input enum; journal pemulihan; secret tidak masuk log/git/diagnostic.
- **Privasi:** tidak ada telemetri; satu-satunya request jaringan adalah WARP MASQUE dan cek trace Cloudflare atas aksi pengguna.
- **Aksesibilitas:** navigasi keyboard penuh, kontras tema gelap/terang layak, teks dapat diskalakan.

## 9. Budget Ukuran & Profil Build

Konsekuensi Rust adalah binary bengkak; budget ini adalah pagarnya. CI gagal bila budget terlampaui.

| Komponen | Budget release (stripped) |
|---|---|
| `usque-gui` (egui glow) | ≤ 8 MiB |
| `usque-helper` | ≤ 2 MiB |
| `usque` core Go (`-ldflags="-s -w"`) | ≤ 18 MiB |
| Total paket terinstall | ≤ 25 MiB |

Referensi terukur: egui stripped 10,5 MiB dan iced 8,5 MiB pada benchmark aplikasi mini Juli 2026 tanpa tuning LTO; `glow` mengurangi ukuran signifikan dibanding `wgpu`; `strip` memangkas 50–70%, LTO 10–20%, `codegen-units=1` 5–10%, `panic="abort"` 5–10%, `opt-level="z"` 15–40%. Budget 8 MiB untuk GUI dinilai realistis dengan profile release di bawah, dan wajib dibuktikan oleh laporan ukuran CI pada milestone pertama — bila tidak tercapai, budget direvisi secara eksplisit di PRD, bukan diam-diam dilanggar.

### 9.1 Profile DEV — tanpa kompresi (default selama pengembangan)

Tujuan: AI dan manusia melihat error apa adanya. Simbol utuh, backtrace terbaca, overflow tertangkap.

```toml
[profile.dev]
debug = 2
strip = "none"
lto = false
codegen-units = 16
panic = "unwind"
overflow-checks = true
incremental = true
```

- Build dev: `cargo build` (Rust) dan `go build` tanpa `-ldflags="-s -w"` (Go, simbol utuh, `go vet` + race detector pada test).
- Runtime dev: `RUST_BACKTRACE=1`, log level `debug`, status JSON core dicetak penuh.
- Artifact dev dari GitHub Actions diberi nama `usque-gui-dev-<sha>` dan menyertakan laporan ukuran + log test.

### 9.2 Profile RELEASE — kompresi hanya setelah semua gate hijau

Diterapkan hanya pada tag release, setelah gate §11 lulus pada commit yang sama.

```toml
[profile.release]
opt-level = "s"        # uji "z" bila budget belum tercapai; catat dampak kecepatan
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
overflow-checks = false
debug = false
```

- Go release: `CGO_ENABLED=0 go build -ldflags="-s -w"`.
- UPX **tidak** dipakai secara default (memperlambat start, memicu false-positive antivirus, menyulitkan diagnosis); hanya bila budget gagal dan dicatat sebagai keputusan eksplisit.
- Setiap release menyertakan `size-report.txt` (ukuran tiap binary sebelum/sesudah strip) dan checksum SHA256.

## 10. Git & Rollback

- Satu repo GitHub: `BlueHat358/usque-gui` (baru; bukan fork George, bukan fork Diniboy secara langsung — core Go masuk sebagai subtree/submodule? Keputusan: **fork terpisah** `BlueHat358/usque` untuk core, dan repo GUI menunjuknya sebagai git submodule yang dipin ke commit. Alasan: rebase patch core ke upstream bersih, dan rollback GUI tidak menyeret core.)
  - Alternatif submodule yang ditolak: vendor salinan core (mudah basi). Submodule dipin + Dependabot/manual bump per milestone.
- Branch: `main` (selalu hijau CI), `dev` (integrasi), `feature/<nama>`, `fix/<nama>`. Merge ke `main` hanya via PR dengan CI hijau.
- Commit: Conventional Commits (`feat:`, `fix:`, `chore:`, `docs:`), satu perubahan logis per commit.
- Tag per milestone: `m0-cli-verified`, `m1-proxy-gui`, `m2-tun-helper`, `m3-ui-parity`, `v0.1.0`, dst. Tag adalah rollback point resmi.
- Rollback:
  - Kode: `git revert <sha>` untuk commit buruk (riwayat tetap jujur); `git checkout <tag>` untuk kembali ke milestone.
  - Rilis: GitHub Release lama tetap tersedia; pengguna bisa memasang paket versi sebelumnya (`pacman -U`).
  - State sistem: helper journal (§6.3) adalah rollback runtime; uninstall mengembalikan route/DNS dan menghapus unit/polkit.
- PRD ini ikut ter-version di repo (`PRD.md`); perubahan keputusan mengubah PRD dalam commit yang sama dengan kode yang mengimplementasikannya.

## 11. GitHub Actions — Build & Gate Verifikasi

Semua build di cloud. Lokal hanya edit + `cargo check` ringan bila perlu (atau tidak sama sekali).

| Workflow | Trigger | Isi | Artifact |
|---|---|---|---|
| `ci.yml` | push & PR | container `archlinux:latest`; pacman deps; `cargo check --all-targets`, `cargo clippy -- -D warnings`, `cargo test`, `go vet ./...`, `go test ./...`, `gofmt -l` | log saja |
| `build-dev.yml` | push ke `dev`, manual | profile DEV (§9.1) tanpa strip/LTO; laporan ukuran; `cargo-bloat` ringkas | `usque-gui-dev-<sha>.tar.zst` |
| `build-release.yml` | tag `v*` | profile RELEASE (§9.2); size budget gate §9; PKGBUILD build via makepkg; AppImage opsional (appimagetool hasil extract, tanpa FUSE) | paket `.pkg.tar.zst`, AppImage, `SHA256SUMS`, `size-report.txt` |

Pelajaran build Arch sebelumnya yang wajib masuk workflow:
- Dependensi container via **pacman**, termasuk `unzip zip xz curl` (Flutter dulu gagal tanpanya; Rust/Go butuh `curl`/`xz` untuk toolchain).
- appimagetool di container GitHub tidak punya `/dev/fuse`: **extract dulu** (`--appimage-extract`), jalankan `squashfs-root/AppRun`.
- Ikon desktop wajib disalin ke root AppDir dan `usr/share/icons/hicolor/256x256/apps/` atau appimagetool gagal.
- Cache: `Swatinem/rust-cache` + cache Go module; key berdasarkan `Cargo.lock`/`go.sum`.
- Pin toolchain: Rust stable dipin di `rust-toolchain.toml`, Go ≥ 1.26.3 dipin di `go.mod`/setup-go.

**Aturan gate (anti checklist tanpa bukti):** tidak ada milestone yang dinyatakan selesai tanpa bukti yang terlampir di PR/commit: output `cargo check`/`clippy`/`test` hijau, laporan ukuran, dan untuk TUN bukti tes §12. Klaim "sudah jalan" tanpa bukti dianggap belum selesai.

## 12. Rencana Tes

| Level | Tes | Bukti yang wajib ada |
|---|---|---|
| Unit Rust | state machine transitions, parsing status JSON, validasi perintah helper, journal apply/cleanup (mock `ip`/`resolvectl`) | `cargo test` hijau di CI |
| Unit Go | patch status JSON, redaksi secret, config XDG | `go test ./...` hijau |
| Integrasi proxy | jalankan core `socks`, `curl -x socks5://127.0.0.1:1080 https://www.cloudflare.com/cdn-cgi/trace` harus `warp=on` | output trace terlampir |
| Integrasi TUN (VM CachyOS) | snapshot route/DNS → connect → trace `warp=on` → DNS leak check → disconnect → route/DNS kembali persis snapshot | diff snapshot sebelum/sesudah kosong |
| Cleanup paksa | `kill -9` GUI, `kill -9` core, restart helper di tengah TUN; route/DNS harus pulih via journal | log journal + diff snapshot kosong |
| Konflik | TUN/VPN lain aktif (generik: iface tun/tap UP selain `usque0` atau default route via TUN) → StartTun harus ditolak dengan pesan menyebut interface terdeteksi dan route tidak berubah | log penolakan + diff snapshot route kosong |
| Jaringan | QUIC diblokir (simulasi) → tawaran fallback HTTP/2 bekerja; IPv6 on/off; ganti gateway Wi-Fi | log transport |
| Sleep/resume | suspend saat TUN aktif → bangun → status jujur (reconnect atau error jelas, bukan "connected" palsu) | log |
| Ukuran | size-report release vs budget §9 | `size-report.txt` |

Tes TUN hanya di VM CachyOS atau mesin BlueHat dengan snapshot + rollback siap; tidak pernah di CI publik dengan route asli.

## 13. Milestone

| Milestone | Isi | Gate keluar |
|---|---|---|
| **M0 — CLI terbukti** ✅ LULUS 9 Des 2026 | Binary usque 4.2.1 di CachyOS BlueHat; `register`; tes SOCKS; tes `nativetun` manual + route endpoint; `--http2` + SNI bug setelah QUIC/SNI default terfilter | trace `warp=on` proxy **dan** TUN manual Tahap A/B, DNS+UDP lulus, route bersih setelah cleanup — semua terpenuhi |
| **M1 — GUI proxy** | Scaffold Rust egui (glow), state machine, spawn core, status JSON patch, Home + Proxy + Settings dasar, profile DEV, CI hijau | F2, F4, F9 (proxy), F14 terbukti; laporan ukuran dev | **LULUS 9 Desember 2026:** CI Arch hijau (cargo check/clippy/test, gofmt file patch, go vet/test/build), job integrasi-proxy membuktikan register + SOCKS + trace `warp=on` dengan core terpatch, artifact dev + size-report terbit. Uji visual GUI di CachyOS BlueHat menyusul dengan persetujuannya (bukan tes TUN). |
| **M2 — TUN helper** | Helper polkit + systemd, snapshot/journal, route endpoint + default, DNS per-link, cleanup paksa, deteksi konflik TUN generik | Tes TUN + cleanup paksa + konflik §12 hijau di VM/mesin BlueHat | **LULUS 10 Desember 2026 di mesin BlueHat**: Tes 1 TUN (warp=on, UDP DNS, cleanup diff kosong), Tes 2 kill -9 (pulih 1 detik tahap A+B), Tes 3 konflik (throne-tun ditolak stage konflik, route utuh), konfirmasi GUI (Proxy+proxy sistem, TUN, tray lengkap, X hide-to-tray XWayland). Tag `m2-tun-helper` + prarilis `v0.1.0-m2`. |
| **M2.1 — Proxy sistem + tipe HTTP** | Checkbox proxy sistem GNOME/KDE dengan snapshot/backup/stale-restore (F18); pilihan tipe SOCKS5/HTTP (`http-proxy` core + `--status-json` di patch core); trace F14 per tipe; ganti tipe saat terhubung me-restart core + re-apply | Tes unit argv apply/restore per tipe + state GUI hijau di CI; bukti mesin BlueHat: Connect Proxy → cek checkbox → web terbuka lewat WARP → uncek → web kembali normal | **LULUS 10 Desember 2026** (bukti mesin BlueHat bersama gate M2). |
| **M2.2 — Tray + CLI + start asinkron** | Tray StatusNotifier ksni (ikon per state dari kode): X sembunyi ke tray, menu Buka/Putuskan/Stop & Keluar absolut, degradasi jujur tanpa host; CLI `--stop`/`--status`; default tipe proxy HTTP; `start_tun` helper asinkron + polling status (GUI 120 dtk, skrip tes 180 dtk) | Tes unit semantik tray + CLI mock socket + start asinkron helper hijau di CI; bukti mesin BlueHat: X→tray→Buka, Putuskan dari tray, Stop & Keluar dari tray bersih, `--stop` dari terminal | **LULUS 10 Desember 2026**: X hide-to-tray XWayland (unmap langsung), tray toggle/Buka/Hubungkan/Putuskan/Stop & Keluar, `--stop`/`--status`. |
| **M2.3 — Otorisasi sekali (F20)** | Rule polkit khusus user penginstall dari template packaging; install default tanpa prompt sesudahnya, `--prompt-polkit` opt-out, `--user` override; verifikasi pkcheck best-effort; uninstall mencabut rule + backup | CI: bash -n semua skrip + render rule assert; bukti mesin BlueHat: install → connect/stop TUN tanpa prompt; uninstall → privilege hilang | **LULUS 10 Desember 2026**: connect/stop TUN tanpa prompt sesudah install; uninstall mencabut rule. |
| **M3 — Paritas UI George** | Onboarding 6 langkah selaras George (F21, **selesai lebih awal 10 Desember 2026** atas permintaan BlueHat), Advanced settings (MTU/DNS/transport), Diagnostics + export bundle, tema, bahasa (tray sudah ditarik maju ke M2.2) | Perbandingan visual dengan screenshot George; F1, F10, F11 terbukti |
| **M4 — Packaging** | PKGBUILD AUR (`usque-gui`), AppImage opsional, uninstall bersih, profile RELEASE + size gate | Install/uninstall bersih di VM CachyOS segar; budget §9 tercapai | **Selesai 11 Desember 2026**: PKGBUILD + `.SRCINFO` + `usque-gui.install` di `packaging/aur/` (CI job packaging: desktop-file-validate, makepkg --printsrcinfo segar, namcap tanpa error); ikon orisinal `packaging/icons/` (SVG + PNG 256–32) + entri menu `usque-gui.desktop` terpasang skrip install dan tercabut uninstall; AppImage non-blocking di build-release; publikasi AUR menunggu akun AUR BlueHat (`packaging/aur/README-AUR.md`). Bukti install/uninstall bersih di CachyOS: uji lapangan BlueHat m5–m10 + uji AUR lokal menyusul |
| **M6-prep — Log install bersih + F25 Akun & Profil** | Uji m5 BlueHat 11 Desember 2026 lulus; permintaan: (1) output skrip install tidak lagi mencetak instruksi tes M2 (ringkasan selesai ringkas: helper aktif, status polkit, perintah uninstall) dan stdout install/uninstall di GUI dicatat level Debug kecuali hasil akhir Info/Error; (2) F25 akun + profil seperti George agar user bisa punya banyak bug host. Dirilis sebagai prarilis `v0.1.0-m6` untuk uji lapangan | Uji BlueHat: log diagnostik bersih dari instruksi tes; tambah akun (gratis/WARP+/Zero Trust/impor), buat profil SNI kedua, ganti profil terputus & saat terhubung (konfirmasi), tray submenu Profil, user lama termigrasi utuh |
| **M7-prep — F26 Auto-reconnect watchdog** | Laporan lapangan BlueHat 15 Desember 2026: koneksi kadang macet (Terhubung + trafik kecil, web berputar) dan hanya pulih sesudah putus-hubung manual; permintaan auto-reconnect. Koreksi desain BlueHat: interval 20 dtk + 3 gagal terlalu lama -> trace 5 dtk timeout 3 dtk, 2 gagal -> reconnect (±13 dtk), jalur cepat stall trafik 5 dtk + 1 trace gagal -> reconnect segera (±8 dtk). Dirilis sebagai patch `v0.1.4` | Uji BlueHat: TUN terhubung, ganggu jaringan/hotspot sampai web macet, log deteksi + reconnect otomatis sampai warp aktif tanpa klik manual; toggle mati tidak reconnect; Putuskan manual di tengah backoff membatalkan |
| **M10-prep — Perbaikan temuan m9 (endpoint Zero Trust + stop paksa)** | Uji lapangan m9 BlueHat 11 Desember 2026: enroll sukses tetapi ZT tetap "unknown certificate" (endpoint personal 198.2 dipaksa) dan Putuskan tidak berhenti. Perbaikan: model endpoint George (endpoint_h2_v4 config ZT = peers 197.x sesudah enroll, route /32 helper IP sama), urutan percobaan ZT [SNI bug, zt-masque] di endpoint ZT (George mobile terbukti SNI bug + ZT bisa), winner tersimpan ke profil; stop helper terbatas 10 dtk dengan cleanup darurat journal + cancel sebelum apply; GUI stop ulang sesudah timeout 20 dtk + tombol Paksa berhenti + Error helper-tidak-responsif. Dirilis sebagai prarilis `v0.1.0-m10` untuk uji ulang | Uji ulang BlueHat: profil zt connect warp aktif (log endpoint 197.x + SNI yang menang); Putuskan saat ZT gagal connect berhenti <10 dtk; ganti profil tidak stuck |
| **M9-prep — Perbaikan temuan m8 (Zero Trust + ganti profil)** | Uji lapangan m8 BlueHat 11 Desember 2026 menemukan: (1) Zero Trust gagal connect (core berulang "unknown certificate"/key pinning mismatch) karena register --jwt tanpa enroll → enroll wajib sesudah register ZT + tombol Perbarui enrollment + klasifikasi error connect + kandidat SNI cloudflareaccess.com di diagnosa ZT; (2) ganti profil stuck Disconnecting (stop menunggu spawn-wait helper, Disconnect berulang ditolak, profil berubah sebelum terputus) → cancel spawn-wait di helper, Disconnect idempoten, pending profile switch dieksekusi saat Disconnected, timeout disconnect 20 dtk dengan query status; register dipisah dari state machine sesi; token callback 3x didedupe; log spawn helper didedupe. Dirilis sebagai prarilis `v0.1.0-m9` untuk uji ulang | Uji ulang BlueHat: akun ZT lama (belum enrolled) connect -> enroll otomatis -> warp aktif; ganti profil saat TUN connecting/connected tidak stuck; register akun baru saat TUN terhubung tidak mengganggu sesi |
| **M5 — Rilis 0.1.0** | Tag `v0.1.0`, GitHub Release, changelog, README instalasi + rollback | Release artifact + SHA256 terbit | **Selesai 11 Desember 2026**: README ditulis ulang gaya proyek (Inggris + `README.id.md`), `CHANGELOG.md` Keep a Changelog [0.1.0], LICENSE MIT; tag `v0.1.0` + GitHub Release (zip + AppImage + SHA256, catatan rilis dari CHANGELOG); prarilis m2–m10 dihapus dari halaman Releases atas permintaan BlueHat (tag milestone internal tetap) |
| **M5-prep — Perbaikan temuan m4 + F22–F24** | Tes dari-nol m4 BlueHat 11 Desember 2026 menemukan: (1) ukuran jendela tidak sesuai isi (teks terpotong, tombol tidak center) → viewport 960×680 + minimum 720×520, semua layar ScrollArea vertikal, konten wizard maks 680px di-center; (2) peringatan lisensi mentah "Too many connected devices" membingungkan padahal koneksi jalan → klasifikasi murni `usque_logic::license` + pemberitahuan kuning yang jelas, bisa ditutup, dedupe per sesi, raw hanya Debug; (3) tombol X gagal lagi: repaint berkala saat tersembunyi (tick 100/500 ms) membuat XWayland/KWin me-remap jendela sesudah unmap x11rb → GUI event-driven saat tersembunyi (WakeTx dari thread pekerja + wake tray, Progress TUN hanya saat berubah, predikat murni `should_tick_periodic`), Visible(false/true) menyertai unmap/map. Ditambah F22 uninstall GUI, F23 indikator trafik, F24 log berlevel. Dirilis sebagai prarilis `v0.1.0-m5` untuk uji ulang lapangan | Uji ulang BlueHat: layout utuh di ukuran default+minimum, X hide bertahan, pemberitahuan lisensi jelas, uninstall bersih, trafik tampil, log terfilter+ekspor |

Estimasi kasar (bukan janji): M0 satu sesi tes; M1–M2 adalah pekerjaan utama; M3–M5 menyusul setelah TUN terbukti. Tidak ada tenggat; urutan gate tidak boleh dilompati.

## 14. Risiko & Mitigasi

| Risiko | Mitigasi |
|---|---|
| CLI Diniboy gagal di jaringan BlueHat (QUIC/UDP diblokir, HTTP/2 pun gagal) | M0 adalah gate berhenti; fallback wgcf tetap opsi terpisah |
| Route/DNS cleanup gagal meninggalkan jaringan rusak | Journal sebelum apply, cleanup pada semua jalur keluar, tes kill -9, snapshot diff wajib |
| DNS leak / IPv6 leak saat TUN | DNS per-link `~.`, default route v6 ikut TUN atau blokir v6 eksplisit, tes leak di §12 |
| AI menulis kode yang lolos compile tapi salah perilaku | Gate bukti §11, tes integrasi VM, state machine exhaustive, clippy `-D warnings` |
| Binary membengkak melewati budget | Size gate CI, `glow` bukan `wgpu`, audit crate dengan `cargo-bloat`, UPX hanya keputusan eksplisit |
| Build Rust lokal memanaskan PC / memenuhi SSD | Build hanya GitHub Actions; lokal tanpa `target/` besar; `CARGO_TARGET_DIR` ke HDD bila terpaksa |
| Upstream Diniboy berubah dan patch status konflik | Patch kecil terpisah per commit, submodule dipin, bump manual per milestone |
| Helper root disalahgunakan proses lain | Peer-credential check, enum perintah tertutup, polkit auth, tanpa shell bebas |
| Secret bocor ke git/log/diagnostic | Redaksi di core & GUI, `.gitignore`, export bundle disaring, secret scanning di CI |

## 15. Kriteria Penerimaan v1

- [x] M0 terbukti: proxy dan TUN manual `warp=on` di jaringan BlueHat (9 Desember 2026, HTTP/2 + SNI bug)
- [ ] GUI Rust jalan di CachyOS Wayland, UI mengikuti alur George (onboarding, home, settings, advanced, diagnostics)
- [ ] Proxy tanpa root bekerja; TUN via helper bekerja dan cleanup terbukti termasuk kill -9
- [ ] DNS mode `foreign` + NM `systemd-resolved` didukung (tidak mengulang kegagalan George stage 2)
- [ ] TUN/VPN lain yang aktif terdeteksi secara generik dan StartTun ditolak dengan pesan menyebut interface terdeteksi
- [ ] Semua build dari GitHub Actions; dev tanpa kompresi, release terkompresi dengan size-report
- [ ] Budget ukuran §9 tercapai atau direvisi eksplisit
- [ ] Git: `main` hijau, tag per milestone, rollback teruji satu kali (checkout tag lama + build)
- [ ] Uninstall bersih: route/DNS kembali, unit/polkit terhapus, config pengguna hanya terhapus atas permintaan eksplisit

## 16. Pertanyaan Terbuka

1. Nama produk final? Usulan: **Usque GUI** (deskriptif, atribusi jelas) vs nama baru untuk menghindari kebingungan dengan George/Diniboy.
2. AppImage wajib di v1, atau AUR saja cukup? (Usulan: AUR dulu, AppImage di M4 bila waktu cukup.)
3. Kill switch masuk v1 atau v1.1? **Diputuskan 9 Desember 2026: resmi v1.1 (bukan M2)**, setelah TUN stabil.
4. Bahasa UI default Indonesia saja, atau Indonesia + Inggris sejak M1? (Usulan: struktur i18n sejak M1, isi Inggris menyusul di M3.)

---

*M0 dan M1 hijau pada 9 Desember 2026; implementasi M2 selesai pada tanggal yang sama dan gate-nya menunggu tes TUN nyata (kit `docs/M2-TEST.md`). Aturan tetap: tes TUN apa pun di PC BlueHat wajib persetujuan dulu per tes (TUN/VPN lain harus mati, kecuali tes konflik yang justru membutuhkannya menyala).* 
