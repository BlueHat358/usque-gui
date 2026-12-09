#!/usr/bin/env bash
# Terapkan patch fork ke submodule core/usque. Idempotent: patch yang sudah
# terpasang dilewati. Dijalankan lokal sebelum build manual dan di CI.
set -euo pipefail
cd "$(dirname "$0")/.."
CORE="core/usque"
[ -d "$CORE/.git" ] || [ -f "$CORE/.git" ] || { echo "submodule $CORE belum ada; jalankan: git submodule update --init"; exit 1; }
shopt -s nullglob
for p in patches/*.patch; do
  if git -C "$CORE" apply --reverse --check "../../$p" >/dev/null 2>&1; then
    echo "sudah terpasang: $p"
  else
    echo "menerapkan: $p"
    git -C "$CORE" apply "../../$p"
  fi
done
echo "patch core selesai"
