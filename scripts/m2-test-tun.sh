#!/usr/bin/env bash
# M2 Tes 1 — TUN lewat helper, tanpa GUI. Skrip berbicara langsung ke
# socket helper dengan JSON (python3), meniru GUI, agar yang teruji murni
# helper+core. Jalankan sebagai user biasa (BUKAN root):
#   bash scripts/m2-test-tun.sh [--sni X] [--transport http2|quic]
#       [--endpoint IP] [--port N] [--core PATH] [--config PATH]
#       [--dns-v4 IP] [--dns-v6 IP] [--no-pause]
# Protokol helper (crates/usque-helper): start_tun membawa core_path,
# config_path, transport, sni, connect_port, endpoint, dns[]; interface
# selalu usque0 dari helper. start/stop TUN melewati polkit
# (auth_admin_keep) — prompt autentikasi admin mungkin muncul sekali.
#
# Prasyarat: helper terinstall+aktif (install-helper-dev.sh), config GUI
# sudah register, TUN/VPN lain MATI, hotspot menyala. Persetujuan BlueHat
# wajib sebelum tes ini (docs/M2-TEST.md). Trap cleanup mengirim stop_tun
# bila skrip mati di tengah.
set -u

SOCKET="/run/usque-gui/helper.sock"
IFACE="usque0"
# Default = winner M0 di jaringan BlueHat (HTTP/2 + SNI bug kuota aplikasi).
SNI="io.ruangguru.com"
TRANSPORT="http2"
ENDPOINT="162.159.198.2"
PORT="443"
CORE="/usr/lib/usque-gui/usque-core"
CONFIG="$HOME/.config/usque-gui/config.json"
DNS_V4="1.1.1.1"
DNS_V6="2606:4700:4700::1111"
PAUSE=1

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
    --no-pause) PAUSE=0; shift ;;
    -h|--help)
      echo "Pemakaian: bash scripts/m2-test-tun.sh [--sni X] [--transport http2|quic] [--endpoint IP] [--port N] [--core PATH] [--config PATH] [--dns-v4 IP] [--dns-v6 IP] [--no-pause]"
      exit 0
      ;;
    *) echo "argumen tidak dikenal: $1 (pakai --help)"; exit 1 ;;
  esac
done

case "$TRANSPORT" in
  http2|quic) ;;
  *) echo "transport harus http2 atau quic: $TRANSPORT"; exit 1 ;;
esac

OUTDIR="$HOME/usque-m2"
mkdir -p "$OUTDIR"
STAMP="$(date +%Y%m%d-%H%M%S)"
LOG="$OUTDIR/m2-tun-$STAMP.log"
exec > >(tee -a "$LOG") 2>&1

FAIL=0
hasil() { # hasil <LULUS|GAGAL> <label>
  echo "[$1] $2"
  [ "$1" = "GAGAL" ] && FAIL=1
  return 0
}

echo "== M2 Tes 1: TUN via helper $(date -Is) =="
echo "parameter: transport=$TRANSPORT sni=${SNI:-<default>} endpoint=$ENDPOINT port=$PORT"
echo "           core=$CORE config=$CONFIG dns=$DNS_V4/$DNS_V6 iface=$IFACE (tetap dari helper)"
echo "log: $LOG"

# --- klien socket helper --------------------------------------------------
# Protokol: satu baris JSON per perintah ke socket Unix; helper membalas
# baris JSON. helper_cmd mencetak semua baris balasan; kode keluar:
# 0 = ada balasan ok/connected, 2 = balasan penolakan (ok:false), 1 = gagal transport.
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

# --- prasyarat ------------------------------------------------------------
echo "-- prasyarat --"
if [ "$(id -u)" = "0" ]; then
  echo "STOP: jalankan sebagai user biasa, bukan root (helper yang root)."
  exit 1
fi
[ -S "$SOCKET" ] || { echo "STOP: socket helper tidak ada: $SOCKET"; echo "Install+aktifkan helper dulu: sudo bash scripts/install-helper-dev.sh"; exit 1; }
[ -f "$CONFIG" ] || { echo "STOP: config tidak ditemukan: $CONFIG (register dulu lewat GUI)"; exit 1; }
CFG_MODE="$(stat -c %a "$CONFIG" 2>/dev/null || echo '?')"
[ "$CFG_MODE" = "600" ] || { echo "STOP: config harus mode persis 0600 (helper menolak selain itu): $CONFIG mode=$CFG_MODE"; echo "Perbaiki: chmod 600 $CONFIG"; exit 1; }
[ -x "$CORE" ] || { echo "STOP: core tidak executable: $CORE"; exit 1; }
command -v python3 >/dev/null || { echo "STOP: python3 tidak ada"; exit 1; }

# Deteksi TUN lain generik, mencerminkan logika helper (parse_link_show_d +
# parse_default_devs di crates/usque-helper): iface tun-like UP selain
# usque0/lo (penanda tun type/tap type/wireguard atau nama tun*/tap*/wg*),
# atau default route lewat device selain device fisik endpoint. Tidak ada
# asumsi produk VPN tertentu.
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
OTHER="$(detect_other_tun)"
if [ -n "$OTHER" ]; then
  echo "STOP: TUN/VPN lain masih aktif: $OTHER"
  echo "Matikan TUN/VPN lain dulu (di mesin BlueHat: Throne), lalu ulangi."
  echo "Untuk tes konflik justru TUN lain harus menyala: scripts/m2-test-konflik-tun.sh"
  exit 1
fi
echo "prasyarat: OK (socket ada, config ada, tidak ada TUN lain)"

# --- snapshot -------------------------------------------------------------
snapshot() {
  local d="$1"
  mkdir -p "$d"
  ip route >"$d/route4.txt" 2>/dev/null || true
  ip -6 route >"$d/route6.txt" 2>/dev/null || true
  resolvectl status >"$d/dns.txt" 2>/dev/null || true
  ip -o link >"$d/link.txt" 2>/dev/null || true
}
normalize_route() {
  # Abaikan baris cache/expires dan urutan baris saat membandingkan.
  sed -E 's/ expires [0-9]+sec//g; s/ cache//g; s/[[:space:]]+$//' "$1" | grep -v '^$' | sort
}
route_diff() { # route_diff <dirA> <dirB> -> 0 bila kosong
  local a="$1" b="$2" rc=0
  diff <(normalize_route "$a/route4.txt") <(normalize_route "$b/route4.txt") >"$OUTDIR/diff-route4-$STAMP.txt" || rc=1
  diff <(normalize_route "$a/route6.txt") <(normalize_route "$b/route6.txt") >"$OUTDIR/diff-route6-$STAMP.txt" || rc=1
  return $rc
}

SNAP_BEFORE="$OUTDIR/snap-before-$STAMP"
SNAP_AFTER="$OUTDIR/snap-after-$STAMP"
snapshot "$SNAP_BEFORE"
echo "snapshot sebelum: $SNAP_BEFORE"

# --- start_tun --------------------------------------------------------------
START_JSON="$(python3 -c "
import json,sys
dns=[d for d in (sys.argv[7],sys.argv[8]) if d]
print(json.dumps({
  'cmd':'start_tun','core_path':sys.argv[5],'config_path':sys.argv[6],
  'transport':sys.argv[1],'sni':sys.argv[2],
  'connect_port':int(sys.argv[4]),'endpoint':sys.argv[3],'dns':dns,
}))" "$TRANSPORT" "$SNI" "$ENDPOINT" "$PORT" "$CORE" "$CONFIG" "$DNS_V4" "$DNS_V6")"
echo "-- kirim start_tun: $START_JSON"
echo "(dengan rule F20 prompt polkit tidak muncul; mode --prompt-polkit: setujui prompt bila muncul)"
# start_tun asinkron: balasan segera {state:"starting"}; hasil akhir
# dibaca lewat polling status. STARTED tetap 1 sesudah terkirim agar
# trap cleanup mengirim stop_tun bila start gagal di tengah jalan.
STARTED=1
if helper_cmd "$START_JSON" 180; then
  echo "start_tun diterima helper (starting); polling status sampai connected/error"
else
  rc=$?
  hasil GAGAL "start_tun ditolak/gagal (kode $rc) — lihat balasan helper di atas"
  echo "HASIL M2 Tes 1: GAGAL di start_tun. Log: $LOG"
  exit 1
fi

# Polling status sampai connected/error (maks 180 detik: prompt polkit
# manusia + handshake MASQUE di jaringan lambat).
echo "-- tunggu connected (polling status, maks 180 detik) --"
CONNECTED=0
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
    CONNECTED=1; break
  fi
  if echo "$LINE" | grep -qE '"state"[[:space:]]*:[[:space:]]*"(error|cleanup_failed)"'; then
    hasil GAGAL "start gagal menurut status helper: $LINE"
    echo "HASIL M2 Tes 1: GAGAL di start_tun. Log: $LOG"
    exit 1
  fi
  sleep 1
done
if [ "$CONNECTED" = "1" ]; then
  hasil LULUS "helper melaporkan connected"
else
  hasil GAGAL "tidak connected dalam 180 detik"
  echo "HASIL M2 Tes 1: GAGAL di start_tun. Log: $LOG"
  exit 1
fi
if ip route show default 2>/dev/null | grep -q "dev $IFACE"; then
  hasil LULUS "default route via $IFACE"
else
  hasil GAGAL "status connected tetapi default route tidak via $IFACE"
fi
sleep 2

# --- verifikasi di dalam tunnel ---------------------------------------------
echo "-- trace Cloudflare (harus warp=on) --"
TRACE="$(curl -s --max-time 15 https://www.cloudflare.com/cdn-cgi/trace || true)"
echo "$TRACE" | grep -E '^(warp|ip|colo|loc)=' || echo "$TRACE"
echo "$TRACE" | grep -q '^warp=on' && hasil LULUS "trace warp=on" || hasil GAGAL "trace bukan warp=on"

echo "-- DNS resolve (getent) --"
if getent hosts cloudflare.com; then hasil LULUS "DNS resolve cloudflare.com"; else hasil GAGAL "DNS resolve cloudflare.com"; fi

echo "-- UDP DNS ke 1.1.1.1:53 (membuktikan UDP lewat tunnel) --"
if python3 - <<'PY'
import socket, struct, sys
# Query A untuk cloudflare.com, ID 0x1234.
qname = b"".join(bytes([len(p)]) + p.encode() for p in "cloudflare.com".split(".")) + b"\x00"
query = struct.pack(">HHHHHH", 0x1234, 0x0100, 1, 0, 0, 0) + qname + struct.pack(">HH", 1, 1)
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(5)
for attempt in (1, 2):
    try:
        s.sendto(query, ("1.1.1.1", 53))
        data, _ = s.recvfrom(2048)
        rid, flags, qd, an = struct.unpack(">HHHH", data[:8])
        print(f"balasan UDP DNS: id={rid:#x} rcode={flags & 0xF} jawaban={an}")
        sys.exit(0 if rid == 0x1234 and an > 0 else 1)
    except Exception as e:
        print(f"percobaan {attempt} gagal: {e}")
sys.exit(1)
PY
then hasil LULUS "UDP DNS 1.1.1.1:53"; else hasil GAGAL "UDP DNS 1.1.1.1:53"; fi

echo "-- ping 1.1.1.1 --"
if ping -c 3 -W 3 1.1.1.1; then hasil LULUS "ping 1.1.1.1"; else echo "[INFO] ping gagal (ICMP bisa diblokir; bukan penentu gate)"; fi

if [ "$PAUSE" = "1" ]; then
  echo ""
  echo "TUN aktif. Coba browser sekarang bila mau. Tekan Enter untuk stop_tun..."
  read -r _ || true
fi

# --- stop + verifikasi cleanup ------------------------------------------------
echo "-- kirim stop_tun --"
helper_cmd '{"cmd":"stop_tun"}' 30 || echo "stop_tun membalas non-ok; lanjut verifikasi cleanup"
STARTED=0
sleep 2

snapshot "$SNAP_AFTER"
echo "snapshot sesudah: $SNAP_AFTER"
if ip route 2>/dev/null | grep -q "dev $IFACE"; then
  hasil GAGAL "route $IFACE masih tersisa setelah stop"
  ip route | grep "dev $IFACE" || true
else
  hasil LULUS "route bersih dari $IFACE setelah stop"
fi
if route_diff "$SNAP_BEFORE" "$SNAP_AFTER"; then
  hasil LULUS "diff snapshot route sebelum/sesudah kosong"
else
  hasil GAGAL "diff snapshot route TIDAK kosong (lihat $OUTDIR/diff-route*-$STAMP.txt)"
  cat "$OUTDIR/diff-route4-$STAMP.txt" "$OUTDIR/diff-route6-$STAMP.txt" || true
fi
if resolvectl status 2>/dev/null | grep -q "Link.*$IFACE"; then
  hasil GAGAL "DNS per-link $IFACE masih tercatat di resolvectl"
else
  hasil LULUS "DNS per-link $IFACE sudah revert"
fi
if getent hosts cloudflare.com >/dev/null; then
  hasil LULUS "DNS resolve via jalur fisik setelah stop"
else
  hasil GAGAL "DNS resolve setelah stop"
fi

echo ""
if [ "$FAIL" = "0" ]; then
  echo "HASIL M2 Tes 1: LULUS (semua butir). Log: $LOG"
else
  echo "HASIL M2 Tes 1: GAGAL (lihat [GAGAL] di atas). Log: $LOG"
  echo "Rollback manual: docs/M2-TEST.md bagian Rollback."
fi
exit "$FAIL"
