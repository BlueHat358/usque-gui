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

## Setelah liveboot lolos

1. Boot sistem terinstall seperti biasa.
2. Ambil `config.json` dari folder kit di disk → `~/usque-m0/config.json` (chmod 600).
3. Install `usque-bin` dari AUR (atau pakai binary rilis yang sama).
4. Ulangi tes TUN singkat di sistem terinstall untuk memverifikasi DNS
   mode `foreign` — kali ini dengan keyakinan protokolnya sudah terbukti,
   dan kartu penyelamatan offline sudah di tangan.
