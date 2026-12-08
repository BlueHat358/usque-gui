# M0 via Liveboot — Tes TUN Tanpa Menyentuh Sistem Terinstall

Liveboot CachyOS adalah sandbox terbaik untuk M0: sesi live berjalan dari
RAM/USB dan semua perubahan hilang saat reboot. Sistem terinstall tidak
disentuh sama sekali — tidak perlu TimeShift, tidak ada route/DNS yang bisa
nyangkut di sistem utama. Bila jaringan sesi live rusak, reboot dan cabut
USB: selesai. HP yang menjadi hotspot tetap punya internetnya sendiri,
jadi jalur komunikasi tidak ikut mati.

Yang dibuktikan liveboot: CLI Diniboy + TUN bekerja di **hardware dan
jaringan yang sama persis** (PC yang sama, Wi-Fi yang sama, hotspot HP dan
carrier yang sama) — termasuk apakah QUIC/UDP ke Cloudflare lolos atau
harus fallback HTTP/2.

Yang **tidak** dibuktikan liveboot: mode DNS sistem terinstall
(`ResolvConfMode: foreign` + NM `systemd-resolved`). Sesi live bisa saja
bermode stub. Karena itu setelah liveboot lolos, tetap ada konfirmasi
singkat di sistem terinstall (proxy + TUN Tahap A/B) — tapi saat itu
protokolnya sudah terbukti, tinggal DNS-nya yang diverifikasi.

## Persiapan SEBELUM reboot (internet masih jalan)

Jangan build AUR di sesi live. Pakai binary rilis resmi Diniboy
(statis, `CGO_ENABLED=0`, hanya Linux amd64 yang dites upstream):

```bash
mkdir -p ~/usque-m0-kit && cd ~/usque-m0-kit
VER=4.2.1
curl -L -o usque.zip "https://github.com/Diniboy1123/usque/releases/download/v${VER}/usque_${VER}_linux_amd64.zip"
unzip -o usque.zip && chmod +x usque
./usque version
sha256sum usque.zip usque | tee SHA256.txt
# salin skrip M0 + kartu penyelamatan ke folder yang sama
cp ~/usque-gui/scripts/m0-*.sh . 2>/dev/null || cp /path/ke/scripts/m0-*.sh .
cp ~/usque-gui/docs/M0-RESCUE-OFFLINE.md . 2>/dev/null || true
ls -l
```

Lalu pastikan folder `~/usque-m0-kit` bisa diakses dari sesi live, pilih satu:
- partisi HDD storage / home terinstall (mount dari live), atau
- USB kedua / partisi data Ventoy, atau
- storage HP (transfer file via USB setelah live boot).

Simpan juga `M0-RESCUE-OFFLINE.md` di HP.

## Di sesi live

1. Boot USB CachyOS → menu boot UEFI pilih entri USB → live session.
2. Sambungkan Wi-Fi ke hotspot HP lewat applet NetworkManager.
3. Buka terminal, siapkan folder kerja:

```bash
lsblk -f                      # cari partisi berisi usque-m0-kit
sudo mkdir -p /mnt/data
sudo mount /dev/sdXN /mnt/data   # sesuaikan partisi
mkdir -p ~/usque-m0
cp /mnt/data/.../usque-m0-kit/usque ~/usque-m0/
cp /mnt/data/.../usque-m0-kit/m0-*.sh ~/usque-m0/
chmod +x ~/usque-m0/usque ~/usque-m0/m0-*.sh
cd ~/usque-m0
export USQUE_BIN="$HOME/usque-m0/usque"
export USQUE_CFG="$HOME/usque-m0/config.json"
```

4. Catat mode DNS sesi live (untuk dibandingkan dengan sistem terinstall):

```bash
bash m0-preflight.sh
resolvectl status | head -20
```

5. Register dan **simpan config ke disk terinstall** supaya tidak hilang
   dan bisa dipakai lagi di tes sistem terinstall:

```bash
./usque -c config.json register -n cachyos-m0-live
chmod 600 config.json
cp config.json /mnt/data/.../usque-m0-kit/config.json   # backup ke disk
python3 -c "import json;d=json.load(open('config.json'));print('endpoint_v4:',d.get('endpoint_v4'));print('ipv4:',d.get('ipv4'));print('ipv6:',d.get('ipv6'))"
```

6. Tes proxy, lalu TUN (skrip yang sama seperti M0 biasa):

```bash
bash m0-proxy.sh
sudo -E bash m0-tun.sh        # -E meneruskan USQUE_BIN/USQUE_CFG
# bila QUIC gagal:
bash m0-proxy.sh http2
sudo -E bash m0-tun.sh http2
```

Catatan: `sudo` di sesi live umumnya tanpa password. Skrip TUN menolak
jalan bila `throne-tun` ada — di live tidak ada Throne, jadi bersih.

7. Selesai: salin log hasil ke disk, lalu reboot dan cabut USB.

```bash
cp usque-*.log /mnt/data/.../usque-m0-kit/ 2>/dev/null || true
sudo reboot
```

## Rollback liveboot

Tidak ada rollback yang perlu dilakukan. Reboot membuang seluruh sesi.
Sistem terinstall tidak berubah satu byte pun (kecuali file kit/config
yang sengaja kamu salin ke partisi data).

## Ventoy — persistence & penyimpanan kit

Ventoy memberi dua hal berbeda; jangan dicampur:

1. **Partisi data Ventoy sebagai penyimpanan file** — selalu bekerja.
   Kit, binary, skrip, dan log tinggal sebagai file biasa di partisi
   pertama Ventoy dan di-mount dari sesi live. OS tetap ephemeral.
   Ini jalur utama M0.
2. **Persistence overlay (`.dat`)** — perubahan sistem live (paket,
   profil Wi-Fi NM, setting) bertahan antar reboot. Ventoy mendukung
   Arch dengan label backend `vtoycow`, file `.dat` di partisi pertama,
   diikat ke ISO lewat array `persistence` di `/ventoy/ventoy.json`.
   **Peringatan:** ada laporan persistence Arch tidak bekerja otomatis
   pada ISO Arch terbaru (Ventoy 1.1.07) — partisi datanya muncul tapi
   overlay tidak terpasang. CachyOS berbasis archiso, jadi **verifikasi
   dulu, jangan bergantung padanya**: boot dengan persistence, buat file
   penanda, reboot, cek file itu masih ada dan `mount | grep cowspace`
   menunjuk device persisten, bukan tmpfs.

Rekomendasi M0:

- **Default: jangan pakai overlay persistence untuk tes TUN M0.**
  Boot live bersih setiap kali, file kit/config/log tetap persisten
  lewat jalur 1. Alasan: (1) hasil tes harus membuktikan TUN bekerja
  di lingkungan bersih, bukan terbantu perubahan jaringan sesi
  sebelumnya; (2) rollback tetap satu reboot, tanpa menghapus `.dat`;
  (3) persistence Arch dilaporkan tidak selalu bekerja otomatis,
  jadi ia menambah variabel yang tidak perlu pada tes pertama.
- Overlay persistence baru masuk akal **setelah** M0 lolos, untuk
  kenyamanan sesi live berulang (profil Wi-Fi, paket). Bila dipakai,
  verifikasi final tetap satu kali boot bersih tanpa persistence.
- Pakai jalur 1 untuk kit + log. Overlay persistence opsional saja.
- Bila memakai persistence, buat backend **khusus M0** terpisah dari
  persistence harianmu, misalnya `usque-m0-persistence.dat` (label
  `vtoycow`, 4 GB cukup). Reset lingkungan tes = hapus file itu atau
  boot tanpa persistence dari menu Ventoy. Ventoy mendukung beberapa
  backend per ISO dengan pilihan saat boot.
- **Keamanan config:** partisi data Ventoy umumnya exFAT — izin Unix
  `600` tidak berlaku di sana, dan file persistence `.dat` tidak
  terenkripsi. `config.json` berisi `private_key`/`access_token`, jadi
  jangan simpan config di partisi exFAT Ventoy. Simpan di disk
  terinstall (ext4/btrfs, izin 600 nyata) atau di dalam backend
  persistence ext4, dan perlakukan USB Ventoy itu sebagai benda rahasia
  selama config ada di dalamnya.

Contoh `ventoy.json` untuk backend khusus M0:

```json
{
  "persistence": [
    {
      "image": "/cachyos-YYYY.MM.DD-x86_64.iso",
      "backend": ["/persistence/usque-m0-persistence.dat"]
    }
  ]
}
```

Buat backend-nya dengan `CreatePersistentImg.sh -s 4096 -l vtoycow`
(label `vtoycow` untuk Arch), letakkan di partisi pertama, lalu `sync`.

## Setelah liveboot lolos

1. Boot sistem terinstall seperti biasa.
2. Ambil `config.json` dari folder kit di disk → `~/usque-m0/config.json` (chmod 600).
3. Install `usque-bin` dari AUR (atau pakai binary rilis yang sama).
4. Ulangi tes TUN singkat di sistem terinstall untuk memverifikasi DNS
   mode `foreign` — kali ini dengan keyakinan protokolnya sudah terbukti,
   dan kartu penyelamatan offline sudah di tangan.
