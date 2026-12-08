#!/usr/bin/env bash
# M0 preflight — read-only, no sudo, no changes. Paste the output back.
set -u
USQUE_BIN="${USQUE_BIN:-usque}"

echo "== M0 preflight $(date -Is) =="
echo "-- AUR helper --"
command -v yay paru || echo "TIDAK ADA yay/paru"
echo "-- usque --"
command -v "$USQUE_BIN" || echo "usque belum terinstall"
"$USQUE_BIN" version 2>/dev/null || true
echo "-- kernel TUN --"
ls -l /dev/net/tun 2>/dev/null || echo "/dev/net/tun tidak ada"
echo "-- route awal --"
ip route
ip -6 route 2>/dev/null | head -5
echo "-- DNS --"
resolvectl status 2>/dev/null | head -30
echo "-- TUN lain (Throne harus mati saat tes) --"
ip -o link | grep -i tun || echo "tidak ada interface tun"
echo "-- config M0 --"
if [ -f "$HOME/usque-m0/config.json" ]; then
  ls -l "$HOME/usque-m0/config.json"
  python3 -c "import json;d=json.load(open('$HOME/usque-m0/config.json'));print('endpoint_v4:',d.get('endpoint_v4'));print('ipv4:',d.get('ipv4'));print('ipv6:',d.get('ipv6'))" 2>/dev/null || echo "config tidak terbaca"
else
  echo "config.json belum ada (Langkah 2 belum dijalankan)"
fi
echo "== selesai (tidak ada yang diubah) =="
