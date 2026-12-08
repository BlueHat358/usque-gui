#!/usr/bin/env bash
# M0 proxy test — no root, no route/DNS changes. Usage: m0-proxy.sh [http2]
set -u
USQUE_BIN="${USQUE_BIN:-usque}"
CFG="${USQUE_CFG:-$HOME/usque-m0/config.json}"
PORT="${USQUE_PORT:-1080}"
EXTRA=()
[ "${1:-}" = "http2" ] && EXTRA+=(--http2)

[ -f "$CFG" ] || { echo "config tidak ditemukan: $CFG (jalankan Langkah 2 dulu)"; exit 1; }
command -v "$USQUE_BIN" >/dev/null || { echo "usque tidak ditemukan: $USQUE_BIN"; exit 1; }

LOG="$HOME/usque-m0/usque-proxy.log"
echo "== M0 proxy test (transport: ${1:-quic}) =="
"$USQUE_BIN" -c "$CFG" socks -b 127.0.0.1 -p "$PORT" "${EXTRA[@]}" >"$LOG" 2>&1 &
PID=$!
cleanup() { kill "$PID" 2>/dev/null; wait "$PID" 2>/dev/null; }
trap cleanup EXIT INT TERM

for i in $(seq 1 20); do
  curl -s --max-time 5 -x "socks5h://127.0.0.1:$PORT" https://www.cloudflare.com/cdn-cgi/trace > /tmp/m0-trace.txt 2>/dev/null && break
  kill -0 "$PID" 2>/dev/null || { echo "core mati lebih dulu, log:"; tail -20 "$LOG"; exit 1; }
  sleep 1
done

echo "-- trace via SOCKS5 --"
cat /tmp/m0-trace.txt
if grep -q '^warp=on' /tmp/m0-trace.txt; then
  echo "HASIL PROXY: LULUS (warp=on)"
else
  echo "HASIL PROXY: GAGAL — coba: bash scripts/m0-proxy.sh http2"
  echo "log core: $LOG"; tail -20 "$LOG"
  exit 1
fi
