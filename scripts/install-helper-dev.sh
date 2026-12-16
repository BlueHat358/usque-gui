#!/usr/bin/env bash
# Pasang artifact dev Usque GUI + helper M2 ke sistem (dijalankan BlueHat
# dengan sudo di CachyOS). Idempotent: file lama di-backup .bak-<timestamp>
# sebelum ditimpa. Lihat docs/M2-TEST.md untuk urutan tes sesudah install.
#
# Pemakaian: sudo bash scripts/install-helper-dev.sh [DIR_ARTIFACT] [--yes]
#              [--prompt-polkit] [--user <username>] [--version <x.y.z>]
#   --version: versi komponen yang dipasang, dicatat ke
#   /usr/lib/usque-gui/VERSION (default: file VERSION di root paket;
#   GUI staging menulisnya dari versi paket berjalan).
#   DIR_ARTIFACT default ./dist, berisi: usque-gui, usque-helper,
#   usque-core-dev (fallback diterima: usque-core, usque).
#   Default (F20): pasang rule polkit khusus user penginstall agar
#   start/stop TUN sesudah install tanpa prompt password.
#   --prompt-polkit: lewati rule (perilaku lama auth_admin_keep).
#   --user <username>: user pemilik rule (default $SUDO_USER).
set -euo pipefail

YES=0
PROMPT_POLKIT=0
RULE_USER=""
INSTALL_VERSION=""
ARTIFACT_DIR="./dist"
while [ "$#" -gt 0 ]; do
  case "$1" in
    --yes) YES=1 ;;
    --prompt-polkit) PROMPT_POLKIT=1 ;;
    --user)
      shift
      [ "$#" -gt 0 ] || { echo "--user butuh nilai username"; exit 1; }
      RULE_USER="$1"
      ;;
    --user=*) RULE_USER="${1#--user=}" ;;
    --version)
      shift
      [ "$#" -gt 0 ] || { echo "--version butuh nilai x.y.z"; exit 1; }
      INSTALL_VERSION="$1"
      ;;
    --version=*) INSTALL_VERSION="${1#--version=}" ;;
    -h|--help)
      echo "Pemakaian: sudo bash scripts/install-helper-dev.sh [DIR_ARTIFACT] [--yes] [--prompt-polkit] [--user <username>] [--version <x.y.z>]"
      echo "  DIR_ARTIFACT default ./dist (berisi usque-gui, usque-helper, usque-core-dev)"
      echo "  --prompt-polkit: jangan pasang rule tanpa-prompt (prompt auth_admin_keep seperti semula)"
      echo "  --user <username>: user pemilik rule polkit (default: \$SUDO_USER)"
      exit 0
      ;;
    -*) echo "argumen tidak dikenal: $1 (pakai --help)"; exit 1 ;;
    *) ARTIFACT_DIR="$1" ;;
  esac
  shift
done

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UNIT_SRC="$REPO_ROOT/packaging/systemd/usque-helper.service"
POLICY_SRC="$REPO_ROOT/packaging/polkit/id.bluehat.usque-gui.helper.policy"
RULE_TEMPLATE="$REPO_ROOT/packaging/polkit/49-usque-gui.rules.in"
RULE_DEST="/etc/polkit-1/rules.d/49-usque-gui.rules"
ZT_DESKTOP_TEMPLATE="$REPO_ROOT/packaging/desktop/usque-gui-zt.desktop.in"
ZT_DESKTOP_DEST="/usr/share/applications/usque-gui-zt.desktop"
DESKTOP_SRC="$REPO_ROOT/packaging/desktop/usque-gui.desktop"
DESKTOP_DEST="/usr/share/applications/usque-gui.desktop"
ICONS_DIR="$REPO_ROOT/packaging/icons"
# Versi komponen terpasang (F27 Bug 1): dicatat ke
# /usr/lib/usque-gui/VERSION agar GUI bisa membandingkan versi
# paket berjalan vs komponen terpasang. Sumber: --version, lalu
# file VERSION di root paket (zip/AppImage/staging GUI).
if [ -z "$INSTALL_VERSION" ] && [ -f "$REPO_ROOT/VERSION" ]; then
  INSTALL_VERSION="$(head -n1 "$REPO_ROOT/VERSION" | tr -d ' \t\r')"
fi
INSTALL_VERSION="${INSTALL_VERSION#v}"
if [ -n "$INSTALL_VERSION" ] && ! printf '%s' "$INSTALL_VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$'; then
  echo "STOP: versi tidak valid: '$INSTALL_VERSION' (pola x.y.z)"
  exit 1
fi
SOCKET="/run/usque-gui/helper.sock"
JOURNAL="/var/lib/usque-gui/journal.json"
TS="$(date +%Y%m%d-%H%M%S)"

# --- user pemilik rule polkit (F20) --------------------------------------
# Rule hanya dipasang untuk satu user: penginstall (--user atau
# $SUDO_USER). Username divalidasi ketat sebelum masuk file rule
# (file rule adalah kode JavaScript polkit; karakter aneh tidak boleh
# lolos ke dalamnya).
if [ "$PROMPT_POLKIT" != "1" ]; then
  if [ -z "$RULE_USER" ]; then
    RULE_USER="${SUDO_USER:-}"
  fi
  # Jalur pkexec (wizard GUI): SUDO_USER kosong, pkexec mengisi
  # PKEXEC_UID = uid user pemanggil.
  if [ -z "$RULE_USER" ] && [ -n "${PKEXEC_UID:-}" ]; then
    RULE_USER="$(id -nu "$PKEXEC_UID" 2>/dev/null || true)"
  fi
  if [ -z "$RULE_USER" ]; then
    echo "STOP: tidak bisa menentukan user pemilik rule polkit."
    echo "Jalankan lewat sudo dari user desktopmu, atau beri --user <username>,"
    echo "atau pakai --prompt-polkit untuk perilaku prompt lama."
    exit 1
  fi
  if ! printf '%s' "$RULE_USER" | grep -Eq '^[a-z_][a-z0-9_-]*$'; then
    echo "STOP: username tidak valid untuk rule polkit: '$RULE_USER'"
    echo "Pola yang diterima: ^[a-z_][a-z0-9_-]*\$"
    exit 1
  fi
  if ! id -u "$RULE_USER" >/dev/null 2>&1; then
    echo "STOP: user '$RULE_USER' tidak ditemukan di sistem ini."
    exit 1
  fi
fi

if [ "$(id -u)" != "0" ]; then
  echo "STOP: skrip ini memasang file sistem dan harus jalan sebagai root."
  echo "Jalankan: sudo bash scripts/install-helper-dev.sh $ARTIFACT_DIR"
  exit 1
fi

# Journal ada = TUN mungkin sedang aktif / cleanup belum selesai. Menimpa
# binary di tengah state itu berbahaya; berhenti sebelum mengubah apa pun.
if [ -f "$JOURNAL" ]; then
  echo "STOP: journal pemulihan masih ada: $JOURNAL"
  echo "Artinya TUN usque0 mungkin aktif atau cleanup sebelumnya belum tuntas."
  echo "Selesaikan dulu: disconnect dari GUI, atau jalankan cleanup manual"
  echo "di docs/M2-TEST.md (bagian Rollback), lalu ulangi install."
  echo "Skrip ini tidak menimpa state TUN aktif."
  exit 1
fi

# --- cari artifact -------------------------------------------------------
GUI_SRC="$ARTIFACT_DIR/usque-gui"
# Layout AppImage/sistem: artifact di usr/lib/usque-gui, GUI di usr/bin.
if [ ! -f "$GUI_SRC" ] && [ -f "$ARTIFACT_DIR/../../bin/usque-gui" ]; then
  GUI_SRC="$ARTIFACT_DIR/../../bin/usque-gui"
fi
HELPER_SRC="$ARTIFACT_DIR/usque-helper"
CORE_SRC=""
for cand in usque-core-dev usque-core usque; do
  if [ -f "$ARTIFACT_DIR/$cand" ]; then CORE_SRC="$ARTIFACT_DIR/$cand"; break; fi
done
missing=0
[ -f "$GUI_SRC" ] || { echo "artifact tidak ditemukan: $GUI_SRC"; missing=1; }
[ -f "$HELPER_SRC" ] || { echo "artifact tidak ditemukan: $HELPER_SRC"; missing=1; }
[ -n "$CORE_SRC" ] || { echo "artifact core tidak ditemukan di $ARTIFACT_DIR (cari: usque-core-dev/usque-core/usque)"; missing=1; }
[ -f "$UNIT_SRC" ] || { echo "file packaging tidak ditemukan: $UNIT_SRC"; missing=1; }
[ -f "$POLICY_SRC" ] || { echo "file packaging tidak ditemukan: $POLICY_SRC"; missing=1; }
[ -f "$ZT_DESKTOP_TEMPLATE" ] || { echo "file packaging tidak ditemukan: $ZT_DESKTOP_TEMPLATE"; missing=1; }
[ -f "$DESKTOP_SRC" ] || { echo "file packaging tidak ditemukan: $DESKTOP_SRC"; missing=1; }
[ -f "$ICONS_DIR/usque-gui.svg" ] || { echo "file packaging tidak ditemukan: $ICONS_DIR/usque-gui.svg"; missing=1; }
if [ "$PROMPT_POLKIT" != "1" ]; then
  [ -f "$RULE_TEMPLATE" ] || { echo "template rule polkit tidak ditemukan: $RULE_TEMPLATE"; missing=1; }
fi
[ "$missing" = "0" ] || { echo "Unduh/ekstrak artifact dev dulu, lalu ulangi. Tidak ada yang diubah."; exit 1; }

if [ "$PROMPT_POLKIT" = "1" ]; then
  RULE_EXPLAIN="  Rule polkit tanpa-prompt: TIDAK dipasang (--prompt-polkit).
  Start/stop TUN akan meminta password admin (auth_admin_keep)."
else
  RULE_EXPLAIN="  Rule polkit tanpa-prompt (F20):
    template      -> $RULE_TEMPLATE
    terpasang ke  -> $RULE_DEST
    isi rule      -> action id.bluehat.usque-gui.helper = YES hanya
                     untuk user '$RULE_USER' pada sesi lokal aktif.
  Sesudah install ini, user '$RULE_USER' bisa start/stop TUN tanpa
  prompt password lagi (password hanya diminta sekali: sudo install
  ini). Prompt kembali bila rule dihapus / install --prompt-polkit."
fi

cat <<PENJELASAN
== Install dev Usque GUI + helper M2 ==

FUNGSI
  Memasang tiga binary dan file sistem:
    usque-helper  -> /usr/lib/usque-gui/usque-helper   (daemon root via systemd)
    usque-gui     -> /usr/lib/usque-gui/usque-gui      (GUI user biasa)
    core Go       -> /usr/lib/usque-gui/usque-core     (di-spawn GUI/helper)
    symlink       -> /usr/lib/usque-gui/usque -> usque-core
                     (GUI mencari core: env USQUE_CORE, lalu "usque" di
                     samping executable GUI, lalu "usque-core", lalu PATH)
    symlink       -> /usr/local/bin/usque-gui -> /usr/lib/usque-gui/usque-gui
    unit systemd  -> /usr/lib/systemd/system/usque-helper.service
    policy polkit -> /usr/share/polkit-1/actions/id.bluehat.usque-gui.helper.policy
    skrip+packaging -> /usr/share/usque-gui/{scripts,packaging}
                     (agar GUI terpasang menemukan skrip
                     install/uninstall tanpa folder paket)
    versi         -> /usr/lib/usque-gui/VERSION (${INSTALL_VERSION:-tidak tercatat})
    entri menu    -> /usr/share/applications/usque-gui.desktop
    ikon          -> /usr/share/icons/hicolor/{scalable,256x256,128x128,64x64,48x48,32x32}/apps/usque-gui.*
$RULE_EXPLAIN
  Lalu: systemctl daemon-reload + enable + restart usque-helper
  (restart memastikan binary baru yang jalan, bukan daemon lama).
  Helper hanya mengubah route/DNS saat kamu connect TUN dari GUI/tes;
  install ini sendiri tidak mengubah route/DNS apa pun.

RISIKO
  - Helper berjalan sebagai root dan kelak mengubah route/DNS saat TUN
    dinyalakan; tes TUN wajib persetujuan dulu dan TUN/VPN lain harus mati
    (kecuali tes konflik). Rollback manual ada di docs/M2-TEST.md.
  - Bila rule polkit tanpa-prompt terpasang, proses APA PUN yang
    berjalan sebagai user pemilik rule pada sesi lokal aktif bisa
    start/stop TUN lewat helper tanpa password. Ini setara model
    privilege sekali-pasang seperti setcap core Throne. Helper tetap
    memvalidasi peer UID socket (hanya pemilik sesi yang dicatat) dan
    enum perintah tertutup (start/stop/status saja, tanpa shell
    bebas), tetapi prompt password sebagai gerbang tambahan hilang.
    Bila itu tidak diinginkan, batalkan dan ulangi dengan
    --prompt-polkit.
  - /usr/local/bin/usque TIDAK dibuat: nama "usque" di PATH bisa menaungi
    CLI usque dari AUR yang dipakai skrip M0. GUI menemukan core lewat
    symlink sibling di atas, jadi PATH tidak perlu disentuh.

BACKUP
  Setiap file tujuan yang sudah ada disalin ke <file>.bak-<timestamp>
  sebelum ditimpa. Config WARP di ~/.config/usque-gui tidak disentuh.

CARA KEMBALI (uninstall)
  sudo bash scripts/uninstall-helper-dev.sh
  Menghentikan+menonaktifkan helper, menghapus unit/policy/binary/rule
  polkit di atas, lalu daemon-reload. Reboot juga selalu membersihkan
  route/DNS runtime.
PENJELASAN

echo "Artifact: GUI=$GUI_SRC HELPER=$HELPER_SRC CORE=$CORE_SRC"
if [ "$YES" != "1" ]; then
  printf 'lanjut? [y/N] '
  read -r jawab || jawab=""
  case "$jawab" in
    y|Y|ya|Ya|YA) ;;
    *) echo "Dibatalkan. Tidak ada yang diubah."; exit 0 ;;
  esac
fi

backup_file() {
  local dest="$1"
  if [ -e "$dest" ] || [ -L "$dest" ]; then
    cp -a "$dest" "$dest.bak-$TS"
    echo "backup: $dest -> $dest.bak-$TS"
  fi
}

install_file() {
  local src="$1" dest="$2" mode="$3"
  backup_file "$dest"
  install -m "$mode" "$src" "$dest"
  echo "pasang: $dest ($mode)"
}

install_symlink() {
  local target="$1" dest="$2"
  if [ -L "$dest" ] && [ "$(readlink "$dest")" = "$target" ]; then
    echo "symlink sudah benar: $dest -> $target"
    return
  fi
  backup_file "$dest"
  ln -sfn "$target" "$dest"
  echo "symlink: $dest -> $target"
}

mkdir -p /usr/lib/usque-gui
install_file "$HELPER_SRC" /usr/lib/usque-gui/usque-helper 0755
install_file "$GUI_SRC" /usr/lib/usque-gui/usque-gui 0755
install_file "$CORE_SRC" /usr/lib/usque-gui/usque-core 0755
install_symlink usque-core /usr/lib/usque-gui/usque
install_symlink /usr/lib/usque-gui/usque-gui /usr/local/bin/usque-gui
install_file "$UNIT_SRC" /usr/lib/systemd/system/usque-helper.service 0644
install_file "$POLICY_SRC" /usr/share/polkit-1/actions/id.bluehat.usque-gui.helper.policy 0644

# --- handler callback Zero Trust (F25/m8) ---------------------------------
# File .desktop sistem menangkap scheme com.cloudflare.warp:// agar
# token enrollment terisi otomatis sesudah login SSO. Default scheme
# ditetapkan untuk user penginstall saja (best-effort seperti
# verifikasi polkit); GUI juga bisa mendaftarkan handler per-user
# sendiri saat Dapatkan token ditekan. Scheme yang sama dipakai
# klien WARP resmi: handler default hanya berlaku sesi user ini.
ZT_TMP="$(mktemp)"
sed "s|@USQUE_GUI_EXE@|/usr/local/bin/usque-gui|g" "$ZT_DESKTOP_TEMPLATE" > "$ZT_TMP"
if grep -q '@USQUE_GUI_EXE@' "$ZT_TMP"; then
  echo "STOP: render .desktop callback gagal (placeholder tersisa)."
  rm -f "$ZT_TMP"
  exit 1
fi
mkdir -p /usr/share/applications
install_file "$ZT_TMP" "$ZT_DESKTOP_DEST" 0644
rm -f "$ZT_TMP"

# --- entri menu + ikon (M4) -------------------------------------------------
install_file "$DESKTOP_SRC" "$DESKTOP_DEST" 0644
mkdir -p /usr/share/icons/hicolor/scalable/apps
install_file "$ICONS_DIR/usque-gui.svg" /usr/share/icons/hicolor/scalable/apps/usque-gui.svg 0644
for sz in 256 128 64 48 32; do
  if [ -f "$ICONS_DIR/usque-gui-$sz.png" ]; then
    mkdir -p "/usr/share/icons/hicolor/${sz}x${sz}/apps"
    install_file "$ICONS_DIR/usque-gui-$sz.png" "/usr/share/icons/hicolor/${sz}x${sz}/apps/usque-gui.png" 0644
  fi
done
# --- skrip + packaging ke share sistem (F27 Bug 2 lapis pertama) ---
# GUI terpasang di /usr/lib/usque-gui menemukan skrip di
# /usr/share/usque-gui/scripts; tanpa salinan ini uninstall dari
# GUI terpasang berhenti di "skrip tidak ditemukan".
mkdir -p /usr/share/usque-gui/scripts \
  /usr/share/usque-gui/packaging/systemd \
  /usr/share/usque-gui/packaging/polkit \
  /usr/share/usque-gui/packaging/desktop \
  /usr/share/usque-gui/packaging/icons
install_file "$REPO_ROOT/scripts/install-helper-dev.sh" /usr/share/usque-gui/scripts/install-helper-dev.sh 0755
install_file "$REPO_ROOT/scripts/uninstall-helper-dev.sh" /usr/share/usque-gui/scripts/uninstall-helper-dev.sh 0755
install_file "$UNIT_SRC" /usr/share/usque-gui/packaging/systemd/usque-helper.service 0644
install_file "$POLICY_SRC" /usr/share/usque-gui/packaging/polkit/id.bluehat.usque-gui.helper.policy 0644
if [ -f "$RULE_TEMPLATE" ]; then
  install_file "$RULE_TEMPLATE" /usr/share/usque-gui/packaging/polkit/49-usque-gui.rules.in 0644
fi
install_file "$ZT_DESKTOP_TEMPLATE" /usr/share/usque-gui/packaging/desktop/usque-gui-zt.desktop.in 0644
install_file "$DESKTOP_SRC" /usr/share/usque-gui/packaging/desktop/usque-gui.desktop 0644
install_file "$ICONS_DIR/usque-gui.svg" /usr/share/usque-gui/packaging/icons/usque-gui.svg 0644
for sz in 256 128 64 48 32; do
  if [ -f "$ICONS_DIR/usque-gui-$sz.png" ]; then
    install_file "$ICONS_DIR/usque-gui-$sz.png" "/usr/share/usque-gui/packaging/icons/usque-gui-$sz.png" 0644
  fi
done

# --- catat versi komponen terpasang (F27 Bug 1) ---------------------
if [ -n "$INSTALL_VERSION" ]; then
  printf '%s\n' "$INSTALL_VERSION" > /usr/lib/usque-gui/VERSION
  chmod 0644 /usr/lib/usque-gui/VERSION
  printf '%s\n' "$INSTALL_VERSION" > /usr/share/usque-gui/VERSION
  chmod 0644 /usr/share/usque-gui/VERSION
  echo "versi komponen terpasang dicatat: $INSTALL_VERSION"
else
  # Versi tidak diketahui: file VERSION lama akan berbohong, hapus.
  rm -f /usr/lib/usque-gui/VERSION /usr/share/usque-gui/VERSION
  echo "PERINGATAN: versi komponen tidak diketahui (--version/file VERSION tidak ada);"
  echo "GUI akan menawarkannya sebagai instalasi lama yang perlu diperbarui."
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
# User pemilik handler default: RULE_USER (mode F20) atau fallback
# SUDO_USER/PKEXEC_UID (mode --prompt-polkit). Username divalidasi
# pola yang sama sebelum dipakai runuser.
ZT_USER="$RULE_USER"
if [ -z "$ZT_USER" ]; then
  ZT_USER="${SUDO_USER:-}"
fi
if [ -z "$ZT_USER" ] && [ -n "${PKEXEC_UID:-}" ]; then
  ZT_USER="$(id -nu "$PKEXEC_UID" 2>/dev/null || true)"
fi
if ! printf '%s' "$ZT_USER" | grep -Eq '^[a-z_][a-z0-9_-]*$'; then
  ZT_USER=""
fi
if [ -n "$ZT_USER" ] && command -v runuser >/dev/null 2>&1 && command -v xdg-mime >/dev/null 2>&1; then
  if runuser -u "$ZT_USER" -- xdg-mime default usque-gui-zt.desktop x-scheme-handler/com.cloudflare.warp >/dev/null 2>&1; then
    echo "handler callback Zero Trust: default untuk user '$ZT_USER'"
  else
    echo "PERINGATAN: menetapkan handler callback default untuk '$ZT_USER' gagal dari konteks runuser."
    echo "GUI akan mencoba mendaftarkan handler per-user saat Dapatkan token ditekan;"
    echo "bila tetap gagal, cara manual (perintah console) tetap tersedia di panduan GUI."
  fi
else
  echo "PERINGATAN: user/runuser/xdg-mime tidak tersedia; handler callback default dilewati."
  echo "GUI akan mencoba mendaftarkan handler per-user saat Dapatkan token ditekan."
fi

# --- rule polkit tanpa-prompt (F20) --------------------------------------
if [ "$PROMPT_POLKIT" = "1" ]; then
  if [ -f "$RULE_DEST" ]; then
    backup_file "$RULE_DEST"
    rm -f "$RULE_DEST"
    echo "hapus rule tanpa-prompt (mode --prompt-polkit): $RULE_DEST"
  else
    echo "rule tanpa-prompt: tidak dipasang (--prompt-polkit)"
  fi
else
  mkdir -p /etc/polkit-1/rules.d
  RULE_TMP="$(mktemp)"
  # Username sudah divalidasi ^[a-z_][a-z0-9_-]*$ di atas, aman untuk sed.
  sed "s/@USQUE_USER@/$RULE_USER/g" "$RULE_TEMPLATE" > "$RULE_TMP"
  if grep -q '@USQUE_USER@' "$RULE_TMP"; then
    echo "STOP: render rule polkit gagal (placeholder tersisa)."
    rm -f "$RULE_TMP"
    exit 1
  fi
  install_file "$RULE_TMP" "$RULE_DEST" 0644
  rm -f "$RULE_TMP"
  echo "rule polkit: user '$RULE_USER' boleh start/stop TUN tanpa prompt"
fi

systemctl daemon-reload
systemctl enable usque-helper
# restart (bukan --now): daemon lama yang masih jalan harus diganti
# binary baru; enable --now tidak me-restart service yang sudah active.
# Aman: skrip ini menolak jalan bila journal TUN masih ada.
systemctl restart usque-helper

echo "-- verifikasi --"
ok=1
if systemctl is-active --quiet usque-helper; then
  echo "usque-helper: active"
else
  echo "usque-helper: TIDAK active"
  ok=0
fi
socket_ok=0
for _ in 1 2 3 4 5; do
  if [ -S "$SOCKET" ]; then socket_ok=1; break; fi
  sleep 1
done
if [ "$socket_ok" = "1" ]; then
  echo "socket: $SOCKET ada"
else
  echo "socket: $SOCKET TIDAK ada setelah 5 detik"
  ok=0
fi
if [ "$ok" != "1" ]; then
  echo "Verifikasi gagal. Lihat log: journalctl -u usque-helper -n 50 --no-pager"
  echo "Cara kembali: sudo bash scripts/uninstall-helper-dev.sh"
  exit 1
fi

# Verifikasi rule polkit (best-effort, tidak menggagalkan install):
# pkcheck sebagai user pemilik rule diharapkan exit 0 tanpa prompt.
# Konteks sesi runuser bisa berbeda dari sesi grafis (subject.active/
# local mungkin false di luar sesi logind pengguna), jadi kegagalan di
# sini adalah peringatan untuk dibuktikan lewat connect TUN pertama,
# bukan bukti rule rusak.
if [ "$PROMPT_POLKIT" != "1" ]; then
  sleep 1
  if command -v runuser >/dev/null 2>&1 && command -v pkcheck >/dev/null 2>&1; then
    if runuser -u "$RULE_USER" -- bash -c 'pkcheck --action-id id.bluehat.usque-gui.helper --process $$' >/dev/null 2>&1; then
      echo "polkit rule: pkcheck sebagai '$RULE_USER' exit 0 (tanpa prompt) — LULUS"
    else
      echo "PERINGATAN: pkcheck sebagai '$RULE_USER' belum exit 0 dari konteks runuser."
      echo "Rule terpasang di $RULE_DEST; polkit memuat ulang rules.d otomatis."
      echo "Buktikan lewat connect TUN pertama dari GUI/tes: prompt seharusnya"
      echo "tidak muncul. Bila prompt tetap muncul, periksa isi rule dan"
      echo "journalctl -u polkit."
    fi
  else
    echo "PERINGATAN: runuser/pkcheck tidak tersedia; verifikasi rule dilewati."
    echo "Rule terpasang di $RULE_DEST untuk user '$RULE_USER'."
  fi
fi

echo ""
echo "Install selesai: helper usque-helper terpasang dan aktif, socket $SOCKET tersedia."
if [ -n "$INSTALL_VERSION" ]; then
  echo "Komponen terpasang versi $INSTALL_VERSION (tercatat di /usr/lib/usque-gui/VERSION)."
fi
if [ "$PROMPT_POLKIT" = "1" ]; then
  echo "polkit: mode prompt (connect/stop TUN meminta password admin)."
else
  echo "polkit: rule tanpa prompt terpasang untuk user '$RULE_USER'."
fi
echo "Uninstall bersih: sudo bash scripts/uninstall-helper-dev.sh"
