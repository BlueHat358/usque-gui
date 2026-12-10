#!/usr/bin/env bash
# M2 Tes 2 — cleanup paksa (PRD §12 "Cleanup paksa").
# Tahap A: start TUN, kill -9 core nativetun -> monitor helper harus
#          membersihkan route/DNS <=10 detik.
# Tahap B: start TUN lagi, kill -9 helper (SIGKILL) -> restart helper ->
#          recovery journal harus membersihkan route/DNS.
# Jalankan sebagai user biasa; kill proses root memakai sudo:
#   bash scripts/m2-test-kill9.sh [argumen sama seperti m2-test-tun.sh]
# Prasyarat sama seperti Tes 1 (TUN/VPN lain mati, persetujuan BlueHat).
set -u

SOCKET="/run/usque-gui/helper.sock"
IFACE="usque0"
SNI="io.ruangguru.com"
TRANSPORT="http2"
ENDPOINT="162.159.198.2"
PORT="443"
CORE="/usr/lib/usque-gui/usque-core"
CONFIG="$HOME/.config/usque-gui/config.json"
DNS_V4="1.1.1.1"
DNS_V6="2606:4700:4700::1111"

while [ $# -gt 0 ]; do
  case "$1" in
    --sni) SNI="$2"; shift 2 ;;
    --transport) TRANSPORT="$2"; shift 2 ;;
    --endpoint) ENDPOINT="$2"; shift 2 ;;
    --port) PORT="$2"; shift 2 ;;
    --core) CORE="$2"; shift 2 ;;
    --config) CONFIG="$2"; shift 2 ;;
    --dns-v4) DNS_V4="$2"; shift 2 ;;
    --dns-v6) DNS_V6="$2"; shift 2 ;;
    -h|--help)
      echo "Pemakaian: bash scripts/m2-test-kill9.sh [--sni X] [--transport http2|quic] [--endpoint IP] [--port N] [--core PATH] [--config PATH]"
      exit 0
      ;;
    *) echo "argumen tidak dikenal: $1 (pakai --help)"; exit 1 ;;
  esac
done

OUTDIR="$HOME/usque-m2"
mkdir -p "$OUTDIR"
STAMP="$(date +%Y%m%d-%H%M%S)"
LOG="$OUTDIR/m2-kill9-$STAMP.log"
exec > >(tee -a "$LOG") 2>&1

FAIL=0
hasil() {
  echo "[$1] $2"
  [ "$1" = "GAGAL" ] && FAIL=1
  return 0
}

echo "== M2 Tes 2: cleanup paksa kill -9 $(date -Is) =="
echo "parameter: transport=$TRANSPORT sni=${SNI:-<default>} endpoint=$ENDPOINT port=$PORT core=$CORE config=$CONFIG"
echo "log: $LOG"

helper_cmd() {
  # Klien socket: kirim satu JSON, cetak balasan helper mentah, keluar
  # 0 (ok:true) / 2 (ok:false) / 1 (transport gagal atau deadline habis).
  # Socket timeout TIDAK menghentikan loop: helper start asinkron bisa
  # sunyi lama (prompt polkit + handshake); yang menentukan hanya
  # deadline keseluruhan (argumen timeout).
  python3 - "$SOCKET" "$@" <<'PYEOF'
import json, socket, sys, time

sock_path = sys.argv[1]
payload = json.loads(sys.argv[2])
timeout = float(sys.argv[3]) if len(sys.argv) > 3 else 30.0

s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(5)
try:
    s.connect(sock_path)
except Exception as e:
    print(f"GAGAL konek socket helper: {e}")
    sys.exit(1)
s.sendall((json.dumps(payload) + "\n").encode())

buf = b""
deadline = time.time() + timeout
while time.time() < deadline:
    try:
        chunk = s.recv(65536)
    except socket.timeout:
        continue
    except Exception as e:
        print(f"GAGAL baca socket helper: {e}")
        sys.exit(1)
    if not chunk:
        break
    buf += chunk
    while b"\n" in buf:
        line, buf = buf.split(b"\n", 1)
        text = line.decode(errors="replace").strip()
        if not text:
            continue
        print("helper:", text)
        sys.stdout.flush()
        try:
            obj = json.loads(text)
        except Exception:
            continue
        if obj.get("ok") is True:
            s.close()
            sys.exit(0)
        if obj.get("ok") is False:
            s.close()
            sys.exit(2)
print(f"GAGAL: tidak ada balasan helper dalam {timeout:.0f} detik")
s.close()
sys.exit(1)
PYEOF
}
STARTED=0
cleanup_trap() {
  if [ "$STARTED" = "1" ]; then
    echo "-- trap cleanup: kirim stop_tun --"
    helper_cmd '{"cmd":"stop_tun"}' 15 || true
    STARTED=0
  fi
}
trap cleanup_trap EXIT INT TERM

route_bersih() { ! ip route 2>/dev/null | grep -q "dev $IFACE"; }
dns_fisik_ok() { getent hosts cloudflare.com >/dev/null 2>&1; }

tunggu_pulih() { # tunggu_pulih <detik> -> 0 bila route bersih + DNS fisik ok
  local maks="$1" i
  for i in $(seq 1 "$maks"); do
    if route_bersih && dns_fisik_ok; then
      echo "pulih setelah ${i} detik (route bersih, DNS fisik resolve)"
      return 0
    fi
    sleep 1
  done
  echo "belum pulih setelah ${maks} detik:"
  ip route | grep "dev $IFACE" || echo "(route $IFACE sudah tidak ada, DNS fisik yang belum resolve)"
  return 1
}

start_tun() {
  local json
  json="$(python3 -c "
import json,sys
dns=[d for d in (sys.argv[7],sys.argv[8]) if d]
print(json.dumps({
  'cmd':'start_tun','core_path':sys.argv[5],'config_path':sys.argv[6],
  'transport':sys.argv[1],'sni':sys.argv[2],
  'connect_port':int(sys.argv[4]),'endpoint':sys.argv[3],'dns':dns,
}))" "$TRANSPORT" "$SNI" "$ENDPOINT" "$PORT" "$CORE" "$CONFIG" "$DNS_V4" "$DNS_V6")"
  echo "-- start_tun: $json"
  # start_tun asinkron: STARTED tetap 1 sesudah terkirim (trap cleanup
  # mengirim stop_tun bila start gagal); hasil akhir via polling status.
  STARTED=1
  helper_cmd "$json" 180 || return 1
  local i out line last_stage=""
  for i in $(seq 1 180); do
    out="$(helper_cmd '{"cmd":"status"}' 10 2>/dev/null)" || true
    line="$(echo "$out" | tail -1)"
    local stage
    stage="$(echo "$line" | grep -oE '"stage"[[:space:]]*:[[:space:]]*"[^"]*"' | head -1)"
    if [ "$stage" != "$last_stage" ]; then
      echo "$line"
      last_stage="$stage"
    fi
    if echo "$line" | grep -qE '"state"[[:space:]]*:[[:space:]]*"connected"'; then
      if ip route show default 2>/dev/null | grep -q "dev $IFACE"; then
        echo "TUN aktif (status connected, default route via $IFACE)"
        return 0
      fi
      echo "status connected tetapi default route tidak via $IFACE"
      return 1
    fi
    if echo "$line" | grep -qE '"state"[[:space:]]*:[[:space:]]*"(error|cleanup_failed)"'; then
      echo "start gagal menurut status helper: $line"
      return 1
    fi
    sleep 1
  done
  echo "tidak connected dalam 180 detik"
  return 1
}

# --- prasyarat --------------------------------------------------------------
echo "-- prasyarat --"
[ "$(id -u)" != "0" ] || { echo "STOP: jalankan sebagai user biasa (sudo dipakai seperlunya di dalam)."; exit 1; }
[ -S "$SOCKET" ] || { echo "STOP: socket helper tidak ada: $SOCKET (install dulu)"; exit 1; }
[ -f "$CONFIG" ] || { echo "STOP: config tidak ditemukan: $CONFIG"; exit 1; }
CFG_MODE="$(stat -c %a "$CONFIG" 2>/dev/null || echo '?')"
[ "$CFG_MODE" = "600" ] || { echo "STOP: config harus mode persis 0600 (helper menolak selain itu): $CONFIG mode=$CFG_MODE"; echo "Perbaiki: chmod 600 $CONFIG"; exit 1; }
# Deteksi TUN lain generik, mencerminkan logika helper (tun-like UP selain
# usque0/lo, atau default route lewat device selain fisik endpoint).
OTHER="$(python3 - "$ENDPOINT" "$IFACE" <<'PY'
import re, subprocess, sys
endpoint, iface = sys.argv[1], sys.argv[2]
def run(args):
    try:
        return subprocess.run(args, capture_output=True, text=True, timeout=10).stdout
    except Exception:
        return ""
found = []
for line in run(["ip", "-d", "-o", "link", "show"]).splitlines():
    m = re.match(r"\d+:\s+([^:@]+)", line)
    if not m:
        continue
    name = m.group(1).strip()
    flags = re.search(r"<([^>]*)>", line)
    up = bool(flags) and "UP" in flags.group(1).split(",")
    low = line.lower()
    tun_like = ("tun type" in low or "tap type" in low or "wireguard" in low
                or name.startswith(("tun", "tap", "wg")))
    if name not in (iface, "lo") and tun_like and up:
        found.append(name)
phys = None
m = re.search(r"\bdev\s+(\S+)", run(["ip", "route", "get", endpoint]))
if m:
    phys = m.group(1)
for line in run(["ip", "route"]).splitlines():
    toks = line.split()
    if toks and toks[0] == "default" and "dev" in toks:
        dev = toks[toks.index("dev") + 1]
        if dev != phys and dev != iface:
            found.append(dev)
print("\n".join(sorted(set(found))))
PY
)"
[ -z "$OTHER" ] || { echo "STOP: TUN/VPN lain aktif: $OTHER — matikan dulu (di mesin BlueHat: Throne)."; exit 1; }
route_bersih || { echo "STOP: route $IFACE sudah ada sebelum tes; bersihkan dulu (docs/M2-TEST.md Rollback)."; exit 1; }
echo "prasyarat: OK"
echo "Skrip ini akan meminta sudo untuk kill proses root. Siapkan password."

# --- Tahap A: kill -9 core ----------------------------------------------------
echo ""
echo "=== TAHAP A: kill -9 core nativetun ==="
if start_tun; then
  hasil LULUS "Tahap A start_tun"
  sleep 2
  CORE_PID="$(pgrep -f 'nativetun' | head -1 || true)"
  if [ -z "$CORE_PID" ]; then
    hasil GAGAL "Tahap A: PID core nativetun tidak ditemukan (pgrep -f nativetun kosong)"
  else
    echo "PID core: $CORE_PID — kill -9 sekarang"
    sudo kill -9 "$CORE_PID" || hasil GAGAL "Tahap A: sudo kill -9 core gagal"
    if tunggu_pulih 10; then
      hasil LULUS "Tahap A: route/DNS pulih <=10 detik setelah core kill -9 (monitor+cleanup helper bekerja)"
    else
      hasil GAGAL "Tahap A: route/DNS TIDAK pulih <=10 detik setelah core kill -9"
    fi
  fi
  # Pastikan state helper konsisten sebelum Tahap B.
  helper_cmd '{"cmd":"stop_tun"}' 15 >/dev/null 2>&1 || true
  STARTED=0
  sleep 2
else
  hasil GAGAL "Tahap A start_tun"
  # STARTED tetap 1: trap cleanup mengirim stop_tun saat skrip keluar.
fi

# --- Tahap B: kill -9 helper + restart ---------------------------------------
echo ""
echo "=== TAHAP B: kill -9 helper, lalu restart (recovery journal) ==="
if start_tun; then
  hasil LULUS "Tahap B start_tun"
  sleep 2
  echo "kill -9 helper: sudo systemctl kill -s SIGKILL usque-helper"
  echo "(unit Restart=on-failure: systemd mungkin me-restart helper sendiri;"
  echo " recovery journal tetap yang diuji, restart eksplisit menyusul bila perlu)"
  sudo systemctl kill -s SIGKILL usque-helper || sudo pkill -9 -f 'usque-helper' || true
  STARTED=0  # helper mati; stop_tun tidak bisa dikirim sampai ia hidup lagi
  sleep 2
  if systemctl is-active --quiet usque-helper; then
    echo "helper sudah active lagi (auto-restart systemd)"
  else
    echo "helper belum active; restart eksplisit: sudo systemctl restart usque-helper"
    sudo systemctl restart usque-helper || hasil GAGAL "Tahap B: systemctl restart usque-helper gagal"
  fi
  # Tunggu socket kembali.
  for _ in 1 2 3 4 5 6 7 8 9 10; do [ -S "$SOCKET" ] && break; sleep 1; done
  [ -S "$SOCKET" ] && echo "socket helper kembali: $SOCKET" || echo "PERINGATAN: socket helper belum kembali"
  if tunggu_pulih 15; then
    hasil LULUS "Tahap B: recovery journal membersihkan route/DNS setelah helper kill -9 + restart"
  else
    hasil GAGAL "Tahap B: route/DNS TIDAK pulih setelah helper restart (recovery journal gagal)"
  fi
  # /var/lib/usque-gui mode 0700 root: cek journal wajib lewat sudo agar
  # tidak false-negative (test -f sebagai user selalu gagal izin).
  if sudo test -f /var/lib/usque-gui/journal.json; then
    hasil GAGAL "Tahap B: journal masih ada setelah recovery (/var/lib/usque-gui/journal.json)"
  else
    hasil LULUS "Tahap B: journal terhapus setelah recovery"
  fi
  helper_cmd '{"cmd":"stop_tun"}' 15 >/dev/null 2>&1 || true
else
  hasil GAGAL "Tahap B start_tun"
  # STARTED tetap 1: trap cleanup mengirim stop_tun saat skrip keluar.
fi

echo ""
if [ "$FAIL" = "0" ]; then
  echo "HASIL M2 Tes 2: LULUS (Tahap A+B). Log: $LOG"
else
  echo "HASIL M2 Tes 2: GAGAL (lihat [GAGAL] di atas). Log: $LOG"
  echo "Rollback manual bila route/DNS tersisa:"
  echo "  sudo systemctl stop usque-helper"
  echo "  sudo resolvectl revert usque0"
  echo "  sudo ip route del default dev usque0 metric 1"
  echo "  sudo ip -6 route del default dev usque0 metric 1"
  echo "  sudo pkill -f 'nativetun'   # core yatim bila ada"
  echo "  ip route; getent hosts cloudflare.com"
  echo "Detail: docs/M2-TEST.md bagian Rollback."
fi
exit "$FAIL"
