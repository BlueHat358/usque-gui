# Eksperimen Distrobox: Usque George `.deb` di CachyOS

Status: rencana eksperimen, belum dijalankan. Tanggal: 9 Desember 2026.

Tujuan: mencoba GUI George dari paket `.deb` Ubuntu di dalam container
Distrobox Ubuntu 24.04 di CachyOS, tanpa pindah distro dan tanpa memasang
apa pun dari paket itu ke sistem host.

Eksperimen ini **bukan** pengganti gate M0 (tes CLI Diniboy). Dia jalur
samping untuk merasakan GUI George dan mode proxy-nya. TUN di dalam
container adalah percobaan terpisah dengan risiko jaringan host yang sama
seperti install langsung, karena container rootful berbagi network
namespace host.

## Kenapa Distrobox ringan

Container berbagi kernel host: tidak ada kernel kedua, tidak ada emulasi
hardware. Overhead RAM container kosong sekitar puluhan MB, start di bawah
2 detik, CPU dan GPU native. Biaya utamanya adalah disk (image Ubuntu
beberapa ratus MB, membengkak menjadi 1–2 GB setelah dependensi GUI) dan
bandwidth unduhan lewat hotspot.

## Yang diharapkan bekerja, dan yang belum tentu

| Bagian | Harapan | Alasan |
|---|---|---|
| GUI George | Jalan | Library Ubuntu asli di dalam container, masalah EGL AppImage tidak ada |
| Mode proxy SOCKS5/HTTP | Jalan | Userspace murni, network host |
| Preflight TUN stage 1 (`nft`) | Lolos | Di Ubuntu `/usr/sbin` direktori asli, bukan symlink seperti Arch |
| TUN stage 2 (DNS) | **Belum tentu, cenderung tetap gagal** | Agent membaca mode DNS host lewat system D-Bus; host tetap `ResolvConfMode: foreign` + NM `systemd-resolved`, persis penolakan 4 Desember |
| TUN penuh | Mungkin, dengan syarat | Butuh container rootful + `--init` (systemd di dalam box) + `/dev/net/tun` + `NET_ADMIN`/`SYS_ADMIN` + socket system bus host |

Preseden: klien resmi Cloudflare WARP (`.deb` Ubuntu) dijalankan orang di
Distrobox rootful di distro non-Ubuntu dengan pola yang sama persis:
`--device=/dev/net/tun --cap-add=NET_ADMIN --cap-add=SYS_ADMIN`, volume
`/run/dbus/system_bus_socket`, flag `-r` (rootful). Tidak ada yang bekerja
di container rootless untuk urusan mengubah jaringan.

## Fungsi, risiko, backup, rollback

**Fungsi:** menjalankan userspace Ubuntu 24.04 di CachyOS untuk memasang
`.deb` George; GUI tampil di desktop host; container bisa dihapus total
tanpa menyentuh paket host.

**Risiko:**

- Container rootful dengan `NET_ADMIN`/`SYS_ADMIN` pada dasarnya root di
  host. Perlakukan seperti install langsung: hanya paket dari rilis resmi
  George, verifikasi SHA256.
- Percobaan TUN mengubah route, DNS per-link, dan tabel nftables **host**
  (kernel dan network namespace sama). Perubahan route oleh aplikasi
  diterima selama aplikasi mengembalikannya; yang wajib dibuktikan adalah
  pengembaliannya, bukan ketiadaan perubahannya. Risiko tersisa: route/DNS
  tertinggal bila agent mati di tengah jalan sebelum sempat cleanup.
- Container `--init --root` dengan home bersama bisa menimbulkan konflik
  kepemilikan file; karena itu home container dipisah (`--home`).
- Storage Podman rootful ada di `/var/lib/containers` (SSD root 128 GB).
  Cek `df -h /` sebelum mulai; sediakan ruang kosong minimal 3 GB.

**Backup sebelum percobaan TUN (bukan sebelum tes proxy):**

- Snapshot TimeShift manual: `sudo timeshift --create --comments "sebelum usque distrobox TUN" --tags O`
- Snapshot state jaringan host: `ip route`, `ip -6 route`, `resolvectl status`, `sudo nft list ruleset` simpan ke file.
- Kartu `docs/M0-RESCUE-OFFLINE.md` tersimpan di HP.
- Throne TUN dimatikan selama percobaan.

**Rollback:**

1. Disconnect dari GUI George; di dalam box: `sudo systemctl stop usque-agent` (sesuaikan nama unit dari `systemctl list-units | grep -i usque`).
2. `distrobox stop --root usque-ubuntu`
3. Verifikasi host bersih: `ip route` tidak ada default lewat tun usque, `resolvectl status` kembali seperti snapshot, `sudo nft list ruleset | grep -i usque` kosong.
4. Bila route/DNS tertinggal: ikuti kartu rescue offline (restart NetworkManager, lalu reboot bila perlu).
5. Hapus eksperimen total: `distrobox rm --root usque-ubuntu`, `sudo podman image rm docker.io/library/ubuntu:24.04`, opsional `sudo pacman -Rns distrobox podman`.

## Langkah

### 0. Install Distrobox + Podman di host

```bash
sudo pacman -S distrobox podman
podman --version && distrobox --version
df -h /
```

Rollback langkah ini: `sudo pacman -Rns distrobox podman`.

### 1. Buat box Ubuntu rootful dengan systemd

```bash
distrobox create --root --init --name usque-ubuntu \
  --image ubuntu:24.04 \
  --home ~/distrobox/usque-ubuntu \
  --volume /run/dbus/system_bus_socket:/run/dbus/system_bus_socket \
  --additional-flags "--device=/dev/net/tun --cap-add=NET_ADMIN --cap-add=SYS_ADMIN"
distrobox enter --root usque-ubuntu
```

Di dalam box, verifikasi systemd jalan:

```bash
systemctl is-system-running || true
ls -ld /usr/sbin && ls -l /usr/sbin/nft || sudo apt install -y nftables
```

### 2. Pasang `.deb` George

Unduh paket `.deb` amd64 dari halaman rilis GeorgeXie2333/usque-app
(versi yang sama dengan AppImage yang pernah dites, v0.3.5), verifikasi
SHA256 terhadap SHA256SUMS rilis, lalu di dalam box:

```bash
sudo apt update
sudo apt install -y ./<file-usque>.deb
```

### 3. Tes GUI + proxy dulu (tanpa TUN)

Jalankan GUI dari dalam box (atau export ke launcher host dengan
`distrobox-export --app <nama>` dari dalam box). Connect mode proxy,
verifikasi:

```bash
curl -x socks5h://127.0.0.1:1080 https://www.cloudflare.com/cdn-cgi/trace
```

Lulus tahap ini bila `warp=on`. Berhenti di sini adalah hasil yang sah:
GUI George + proxy WARP gratis di CachyOS tanpa mengubah jaringan host.

### 4. Percobaan TUN (opsional, protokol keselamatan penuh)

Hanya bila tahap 3 lulus dan backup di atas sudah dibuat.

1. Di host: matikan Throne TUN, simpan snapshot jaringan, snapshot TimeShift.
2. Di box: install service dari GUI (atau `systemctl enable --now` unit agent), cek `systemctl status` unit usque.
3. Connect TUN dari GUI. Catat hasilnya:
   - Stage 1 lolos berarti perbaikan path nft terbukti di userspace Ubuntu.
   - Stage 2 `NO_DNS_BACKEND` berarti penolakan DNS host yang sama seperti 4 Desember; container tidak mengubah mode DNS host. Berhenti, jangan utak-atik `/etc/resolv.conf` host dari dalam box.
   - TUN jalan: verifikasi trace `warp=on` tanpa proxy dan DNS resolve.
4. **Verifikasi pengembalian route** (syarat lulus percobaan TUN, bukan sekadar `warp=on`):
   - Disconnect normal dari GUI, lalu bandingkan `ip route`, `ip -6 route`, `resolvectl status`, dan `sudo nft list ruleset` terhadap snapshot sebelum connect. Selisih harus kosong.
   - Tes crash: connect lagi, bunuh agent dari dalam box (`sudo systemctl kill -s SIGKILL <unit-agent>`), restart agent, dan periksa apakah journal-nya memulihkan route/DNS host seperti snapshot.
   - Tes container mati: connect lagi, `distrobox stop --root usque-ubuntu` dari host, periksa route host. Route lewat interface TUN yang sudah hilang akan dibersihkan kernel, tetapi DNS per-link dan tabel nftables harus diperiksa manual; bila tertinggal, catat sebagai kegagalan pengembalian.
   - Tes reboot host setelah disconnect normal: state harus sama seperti snapshot awal.
5. Apa pun hasilnya, jalankan rollback dan verifikasi host bersih.

Keputusan mengubah mode DNS host (stub) adalah keputusan terpisah dengan
backup/rollback-nya sendiri, bukan bagian eksperimen ini.

## Hubungan dengan proyek GUI Rust

Hasil eksperimen ini memberi masukan UX langsung (GUI George yang hidup,
bukan sekadar tangkapan layar) dan membuktikan perilaku agent George di
userspace Ubuntu. Dia tidak menggantikan M0: core proyek tetap Diniboy,
yang helper-nya dirancang bekerja dengan DNS `foreign` host lewat
`resolvectl` per-link.
