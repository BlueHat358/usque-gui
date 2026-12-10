#!/usr/bin/env bash
# M2 Tes 3 — konflik TUN (generik, PRD F12/§12): saat TUN/VPN lain aktif,
# start_tun WAJIB ditolak helper dengan stage konflik menyebut interface
# terdeteksi, dan route tidak boleh berubah. Tidak ada deteksi spesifik
# produk apa pun: konflik dideteksi generik seperti helper (iface tun-like
# UP selain usque0, atau default route lewat device selain fisik endpoint).
#
# Pemakaian: bash scripts/m2-test-konflik-tun.sh [argumen seperti m2-test-tun.sh]
# Prasyarat BERKEBALIKAN dengan Tes 1/2: TUN lain harus MENYALA.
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
      echo "Pemakaian: bash scripts/m2-test-konflik-tun.sh [--sni X] [--transport http2|quic] [--endpoint IP] [--port N] [--core PATH] [--config PATH]"
      exit 0
      ;;
    *) echo "argumen tidak dikenal: $1 (pakai --help)"; exit 1 ;;
  esac
done

OUTDIR="$HOME/usque-m2"
mkdir -p "$OUTDIR"
STAMP="$(date +%Y%m%d-%H%M%S)"
LOG="$OUTDIR/m2-konflik-$STAMP.log"
exec > >(tee -a "$LOG") 2>&1

FAIL=0
hasil() {
  echo "[$1] $2"
  [ "$1" = "GAGAL" ] && FAIL=1
  return 0
}

echo "== M2 Tes 3: konflik TUN generik $(date -Is) =="
echo "parameter: transport=$TRANSPORT sni=${SNI:-<default>} endpoint=$ENDPOINT port=$PORT core=$CORE config=$CONFIG"
echo "log: $LOG"

# Deteksi generik mencerminkan helper: iface tun-like UP selain usque0/lo
# (penanda tun type/tap type/wireguard atau nama tun*/tap*/wg*), atau
# default route lewat device selain device fisik endpoint.
detect_other_tun() {
  python3 - "$ENDPOINT" "$IFACE" <<'PY'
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
}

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
# --- prasyarat: TUN lain HARUS aktif ----------------------------------------
echo "-- prasyarat --"
[ "$(id -u)" != "0" ] || { echo "STOP: jalankan sebagai user biasa."; exit 1; }
[ -S "$SOCKET" ] || { echo "STOP: socket helper tidak ada: $SOCKET (install dulu)"; exit 1; }
[ -f "$CONFIG" ] || { echo "STOP: config tidak ditemukan: $CONFIG"; exit 1; }
CFG_MODE="$(stat -c %a "$CONFIG" 2>/dev/null || echo '?')"
[ "$CFG_MODE" = "600" ] || { echo "STOP: config harus mode persis 0600 (helper memvalidasi sebelum cek konflik): $CONFIG mode=$CFG_MODE"; echo "Perbaiki: chmod 600 $CONFIG"; exit 1; }
if ip link show "$IFACE" >/dev/null 2>&1; then
  echo "STOP: $IFACE sudah ada (TUN usque sedang aktif?). Stop dulu, lalu ulangi tes konflik."
  exit 1
fi

OTHER="$(detect_other_tun)"
if [ -z "$OTHER" ]; then
  cat <<'PANDUAN'
STOP: tidak ada TUN lain yang aktif, jadi konflik tidak bisa diuji.
Buat konflik uji dengan salah satu cara:

  (a) Nyalakan VPN/TUN apa pun yang kamu miliki (di mesin BlueHat: Throne
      dengan TUN menyala), lalu jalankan ulang skrip ini.

  (b) Buat dummy TUN khusus tes (tidak membawa trafik, hanya interface):
        sudo ip tuntap add dev tun-uji mode tun
        sudo ip link set tun-uji up
      lalu jalankan ulang skrip ini. Setelah tes selesai, bersihkan:
        sudo ip link del tun-uji

Tidak ada yang diubah oleh skrip ini.
PANDUAN
  exit 1
fi
echo "TUN lain terdeteksi aktif: $OTHER"
FIRST_OTHER="$(echo "$OTHER" | head -1)"

# --- snapshot sebelum ---------------------------------------------------------
snapshot() {
  local d="$1"
  mkdir -p "$d"
  ip route >"$d/route4.txt" 2>/dev/null || true
  ip -6 route >"$d/route6.txt" 2>/dev/null || true
  resolvectl status >"$d/dns.txt" 2>/dev/null || true
}
normalize_route() {
  sed -E 's/ expires [0-9]+sec//g; s/ cache//g; s/[[:space:]]+$//' "$1" | grep -v '^$' | sort
}
SNAP_BEFORE="$OUTDIR/snap-konflik-before-$STAMP"
SNAP_AFTER="$OUTDIR/snap-konflik-after-$STAMP"
snapshot "$SNAP_BEFORE"
echo "snapshot sebelum: $SNAP_BEFORE"

# --- kirim start_tun (harus ditolak) -------------------------------------------
START_JSON="$(python3 -c "
import json,sys
dns=[d for d in (sys.argv[7],sys.argv[8]) if d]
print(json.dumps({
  'cmd':'start_tun','core_path':sys.argv[5],'config_path':sys.argv[6],
  'transport':sys.argv[1],'sni':sys.argv[2],
  'connect_port':int(sys.argv[4]),'endpoint':sys.argv[3],'dns':dns,
}))" "$TRANSPORT" "$SNI" "$ENDPOINT" "$PORT" "$CORE" "$CONFIG" "$DNS_V4" "$DNS_V6")"
echo "-- kirim start_tun (diharapkan DITOLAK): $START_JSON"
RESP="$(helper_cmd "$START_JSON" 180)"
RC=$?
echo "-- respons start_tun --"
echo "$RESP"
echo "-- akhir respons start_tun (kode helper_cmd=$RC) --"

# start_tun asinkron: balasan starting (RC=0) bukan penolakan — penolakan
# konflik muncul lewat polling status sebagai Error stage konflik.
REJECTED=0
if [ "$RC" = "2" ]; then
  REJECTED=1
  hasil LULUS "start_tun ditolak sinkron helper (ok:false)"
elif [ "$RC" = "0" ]; then
  echo "-- polling status: menunggu penolakan konflik (maks 180 detik) --"
  LAST_STAGE=""
  for _ in $(seq 1 180); do
    OUT="$(helper_cmd '{"cmd":"status"}' 10 2>/dev/null)" || true
    LINE="$(echo "$OUT" | tail -1)"
    STAGE="$(echo "$LINE" | grep -oE '"stage"[[:space:]]*:[[:space:]]*"[^"]*"' | head -1)"
    if [ "$STAGE" != "$LAST_STAGE" ]; then
      echo "$LINE"
      LAST_STAGE="$STAGE"
    fi
    if echo "$LINE" | grep -qE '"state"[[:space:]]*:[[:space:]]*"connected"'; then
      RESP="$RESP
$LINE"
      break
    fi
    if echo "$LINE" | grep -qE '"state"[[:space:]]*:[[:space:]]*"(error|cleanup_failed)"'; then
      RESP="$RESP
$LINE"
      REJECTED=1
      break
    fi
    sleep 1
  done
  echo "-- respons helper utuh (start_tun + status akhir) --"
  echo "$RESP"
  echo "-- akhir respons utuh --"
  if [ "$REJECTED" = "1" ]; then
    hasil LULUS "start_tun ditolak helper (Error via status)"
  else
    hasil GAGAL "start_tun DITERIMA padahal TUN lain aktif ($OTHER)"
    echo "Mengirim stop_tun darurat agar state kembali..."
    helper_cmd '{"cmd":"stop_tun"}' 15 || true
    sleep 2
  fi
else
  hasil GAGAL "respons helper tidak jelas (kode $RC) — tempel respons utuh di atas ke chat"
fi

# Stage konflik + nama iface terdeteksi harus disebut.
if echo "$RESP" | grep -qiE 'konflik|conflict'; then
  hasil LULUS "penolakan menyebut stage konflik"
else
  hasil GAGAL "penolakan tidak menyebut konflik/conflict"
fi
MENTION=0
for name in $OTHER; do
  if echo "$RESP" | grep -qF "$name"; then MENTION=1; echo "iface terdeteksi disebut helper: $name"; fi
done
if [ "$MENTION" = "1" ]; then
  hasil LULUS "penolakan menyebut interface terdeteksi ($FIRST_OTHER)"
else
  hasil GAGAL "penolakan tidak menyebut interface terdeteksi ($OTHER)"
fi

# --- route tidak boleh berubah ---------------------------------------------------
snapshot "$SNAP_AFTER"
echo "snapshot sesudah: $SNAP_AFTER"
DIFF_OK=1
diff <(normalize_route "$SNAP_BEFORE/route4.txt") <(normalize_route "$SNAP_AFTER/route4.txt") >"$OUTDIR/diff-konflik-route4-$STAMP.txt" || DIFF_OK=0
diff <(normalize_route "$SNAP_BEFORE/route6.txt") <(normalize_route "$SNAP_AFTER/route6.txt") >"$OUTDIR/diff-konflik-route6-$STAMP.txt" || DIFF_OK=0
if [ "$DIFF_OK" = "1" ]; then
  hasil LULUS "snapshot route sebelum/sesudah tidak berubah"
else
  hasil GAGAL "route BERUBAH saat konflik (lihat $OUTDIR/diff-konflik-route*-$STAMP.txt)"
  cat "$OUTDIR/diff-konflik-route4-$STAMP.txt" "$OUTDIR/diff-konflik-route6-$STAMP.txt" || true
fi
if ip link show "$IFACE" >/dev/null 2>&1; then
  hasil GAGAL "$IFACE terbuat padahal start ditolak"
else
  hasil LULUS "$IFACE tidak terbuat"
fi
# /var/lib/usque-gui mode 0700 root: cek journal lewat sudo (prompt
# password mungkin muncul sekali di sini).
if sudo test -f /var/lib/usque-gui/journal.json; then
  hasil GAGAL "journal terbuat padahal start ditolak (penolakan harus sebelum journal/apply)"
else
  hasil LULUS "journal tidak terbuat (penolakan bersih)"
fi

echo ""
echo "Catatan: bila memakai dummy TUN, bersihkan sekarang: sudo ip link del tun-uji"
if [ "$FAIL" = "0" ]; then
  echo "HASIL M2 Tes 3: LULUS. Log: $LOG"
else
  echo "HASIL M2 Tes 3: GAGAL (lihat [GAGAL] di atas). Log: $LOG"
fi
exit "$FAIL"
