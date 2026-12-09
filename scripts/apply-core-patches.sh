#!/usr/bin/env bash
# Terapkan patch fork ke submodule core/usque. Idempotent: patch yang sudah
# terpasang dilewati. Dijalankan lokal sebelum build manual dan di CI.
set -euo pipefail
cd "$(dirname "$0")/.."
CORE="core/usque"
[ -d "$CORE/.git" ] || [ -f "$CORE/.git" ] || { echo "submodule $CORE belum ada; jalankan: git submodule update --init"; exit 1; }
# Di container CI, file checkout dimiliki uid runner sedangkan job jalan
# sebagai root; tanpa ini git menolak dengan "dubious ownership" (exit 128).
git config --global --add safe.directory "$PWD/$CORE" 2>/dev/null || true
shopt -s nullglob
for p in patches/*.patch; do
  if git -C "$CORE" apply --reverse --check "../../$p" >/dev/null 2>&1; then
    echo "sudah terpasang: $p"
  else
    echo "menerapkan: $p"
    git -C "$CORE" apply "../../$p" || { detail="$(git -C "$CORE" apply --check -v "../../$p" 2>&1 | head -30)"; echo "apply gagal, detail:"; echo "$detail"; echo "::error::apply $p gagal: $(echo "$detail" | tr '\n' ' ' | cut -c1-800)"; exit 1; }
  fi
done
echo "patch core selesai"
