#!/usr/bin/env bash
# M0 TUN test — run with sudo. Usage: sudo bash m0-tun.sh [http2]
# Stage A: tunnel alive via curl --interface (no default route touched).
# Stage B: endpoint route + default route (metric 1) + per-link DNS.
# Cleanup always runs via trap; /etc/resolv.conf is never overwritten.
set -u
USQUE_BIN="${USQUE_BIN:-usque}"
CFG="${USQUE_CFG:-$HOME/usque-m0/config.json}"
IFACE="usque0"
EXTRA=()
[ "${1:-}" = "http2" ] && EXTRA+=(--http2)

[ "$(id -u)" = "0" ] || { echo "Jalankan dengan sudo: sudo bash scripts/m0-tun.sh"; exit 1; }
[ -f "$CFG" ] || { echo "config tidak ditemukan: $CFG"; exit 1; }
command -v "$USQUE_BIN" >/dev/null || { echo "usque tidak ditemukan: $USQUE_BIN"; exit 1; }
OTHER_TUN="$(ip -d -o link show 2>/dev/null | awk -F': ' '/tun type|tap type|wireguard/ {print $2}' | grep -vx "$IFACE" | head -1)"
if [ -n "$OTHER_TUN" ]; then
  echo "STOP: TUN/VPN lain aktif: $OTHER_TUN. Matikan TUN lain dulu, lalu ulangi."
  exit 1
fi

ENDPOINT="$(python3 -c "import json;print(json.load(open('$CFG')).get('endpoint_v4',''))" 2>/dev/null)"
[ "${1:-}" = "http2" ] && ENDPOINT="$(python3 -c "import json;d=json.load(open('$CFG'));print(d.get('endpoint_h2_v4') or d.get('endpoint_v4',''))" 2>/dev/null)"
[ -n "$ENDPOINT" ] || { echo "endpoint_v4 kosong di config"; exit 1; }

ROUTE_GET="$(ip route get "$ENDPOINT")"
GW="$(echo "$ROUTE_GET" | awk '{for(i=1;i<=NF;i++) if($i=="via"){print $(i+1); exit}}')"
DEV="$(echo "$ROUTE_GET" | awk '{for(i=1;i<=NF;i++) if($i=="dev"){print $(i+1); exit}}')"
[ -n "$DEV" ] || { echo "tidak bisa menentukan interface fisik dari: $ROUTE_GET"; exit 1; }

SNAP="$HOME/usque-m0/snapshot-before.txt"
mkdir -p "$HOME/usque-m0"
{ ip route; echo ---; ip -6 route; echo ---; resolvectl status; } > "$SNAP" 2>/dev/null
echo "== M0 TUN test (transport: ${1:-quic}) =="
echo "endpoint=$ENDPOINT gateway=${GW:-<none>} dev=$DEV"
echo "snapshot: $SNAP"

LOG="$HOME/usque-m0/usque-tun.log"
APPLIED=0
cleanup() {
  echo "-- cleanup --"
  resolvectl revert "$IFACE" 2>/dev/null || true
  ip route del default dev "$IFACE" metric 1 2>/dev/null || true
  ip -6 route del default dev "$IFACE" metric 1 2>/dev/null || true
  if [ -n "$GW" ]; then ip route del "$ENDPOINT/32" via "$GW" dev "$DEV" 2>/dev/null || true; fi
  [ -n "${PID:-}" ] && kill "$PID" 2>/dev/null
  [ -n "${PID:-}" ] && wait "$PID" 2>/dev/null
  sleep 1
  echo "-- route setelah cleanup (bandingkan dengan snapshot) --"
  ip route
  if ip route | grep -q "dev $IFACE"; then echo "PERINGATAN: route $IFACE masih tersisa"; else echo "route bersih"; fi
}
trap cleanup EXIT INT TERM

"$USQUE_BIN" -c "$CFG" nativetun -n "$IFACE" "${EXTRA[@]}" >"$LOG" 2>&1 &
PID=$!

for i in $(seq 1 30); do
  ip link show "$IFACE" >/dev/null 2>&1 && break
  kill -0 "$PID" 2>/dev/null || { echo "core mati lebih dulu, log:"; tail -30 "$LOG"; exit 1; }
  sleep 1
done
ip link show "$IFACE" >/dev/null 2>&1 || { echo "interface $IFACE tidak muncul, log:"; tail -30 "$LOG"; exit 1; }
ip addr show "$IFACE" | grep -E 'inet|inet6' || true

echo "-- TAHAP A: tunnel hidup? (tanpa default route) --"
if curl -s --max-time 15 --interface "$IFACE" https://www.cloudflare.com/cdn-cgi/trace | tee /tmp/m0-trace-a.txt | grep -q '^warp=on'; then
  echo "TAHAP A: LULUS (warp=on via $IFACE)"
else
  echo "TAHAP A: GAGAL — tunnel tidak membawa traffic. Log:"
  tail -30 "$LOG"
  echo "Coba transport lain: sudo bash scripts/m0-tun.sh http2"
  exit 1
fi

echo "-- TAHAP B: pasang route + DNS per-link --"
if [ -n "$GW" ]; then ip route replace "$ENDPOINT/32" via "$GW" dev "$DEV"; else ip route replace "$ENDPOINT/32" dev "$DEV"; fi
ip route replace default dev "$IFACE" metric 1
ip -6 route replace default dev "$IFACE" metric 1 2>/dev/null || echo "(IPv6 default dilewati)"
resolvectl dns "$IFACE" 1.1.1.1 1.0.0.1
resolvectl domain "$IFACE" '~.'
APPLIED=1
sleep 2

echo "-- trace biasa (harus warp=on) --"
curl -s --max-time 15 https://www.cloudflare.com/cdn-cgi/trace | tee /tmp/m0-trace-b.txt
grep -q '^warp=on' /tmp/m0-trace-b.txt && echo "TAHAP B trace: LULUS" || echo "TAHAP B trace: GAGAL"
echo "-- DNS lookup --"
getent hosts cloudflare.com && echo "DNS: LULUS" || echo "DNS: GAGAL"
echo "-- ping 1.1.1.1 --"
ping -c 3 -W 3 1.1.1.1 || echo "ping gagal (ICMP bisa saja diblokir, bukan penentu)"

echo ""
echo "TUN aktif. Coba browser sekarang bila mau. Tekan Enter untuk cleanup..."
read -r _ || true
echo "HASIL M0 TUN: lihat TAHAP A/B di atas; cleanup berjalan sekarang."
