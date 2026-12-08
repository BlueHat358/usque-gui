# Kartu Penyelamatan Offline — Jaringan PC Mati Saat Tes M0

Simpan file ini di HP dan di PC **sebelum** tes TUN. Semua langkah di sini
bekerja tanpa internet. Urutan dari yang paling ringan; berhenti begitu
internet kembali.

## 0. Jangan panik, cek dulu yang rusak apa

```bash
ip route                      # default route masih ada? lewat mana?
ping -c2 1.1.1.1              # IP jalan tapi nama tidak? berarti DNS saja
getent hosts cloudflare.com   # DNS resolve?
resolvectl status | head -30
ip -o link | grep -i tun      # usque0 / throne-tun masih ada?
```

## 1. Cleanup tes M0 (paling ringan, detik)

```bash
sudo resolvectl revert usque0 2>/dev/null || true
sudo ip route del default dev usque0 metric 1 2>/dev/null || true
sudo ip -6 route del default dev usque0 metric 1 2>/dev/null || true
sudo pkill -f 'usque.*nativetun' || true
sudo pkill -f 'usque.*socks' || true
ip route                      # default harus kembali lewat wlan0
ping -c2 1.1.1.1 && getent hosts cloudflare.com
```

Route endpoint (`162.159.198.1/32`) yang tersisa tidak berbahaya, tapi
bersihkan juga bila ingat gateway-nya dari output skrip:

```bash
sudo ip route del 162.159.198.1/32 2>/dev/null || true
```

## 2. Restart NetworkManager (menit, tanpa reboot)

```bash
sudo systemctl restart NetworkManager
sleep 5
ip route; ping -c2 1.1.1.1; getent hosts cloudflare.com
```

Ini meminta ulang DHCP dari hotspot HP dan memasang ulang default route + DNS.

## 3. Reboot (pembersih runtime total)

Route, DNS per-link, dan proses TUN dari tes M0 semuanya runtime — tidak ada
yang persisten. Reboot mengembalikan jaringan seperti sebelum tes.

```bash
sudo reboot
```

Setelah reboot: `ip route` harus menunjukkan default lewat wlan0, dan
`throne-tun` hanya ada bila Throne kamu nyalakan lagi.

## 4. DNS saja yang rusak (ping IP jalan, nama tidak)

```bash
resolvectl status
cat /etc/resolv.conf          # harus: nameserver 127.0.0.53 (hasil NM)
sudo systemctl restart systemd-resolved NetworkManager
getent hosts cloudflare.com
```

Jangan menimpa `/etc/resolv.conf` manual kecuali tahu persis isinya sebelum
tes. File itu digenerate NetworkManager di CachyOS kamu.

## 5. TimeShift (hanya bila file/paket root rusak)

Pakai hanya bila langkah 1–4 gagal **dan** ada kerusakan persisten
(mis. paket rusak, `/etc` berubah). Restore butuh reboot dan mengembalikan
semua perubahan sistem sejak snapshot.

```bash
sudo timeshift --list
sudo timeshift --restore --snapshot 'NAMA_SNAPSHOT_SEBELUM_M0'
```

Bila PC tidak bisa boot sama sekali: boot dari USB installer CachyOS,
buka TimeShift di live session, restore snapshot yang sama.

## 6. Setelah internet kembali

- Nyalakan Throne lagi bila memang mau dipakai.
- Simpan output langkah yang berhasil; itu bukti untuk laporan M0.
- Jangan ulangi tes TUN sebelum penyebabnya dipahami dari log
  `~/usque-m0/usque-tun.log` dan snapshot `~/usque-m0/snapshot-before.txt`.

## Prinsipnya

Solusi harus sudah ada di tangan **sebelum** jaringan dimatikan untuk tes.
File ini, skrip M0, dan snapshot TimeShift adalah tiga hal yang disiapkan
sebelum `sudo bash m0-tun.sh` dijalankan — supaya tidak pernah lagi berada
di posisi butuh internet untuk mencari cara memperbaiki internet.
