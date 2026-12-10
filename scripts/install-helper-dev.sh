#!/usr/bin/env bash
# Pasang artifact dev Usque GUI + helper M2 ke sistem (dijalankan BlueHat
# dengan sudo di CachyOS). Idempotent: file lama di-backup .bak-<timestamp>
# sebelum ditimpa. Lihat docs/M2-TEST.md untuk urutan tes sesudah install.
#
# Pemakaian: sudo bash scripts/install-helper-dev.sh [DIR_ARTIFACT] [--yes]
#   DIR_ARTIFACT default ./dist, berisi: usque-gui, usque-helper,
#   usque-core-dev (fallback diterima: usque-core, usque).
set -euo pipefail

YES=0
ARTIFACT_DIR="./dist"
for arg in "$@"; do
  case "$arg" in
    --yes) YES=1 ;;
    -h|--help)
      echo "Pemakaian: sudo bash scripts/install-helper-dev.sh [DIR_ARTIFACT] [--yes]"
      echo "  DIR_ARTIFACT default ./dist (berisi usque-gui, usque-helper, usque-core-dev)"
      exit 0
      ;;
    -*) echo "argumen tidak dikenal: $arg (pakai --help)"; exit 1 ;;
    *) ARTIFACT_DIR="$arg" ;;
  esac
done

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UNIT_SRC="$REPO_ROOT/packaging/systemd/usque-helper.service"
POLICY_SRC="$REPO_ROOT/packaging/polkit/id.bluehat.usque-gui.helper.policy"
SOCKET="/run/usque-gui/helper.sock"
JOURNAL="/var/lib/usque-gui/journal.json"
TS="$(date +%Y%m%d-%H%M%S)"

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
[ "$missing" = "0" ] || { echo "Unduh/ekstrak artifact dev dulu, lalu ulangi. Tidak ada yang diubah."; exit 1; }

cat <<'PENJELASAN'
== Install dev Usque GUI + helper M2 ==

FUNGSI
  Memasang tiga binary dan dua file sistem:
    usque-helper  -> /usr/lib/usque-gui/usque-helper   (daemon root via systemd)
    usque-gui     -> /usr/lib/usque-gui/usque-gui      (GUI user biasa)
    core Go       -> /usr/lib/usque-gui/usque-core     (di-spawn GUI/helper)
    symlink       -> /usr/lib/usque-gui/usque -> usque-core
                     (GUI mencari core: env USQUE_CORE, lalu "usque" di
                     samping executable GUI, lalu "usque-core", lalu PATH)
    symlink       -> /usr/local/bin/usque-gui -> /usr/lib/usque-gui/usque-gui
    unit systemd  -> /usr/lib/systemd/system/usque-helper.service
    policy polkit -> /usr/share/polkit-1/actions/id.bluehat.usque-gui.helper.policy
  Lalu: systemctl daemon-reload + enable + restart usque-helper
  (restart memastikan binary baru yang jalan, bukan daemon lama).
  Helper hanya mengubah route/DNS saat kamu connect TUN dari GUI/tes;
  install ini sendiri tidak mengubah route/DNS apa pun.

RISIKO
  - Helper berjalan sebagai root dan kelak mengubah route/DNS saat TUN
    dinyalakan; tes TUN wajib persetujuan dulu dan TUN/VPN lain harus mati
    (kecuali tes konflik). Rollback manual ada di docs/M2-TEST.md.
  - /usr/local/bin/usque TIDAK dibuat: nama "usque" di PATH bisa menaungi
    CLI usque dari AUR yang dipakai skrip M0. GUI menemukan core lewat
    symlink sibling di atas, jadi PATH tidak perlu disentuh.

BACKUP
  Setiap file tujuan yang sudah ada disalin ke <file>.bak-<timestamp>
  sebelum ditimpa. Config WARP di ~/.config/usque-gui tidak disentuh.

CARA KEMBALI (uninstall)
  sudo bash scripts/uninstall-helper-dev.sh
  Menghentikan+menonaktifkan helper, menghapus unit/policy/binary di atas,
  lalu daemon-reload. Reboot juga selalu membersihkan route/DNS runtime.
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

cat <<'LANJUT'

Install selesai dan helper aktif. Langkah tes berikutnya (docs/M2-TEST.md):
  1. Jalankan GUI: usque-gui  (register WARP bila config belum ada)
  2. Minta persetujuan sebelum tes TUN apa pun; matikan TUN/VPN lain dulu
     (kecuali tes konflik, yang justru butuh TUN lain menyala).
  3. Urutan tes: bash scripts/m2-test-tun.sh
                 bash scripts/m2-test-kill9.sh
                 bash scripts/m2-test-konflik-tun.sh
  4. Tempel tabel bukti dari docs/M2-TEST.md ke chat.
LANJUT
