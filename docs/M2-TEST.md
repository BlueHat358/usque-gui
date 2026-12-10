# M2 — Tes TUN Helper di CachyOS (Gate §12/§13)

Tujuan M2: membuktikan mode TUN lewat helper privileged bekerja **dan**
cleanup-nya terjamin — termasuk saat core/helper mati paksa (`kill -9`) —
serta start TUN ditolak bersih saat TUN/VPN lain aktif. Implementasi M2
selesai 9 Desember 2026; gate M2 baru lulus setelah tiga tes di dokumen ini
hijau di mesin BlueHat dengan bukti ditempel ke chat.

Arsitektur yang diuji (PRD §6.3): GUI berjalan sebagai user biasa; helper
`usque-helper` berjalan sebagai root via systemd, diotorisasi polkit
(`id.bluehat.usque-gui.helper`), men-spawn core `nativetun` sebagai root
(TUN butuh root; GUI tidak pernah sudo), memasang route endpoint `/32` via
gateway fisik + default route metric 1 via `usque0` + DNS per-link via
`resolvectl`, dan menulis journal pemulihan
`/var/lib/usque-gui/journal.json` **sebelum** mengubah apa pun.
`/etc/resolv.conf` tidak pernah ditimpa.

Skrip tes berbicara langsung ke socket helper (`/run/usque-gui/helper.sock`,
JSON per baris) meniru GUI, agar yang teruji murni helper+core tanpa
bergantung pada GUI. Sesudah kit ini hijau, connect TUN dari GUI diuji
sebagai konfirmasi jalur yang sama.

## Aturan persetujuan & keselamatan

- **Setiap tes TUN butuh persetujuan BlueHat dulu, per tes.** Jangan
  menjalankan Tes 1/2/3 berurutan tanpa jeda persetujuan; laporkan hasil
  satu tes, tunggu lampu hijau untuk tes berikutnya.
- **Tes 1 & 2: matikan TUN/VPN lain dulu** (di mesin BlueHat: Throne).
  Skrip menolak jalan bila TUN lain terdeteksi.
- **Tes 3 berkebalikan: TUN lain harus MENYALA** (VPN apa pun, atau dummy
  TUN `tun-uji`; lihat Tes 3).
- **Hotspot HP harus menyala dan stabil** selama tes: PC terhubung ke
  internet lewat hotspot, jadi HP adalah satu-satunya jalur jaringan.
  Jaga HP tetap hidup dan dekat PC; bila hotspot putus di tengah tes,
  hasil tes tidak sah dan harus diulang.
- Skrip mengambil snapshot route/DNS sebelum mengubah apa pun dan
  membandingkannya sesudah cleanup. Rollback manual (§Rollback) selalu
  tersedia; reboot adalah jalan terakhir yang selalu berhasil karena
  route/DNS bersifat runtime.
- `config.json` berisi secret (`private_key`/`access_token`). Jangan
  tempel isinya ke chat/git; yang ditempel hanya output skrip tes.

## Prasyarat (sekali, sebelum Tes 1)

1. **Snapshot sistem (opsional, lapisan terakhir).** Sama seperti M0:
   snapshot TimeShift sebelum install helper berguna untuk kerusakan file
   persisten (unit/policy/binary), bukan untuk route runtime.

   ```bash
   sudo timeshift --create --comments "sebelum usque M2" --tags O
   ```

2. **Install helper + GUI + core dari artifact dev.**

   Fungsi: memasang binary ke `/usr/lib/usque-gui/`, unit systemd
   `usque-helper`, policy polkit, dan rule polkit tanpa-prompt (F20)
   untuk user penginstall; helper aktif sebagai daemon root
   yang menunggu perintah. Install sendiri **tidak** mengubah route/DNS.
   Risiko: helper root kelak mengubah route/DNS saat TUN dinyalakan —
   itulah yang diuji kit ini dengan snapshot+rollback siap. Rule F20
   berarti proses apa pun sebagai user tersebut di sesi lokal aktif
   bisa start/stop TUN tanpa password (helper tetap memvalidasi peer
   UID); pakai `--prompt-polkit` bila prompt per aksi lebih diinginkan.
   Backup: file lama di-backup `.bak-<timestamp>` otomatis.
   Cara kembali: `sudo bash scripts/uninstall-helper-dev.sh`
   (menghapus juga rule F20 + backup-nya).

   ```bash
   # ekstrak artifact dev ke ./dist (berisi usque-gui, usque-helper, usque-core-dev)
   sudo bash scripts/install-helper-dev.sh ./dist
   systemctl is-active usque-helper
   ls -l /run/usque-gui/helper.sock
   ```

   Skrip menolak jalan bila journal lama masih ada (TUN mungkin aktif);
   selesaikan cleanup dulu (§Rollback) lalu ulangi.

3. **Config GUI sudah register.** Jalankan `usque-gui`, selesaikan register
   WARP (mode proxy M1) sampai `~/.config/usque-gui/config.json` ada dan
   trace proxy `warp=on`. Tes M2 memakai config yang sama; parameter
   default skrip adalah winner M0 (HTTP/2, SNI `io.ruangguru.com`,
   endpoint `162.159.198.2:443`). Helper memvalidasi config harus mode
   persis `0600` dan milik user pemanggil — skrip tes memeriksa ini di
   prasyarat (`chmod 600 ~/.config/usque-gui/config.json` bila perlu).

   Catatan polkit: sejak F20, install default memasang rule khusus
   user penginstall sehingga start/stop TUN **tanpa prompt password**
   lagi (password hanya sekali saat install). Prompt hanya muncul
   bila install memakai `--prompt-polkit` atau rule dihapus; pada
   mode prompt, setujui prompt autentikasi admin untuk melanjutkan tes.

4. **Cek awal read-only:**

   ```bash
   ip route
   resolvectl status | head -30
   ip -o link | grep -iE 'tun|tap' || echo "tidak ada TUN lain"
   ```

   Tempel outputnya ke chat bersama persetujuan Tes 1.

## Urutan tes (1 → 2 → 3, persetujuan per tes)

### Tes 1 — TUN normal + cleanup bersih

```bash
bash scripts/m2-test-tun.sh
```

Yang dilakukan skrip: cek prasyarat (socket ada, TUN lain tidak ada) →
snapshot route/DNS → `start_tun` dengan parameter winner (dicetak; bisa
diubah via `--sni/--transport/--endpoint/--port/--core/--config`) → tunggu
connected → verifikasi trace `warp=on`, DNS resolve, **UDP DNS ke
1.1.1.1:53**, ping → berhenti di prompt Enter (silakan coba browser) →
`stop_tun` → verifikasi route bersih + **diff snapshot route
sebelum/sesudah kosong** + DNS per-link revert. Trap cleanup mengirim
`stop_tun` bila skrip mati di tengah.

Lulus Tes 1 bila semua baris `[LULUS]`: `warp=on`, DNS resolve, UDP DNS,
route bersih, diff kosong.

### Tes 2 — Cleanup paksa `kill -9`

```bash
bash scripts/m2-test-kill9.sh
```

- **Tahap A:** start TUN, lalu `kill -9` proses core `nativetun`. Monitor
  helper harus mendeteksi core mati dan membersihkan route/DNS **≤10
  detik**; skrip memverifikasi route bersih + DNS resolve via jalur fisik.
- **Tahap B:** start TUN lagi, lalu `kill -9` helper
  (`systemctl kill -s SIGKILL`). Unit memakai `Restart=on-failure`, jadi
  systemd mungkin me-restart helper sendiri; skrip me-restart eksplisit
  bila perlu, lalu memverifikasi **recovery journal** membersihkan
  route/DNS dan journal terhapus.

Skrip meminta sudo untuk kill proses root. Lulus Tes 2 bila Tahap A dan B
keduanya pulih dalam batas waktu dan journal bersih.

### Tes 3 — Konflik TUN (generik)

```bash
bash scripts/m2-test-konflik-tun.sh
```

Prasyarat berkebalikan: **ada TUN lain yang aktif**. Skrip mendeteksinya
secara generik mencerminkan logika helper (iface tun-like UP selain
`usque0` — penanda `tun type`/`tap type`/`wireguard` atau nama
`tun*`/`tap*`/`wg*` — atau default route via device selain device fisik
endpoint) — tanpa asumsi produk VPN tertentu. Bila belum ada TUN
aktif, skrip berhenti dan memberi dua pilihan:

- (a) nyalakan VPN/TUN apa pun yang dimiliki (di mesin BlueHat: Throne
  dengan TUN menyala), atau
- (b) buat dummy TUN khusus tes:

  ```bash
  sudo ip tuntap add dev tun-uji mode tun
  sudo ip link set tun-uji up
  # setelah tes selesai:
  sudo ip link del tun-uji
  ```

Lulus Tes 3 bila: helper menolak `start_tun` dengan stage konflik yang
**menyebut nama interface terdeteksi**, snapshot route tidak berubah,
`usque0` tidak terbuat, dan journal tidak terbuat. Respons helper utuh
dicetak skrip dan wajib ditempel ke chat.

## Kriteria lulus M2 (persis PRD §12)

Gate M2 lulus hanya bila **semua** butir berikut terbukti dari output tes:

| Kriteria (PRD §12) | Bukti dari kit ini |
|---|---|
| TUN trace `warp=on` | Tes 1: baris trace `warp=on` |
| DNS resolve di dalam tunnel | Tes 1: `getent hosts` LULUS |
| UDP DNS lulus (UDP lewat tunnel) | Tes 1: query UDP ke 1.1.1.1:53 LULUS |
| Diff snapshot route/DNS sebelum-sesudah kosong | Tes 1: diff route kosong + DNS revert LULUS |
| Cleanup paksa `kill -9` pulih | Tes 2 Tahap A (core) dan B (helper+journal) LULUS |
| StartTun ditolak saat TUN lain aktif | Tes 3: penolakan stage konflik menyebut iface + route tak berubah |

Satu butir gagal = gate M2 belum lulus; laporkan apa adanya, perbaiki,
ulangi tes yang gagal (dengan persetujuan lagi).

## Rollback manual (bila skrip/helper mati paksa)

Jalankan berurutan; berhenti begitu route/DNS kembali normal
(`ip route` tanpa `usque0`, `getent hosts cloudflare.com` berhasil):

```bash
# 1. Hentikan helper (SIGTERM memicu cleanup journal bila helper masih hidup)
sudo systemctl stop usque-helper

# 2. Revert DNS per-link dan hapus route TUN
sudo resolvectl revert usque0 2>/dev/null || true
sudo ip route del default dev usque0 metric 1 2>/dev/null || true
sudo ip -6 route del default dev usque0 metric 1 2>/dev/null || true

# 3. Hapus route endpoint /32 (ganti ENDPOINT/GW/DEV dari journal/output skrip;
#    journal: sudo cat /var/lib/usque-gui/journal.json)
sudo ip route del ENDPOINT/32 via GW dev DEV 2>/dev/null || true

# 4. Bunuh core yatim bila masih ada
sudo pkill -f 'nativetun' || true

# 5. Verifikasi
ip route
resolvectl status | head -30
getent hosts cloudflare.com
```

Bila route tetap kacau: restart NetworkManager mengembalikan default route
DHCP (`sudo systemctl restart NetworkManager`). Reboot adalah jalan
terakhir dan selalu berhasil untuk route/DNS runtime. Journal
`/var/lib/usque-gui/journal.json` hanya boleh dihapus manual **setelah**
route/DNS dipastikan bersih; selama journal ada, restart helper akan
mencoba recovery darinya.

Untuk mencopot install M2 sepenuhnya:
`sudo bash scripts/uninstall-helper-dev.sh` (memperingatkan bila journal
masih ada dan tidak menghapus config WARP).

## Bukti yang ditempel kembali ke chat

Tempel tabel ini terisi, plus output mentah yang diminta:

| Tes | Hasil (LULUS/GAGAL) | Bukti kunci |
|---|---|---|
| Install helper | | output verifikasi install (active + socket) |
| Tes 1 TUN | | baris `warp=`, UDP DNS, diff kosong; log `~/usque-m2/m2-tun-*.log` |
| Tes 2 kill -9 | | waktu pulih Tahap A/B; log `~/usque-m2/m2-kill9-*.log` |
| Tes 3 konflik | | respons helper utuh; log `~/usque-m2/m2-konflik-*.log` |
| Rollback dipakai? | | langkah mana yang dijalankan, bila ada |

Bila ada kegagalan, sertakan juga: `journalctl -u usque-helper -n 50
--no-pager` dan isi ringkas journal (endpoint/iface/gateway/dev — journal
tidak berisi secret). **Jangan** menempel `config.json`.

Sesudah ketiga tes hijau, langkah penutup gate: connect TUN sekali dari
GUI (`usque-gui` → mode VPN → Connect) dan tempel screenshot/log status
`warp=on` dari GUI, lalu tag `m2-tun-helper` dibuat koordinator.
