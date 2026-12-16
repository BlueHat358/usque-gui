#!/usr/bin/env bash
# Copot install dev Usque GUI + helper M2 (pasangan install-helper-dev.sh).
# Idempotent: file/unit yang sudah tidak ada dilewati. Skrip ini hanya
# membaca `ip route` untuk verifikasi akhir, tidak mengubah route sendiri;
# pembersihan route TUN adalah tugas cleanup helper (stop_tun / recovery
# journal), dan rollback manual ada di docs/M2-TEST.md.
#
# Pemakaian: sudo bash scripts/uninstall-helper-dev.sh [--yes]
set -euo pipefail

YES=0
for arg in "$@"; do
  case "$arg" in
    --yes) YES=1 ;;
    -h|--help)
      echo "Pemakaian: sudo bash scripts/uninstall-helper-dev.sh [--yes]"
      exit 0
      ;;
    *) echo "argumen tidak dikenal: $arg (pakai --help)"; exit 1 ;;
  esac
done

SOCKET="/run/usque-gui/helper.sock"
JOURNAL="/var/lib/usque-gui/journal.json"
UNIT="/usr/lib/systemd/system/usque-helper.service"
POLICY="/usr/share/polkit-1/actions/id.bluehat.usque-gui.helper.policy"
RULE="/etc/polkit-1/rules.d/49-usque-gui.rules"
ZT_DESKTOP="/usr/share/applications/usque-gui-zt.desktop"
DESKTOP="/usr/share/applications/usque-gui.desktop"
LIBDIR="/usr/lib/usque-gui"
SHARE_DIR="/usr/share/usque-gui"
GUI_LINK="/usr/local/bin/usque-gui"
CORE_LINK="/usr/local/bin/usque-core"
HELPER_LINK="/usr/local/bin/usque-helper"

# User pemilik artefak per-user (handler ZT per-user, cache staging,
# file state callback): dari sudo/pkexec yang memanggil skrip ini.
TARGET_USER=""
if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
  TARGET_USER="$SUDO_USER"
elif [ -n "${PKEXEC_UID:-}" ]; then
  TARGET_USER="$(getent passwd "$PKEXEC_UID" | cut -d: -f1 || true)"
fi
TARGET_HOME=""
if [ -n "$TARGET_USER" ]; then
  TARGET_HOME="$(getent passwd "$TARGET_USER" | cut -d: -f6 || true)"
fi

if [ "$(id -u)" != "0" ]; then
  echo "STOP: skrip ini menghapus file sistem dan harus jalan sebagai root."
  echo "Jalankan: sudo bash scripts/uninstall-helper-dev.sh"
  exit 1
fi

cat <<'PENJELASAN'
== Uninstall dev Usque GUI + helper M2 ==

FUNGSI
  Menghentikan+menonaktifkan usque-helper, menghapus unit systemd, policy
  polkit, rule polkit tanpa-prompt (F20), handler callback Zero Trust
  sistem dan per-user, entri menu + ikon, /usr/lib/usque-gui (termasuk
  core terpasang usque-core), /usr/local/bin/usque-core,
  /usr/local/bin/usque-helper, symlink /usr/local/bin/usque-gui,
  /usr/share/usque-gui (skrip+packaging+VERSION), cache
  staging ~/.cache/usque-gui, dan file state callback (zt-pending.json,
  zt-token.txt, gui.lock), lalu systemctl daemon-reload. Sesudah uninstall,
  otorisasi TUN tanpa password ikut hilang (privilege sekali-pasang dicabut).

RISIKO / YANG TIDAK DIHAPUS
  - Config WARP ~/.config/usque-gui TIDAK dihapus (hapus manual bila mau).
  - File backup *.bak-<timestamp> dari install TIDAK dihapus; daftarnya
    dicetak di akhir agar bisa dibersihkan manual. Pengecualian: backup
    rule polkit ikut dihapus bersama rule-nya (keputusan F20: uninstall
    bersih mencabut privilege tanpa sisa).
  - /var/lib/usque-gui (journal) TIDAK dihapus otomatis: bila journal
    masih ada, route/DNS mungkin masih perlu dibersihkan (lihat peringatan
    di bawah dan rollback manual docs/M2-TEST.md).

CARA KEMBALI (pasang lagi)
  sudo bash scripts/install-helper-dev.sh
PENJELASAN

# --- journal: coba recovery sopan dulu, lalu peringatkan ------------------
# Bila TUN aktif, cara teraman adalah meminta helper stop_tun (cleanup
# journal) selagi helper masih hidup. Bila socket tidak ada / perintah
# gagal, journal dibiarkan dan pengguna diperingatkan sebelum lanjut.
if [ -f "$JOURNAL" ] && [ -S "$SOCKET" ]; then
  echo "Journal ada dan socket helper hidup; mencoba stop_tun sopan dulu..."
  python3 - "$SOCKET" <<'PY' || true
import json, socket, sys
sock_path = sys.argv[1]
try:
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(10)
    s.connect(sock_path)
    s.sendall((json.dumps({"cmd": "stop_tun"}) + "\n").encode())
    data = s.recv(65536)
    print("respons helper:", data.decode(errors="replace").strip())
    s.close()
except Exception as e:
    print(f"stop_tun gagal ({e}); lanjut ke peringatan journal.")
PY
  sleep 2
fi

if [ -f "$JOURNAL" ]; then
  echo ""
  echo "PERINGATAN: journal pemulihan masih ada: $JOURNAL"
  echo "Route/DNS TUN mungkin belum dibersihkan. Ringkasan journal:"
  python3 - "$JOURNAL" <<'PY' || echo "(journal tidak terbaca sebagai JSON; lihat manual: sudo cat $JOURNAL)"
import json, sys
d = json.load(open(sys.argv[1]))
print("  endpoint :", d.get("endpoint"))
print("  iface    :", d.get("iface"))
print("  gateway  :", d.get("gateway"))
print("  dev      :", d.get("dev"))
applied = d.get("applied") or []
print(f"  applied  : {len(applied)} perintah tercatat")
for a in applied:
    print("   -", a)
PY
  echo "Setelah uninstall, bila route usque0 tersisa, bersihkan manual:"
  echo "  sudo resolvectl revert usque0"
  echo "  sudo ip route del default dev usque0 metric 1"
  echo "  (detail lengkap: docs/M2-TEST.md bagian Rollback)"
fi

if [ "$YES" != "1" ]; then
  printf 'lanjut uninstall? [y/N] '
  read -r jawab || jawab=""
  case "$jawab" in
    y|Y|ya|Ya|YA) ;;
    *) echo "Dibatalkan. Tidak ada yang diubah."; exit 0 ;;
  esac
fi

echo "-- hentikan helper --"
systemctl stop usque-helper 2>/dev/null || echo "(usque-helper tidak berjalan / tidak ada unit; dilewati)"
systemctl disable usque-helper 2>/dev/null || echo "(disable dilewati)"

echo "-- hapus file --"
rm -f "$UNIT" && echo "hapus: $UNIT"
rm -f "$POLICY" && echo "hapus: $POLICY"
# Handler callback Zero Trust (F25/m8): file sistem dicabut; handler
# per-user (~/.local/share/applications) milik user tidak disentuh.
rm -f "$ZT_DESKTOP" && echo "hapus: $ZT_DESKTOP"
# Entri menu + ikon (M4): file sistem dicabut; salinan per-user di
# ~/.local/share tidak disentuh.
rm -f "$DESKTOP" && echo "hapus: $DESKTOP"
rm -f /usr/share/icons/hicolor/scalable/apps/usque-gui.svg
for sz in 256 128 64 48 32; do
  rm -f "/usr/share/icons/hicolor/${sz}x${sz}/apps/usque-gui.png"
done
echo "hapus: ikon usque-gui (hicolor scalable + 256/128/64/48/32)"
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
# Rule tanpa-prompt + backup-nya: polkit hanya membaca *.rules, jadi
# .bak-<timestamp> memang tidak aktif, tetapi uninstall bersih menghapus
# keduanya agar privilege tanpa password tidak tertinggal dalam bentuk
# apa pun (F20).
if [ -f "$RULE" ]; then
  rm -f "$RULE"
  echo "hapus: $RULE (otorisasi tanpa prompt dicabut)"
fi
for bak in "$RULE".bak-*; do
  [ -e "$bak" ] || continue
  rm -f "$bak"
  echo "hapus: $bak"
done
if [ -d "$LIBDIR" ]; then
  rm -rf "$LIBDIR"
  echo "hapus: $LIBDIR"
fi
if [ -d "$SHARE_DIR" ]; then
  rm -rf "$SHARE_DIR"
  echo "hapus: $SHARE_DIR"
fi
# Core/helper terpasang di /usr/local/bin (jalur TUN memakai core
# terpasang root-owned): cabut juga bila ada.
rm -f "$CORE_LINK" && echo "hapus: $CORE_LINK"
rm -f "$HELPER_LINK" && echo "hapus: $HELPER_LINK"
if [ -L "$GUI_LINK" ] && [ "$(readlink "$GUI_LINK")" = "/usr/lib/usque-gui/usque-gui" ]; then
  rm -f "$GUI_LINK"
  echo "hapus: $GUI_LINK"
elif [ -e "$GUI_LINK" ]; then
  echo "dibiarkan: $GUI_LINK (bukan symlink milik install ini)"
fi

echo "-- hapus artefak per-user --"
if [ -n "$TARGET_HOME" ] && [ -d "$TARGET_HOME" ]; then
  USER_APPS="$TARGET_HOME/.local/share/applications"
  rm -f "$USER_APPS/usque-gui-zt.desktop" && echo "hapus: $USER_APPS/usque-gui-zt.desktop"
  rm -f "$USER_APPS/usque-gui.desktop" && echo "hapus: $USER_APPS/usque-gui.desktop"
  # mimeapps: buang baris yang menunjuk handler/entri usque-gui.
  for mimeapps in "$TARGET_HOME/.config/mimeapps.list" "$USER_APPS/mimeapps.list"; do
    if [ -f "$mimeapps" ] && grep -q "usque-gui" "$mimeapps"; then
      sed -i '/usque-gui/d' "$mimeapps"
      echo "bersihkan: $mimeapps (baris usque-gui dibuang)"
    fi
  done
  if command -v update-desktop-database >/dev/null 2>&1; then
    runuser -u "$TARGET_USER" -- update-desktop-database "$USER_APPS" >/dev/null 2>&1 || true
  fi
  # Cache staging install (payload pkexec) milik GUI.
  rm -rf "$TARGET_HOME/.cache/usque-gui" && echo "hapus: $TARGET_HOME/.cache/usque-gui"
  # File state callback di folder config (config itu sendiri tidak
  # dihapus skrip ini; penghapusan config adalah pilihan GUI).
  for state_file in zt-pending.json zt-token.txt gui.lock; do
    rm -f "$TARGET_HOME/.config/usque-gui/$state_file" && echo "hapus: $TARGET_HOME/.config/usque-gui/$state_file"
  done
else
  echo "(user pemilik tidak terdeteksi dari SUDO_USER/PKEXEC_UID; artefak per-user dilewati)"
fi

systemctl daemon-reload

echo "-- verifikasi (hanya membaca) --"
if ip route 2>/dev/null | grep -q "dev usque0"; then
  echo "PERINGATAN: ip route masih memuat usque0:"
  ip route | grep "dev usque0" || true
  echo "Bersihkan manual sesuai docs/M2-TEST.md bagian Rollback, atau reboot."
else
  echo "ip route: bersih dari usque0"
fi
if systemctl is-active --quiet usque-helper 2>/dev/null; then
  echo "PERINGATAN: usque-helper masih active"
else
  echo "usque-helper: tidak active"
fi
if [ -f "$JOURNAL" ]; then
  echo "journal masih ada di $JOURNAL (sengaja tidak dihapus; hapus manual"
  echo "hanya setelah route/DNS dipastikan bersih)."
fi

echo "-- verifikasi sisa artefak --"
REMAINING=0
check_gone() {
  if [ -e "$1" ] || [ -L "$1" ]; then
    echo "MASIH ADA: $1"
    REMAINING=$((REMAINING + 1))
  fi
}
check_gone "$UNIT"
check_gone "$POLICY"
check_gone "$RULE"
check_gone "$ZT_DESKTOP"
check_gone "$DESKTOP"
check_gone "$LIBDIR"
check_gone "$SHARE_DIR"
check_gone "$CORE_LINK"
check_gone "$HELPER_LINK"
if [ -L "$GUI_LINK" ] && [ "$(readlink "$GUI_LINK")" = "/usr/lib/usque-gui/usque-gui" ]; then
  check_gone "$GUI_LINK"
fi
check_gone /usr/share/icons/hicolor/scalable/apps/usque-gui.svg
for sz in 256 128 64 48 32; do
  check_gone "/usr/share/icons/hicolor/${sz}x${sz}/apps/usque-gui.png"
done
if [ -n "$TARGET_HOME" ]; then
  check_gone "$TARGET_HOME/.local/share/applications/usque-gui-zt.desktop"
  check_gone "$TARGET_HOME/.local/share/applications/usque-gui.desktop"
  check_gone "$TARGET_HOME/.cache/usque-gui"
  check_gone "$TARGET_HOME/.config/usque-gui/zt-pending.json"
  check_gone "$TARGET_HOME/.config/usque-gui/zt-token.txt"
  check_gone "$TARGET_HOME/.config/usque-gui/gui.lock"
fi
if [ "$REMAINING" -eq 0 ]; then
  echo "verifikasi sisa: bersih (tidak ada artefak uninstall yang tertinggal)"
else
  echo "verifikasi sisa: $REMAINING artefak masih ada (lihat MASIH ADA di atas)"
fi

echo "-- file backup install yang tersisa (hapus manual bila tidak perlu) --"
ls -1 /usr/lib/systemd/system/usque-helper.service.bak-* \
      /usr/share/polkit-1/actions/id.bluehat.usque-gui.helper.policy.bak-* \
      /usr/local/bin/usque-gui.bak-* 2>/dev/null || echo "(tidak ada)"
echo "Uninstall selesai. Config WARP di ~/.config/usque-gui tidak disentuh."
if [ "$REMAINING" -ne 0 ]; then
  echo "PERINGATAN: uninstall belum bersih; hapus sisa di atas manual."
  exit 1
fi
