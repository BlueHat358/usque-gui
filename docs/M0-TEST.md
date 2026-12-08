# M0 — Tes CLI Diniboy di CachyOS (Gate Sebelum GUI)

Tujuan M0: membuktikan **TUN** Diniboy bekerja di jaringan BlueHat, bukan hanya proxy.
Proxy lolos tapi TUN gagal = GUI TUN tidak aman dibangun; proyek berhenti dan PRD direvisi.

## Aturan keselamatan

- **Matikan TUN Throne sebelum tes.** Skrip TUN menolak jalan bila `throne-tun` terdeteksi.
- Tes TUN mengubah route + DNS per-link untuk sementara. Skrip mengambil snapshot
  sebelum mengubah apa pun, dan `trap` cleanup berjalan pada selesai, Ctrl+C,
  maupun error. `/etc/resolv.conf` tidak pernah ditimpa.
- Rollback manual bila skrip mati paksa (mis. listrik mati): lihat §Rollback.
- `config.json` berisi `private_key`/`access_token`. Backup, izin 600, jangan
  tempel isinya ke chat/git.

## Langkah -1 — Snapshot TimeShift (opsional, lapisan terakhir)

TimeShift hanya menyimpan filesystem root (default mengecualikan `/home` dan
`/run`). Ia berguna untuk kerusakan **persisten** (paket terinstall, file
`/etc`, unit systemd), bukan untuk route/DNS runtime — yang runtime hilang
dengan cleanup skrip atau reboot. Ambil snapshot manual sebelum install
sebagai jaring pengaman terakhir:

```bash
sudo timeshift --create --comments "sebelum usque M0" --tags O
sudo timeshift --list
```

Restore TimeShift butuh reboot dan mengembalikan **semua** perubahan sistem
sejak snapshot, jadi pakai hanya bila lapisan rollback di bawah gagal.
`config.json` di `~/usque-m0` tidak ikut snapshot (home dikecualikan) —
backup manual di Langkah 2 tetap wajib.

Lapisan rollback M0, dari yang tercepat:
1. Cleanup otomatis skrip (`trap`) — detik.
2. Rollback manual §Rollback — menit, tanpa reboot.
3. Restart NetworkManager / reboot — route & DNS runtime bersih total.
4. Restore TimeShift — hanya untuk kerusakan file/paket persisten.

## Langkah 0 — Install CLI (sekali)

Fungsi: memasang binary `usque` CLI Go Diniboy dari AUR.
Risiko: paket AUR dibangun/dijalankan di mesinmu; baca PKGBUILD saat yay meminta.
Backup: tidak ada yang ditimpa (file baru `/usr/bin/usque`).
Rollback: `sudo pacman -Rns usque-bin`.

```bash
command -v yay paru          # harus ada salah satu; bila tidak ada, berhenti dan lapor
yay -S usque-bin             # baca diff PKGBUILD saat diminta
usque --help
usque version
```

Alternatif tanpa AUR helper: unduh binary rilis resmi Diniboy dari GitHub Releases,
verifikasi checksum rilis, letakkan di `~/usque-m0/usque` dan sesuaikan `USQUE_BIN`.

## Langkah 1 — Preflight (read-only, tanpa sudo)

```bash
bash scripts/m0-preflight.sh
```

Mencatat: yay/paru, versi usque, route awal, `resolvectl status`, ada/tidaknya
`throne-tun`. Tempel outputnya ke chat.

## Langkah 2 — Register (sekali, tanpa sudo)

```bash
mkdir -p ~/usque-m0 && cd ~/usque-m0
usque -c config.json register -n cachyos-m0
chmod 600 config.json
cp config.json config.json.bak && chmod 600 config.json.bak
python3 -c "import json;d=json.load(open('config.json'));print('endpoint_v4:',d.get('endpoint_v4'));print('ipv4:',d.get('ipv4'));print('ipv6:',d.get('ipv6'))"
```

Yang ditempel ke chat hanya tiga baris terakhir itu (endpoint + IP tunnel),
**bukan** isi config.

## Langkah 3 — Tes Proxy (tanpa root, tanpa ubah route/DNS)

```bash
bash scripts/m0-proxy.sh            # QUIC
bash scripts/m0-proxy.sh http2      # hanya bila QUIC gagal
```

Lolos bila output trace menunjukkan `warp=on`. Skrip menghentikan prosesnya
sendiri; tidak ada perubahan sistem.

## Langkah 4 — Tes TUN (sudo, dua tahap dalam satu skrip)

```bash
sudo bash scripts/m0-tun.sh         # QUIC
sudo bash scripts/m0-tun.sh http2   # hanya bila QUIC gagal
```

- **Tahap A (tanpa default route):** interface `usque0` dibuat, lalu
  `curl --interface usque0 .../trace` harus `warp=on`. Ini membuktikan tunnel
  hidup tanpa mempertaruhkan route sistem.
- **Tahap B (default route + DNS):** route endpoint lewat gateway fisik,
  default route metric 1 lewat `usque0`, DNS per-link `1.1.1.1/1.0.0.1` via
  `resolvectl`. Lalu trace biasa, DNS lookup, dan ping diuji.
- Skrip menunggu Enter sebelum cleanup, supaya kamu bisa mencoba browser.
- Cleanup (otomatis): `resolvectl revert`, hapus route yang dipasang, hentikan
  core, lalu diff route terhadap snapshot. Diff harus kosong.

Lolos M0 bila: Tahap A `warp=on`, Tahap B `warp=on`, DNS resolve bekerja,
dan diff cleanup kosong.

## Rollback manual (bila skrip mati paksa)

```bash
sudo resolvectl revert usque0 2>/dev/null || true
sudo ip route del default dev usque0 metric 1 2>/dev/null || true
sudo ip -6 route del default dev usque0 metric 1 2>/dev/null || true
# ganti ENDPOINT/GW/DEV dengan nilai dari output skrip:
sudo ip route del ENDPOINT/32 via GW dev DEV 2>/dev/null || true
sudo pkill -f 'usque.*nativetun' || true
ip route; resolvectl status   # harus kembali seperti snapshot awal
```

Bila route tetap kacau: restart NetworkManager (`sudo systemctl restart NetworkManager`)
mengembalikan default route DHCP; reboot adalah jalan terakhir dan selalu berhasil
karena tidak ada perubahan persisten yang dibuat skrip ini.

## Yang dilaporkan kembali

1. Output `m0-preflight.sh`
2. Tiga baris endpoint/ipv4/ipv6 dari Langkah 2
3. Output `m0-proxy.sh` (baris `warp=`)
4. Output `m0-tun.sh` lengkap, terutama Tahap A/B dan diff cleanup
5. Bila gagal: log core di `~/usque-m0/usque-tun.log` (tanpa config)
