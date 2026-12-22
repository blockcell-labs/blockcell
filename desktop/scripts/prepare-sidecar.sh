#!/usr/bin/env bash
# 把主仓编译出来的 blockcell 可执行文件复制成 Tauri sidecar。
#
#   ./scripts/prepare-sidecar.sh            # 用 target/release/blockcell
#   ./scripts/prepare-sidecar.sh debug      # 用 target/debug/blockcell
#   BLOCKCELL_BIN=/path/to/blockcell ./scripts/prepare-sidecar.sh
#
# Tauri 要求 sidecar 文件名带目标三元组后缀：binaries/blockcell-<triple>
# 运行时由 src-tauri/src/gateway.rs::resolve_binary 找到它并 spawn。
set -euo pipefail

PROFILE="${1:-release}"
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"          # desktop/
REPO="$(cd "$ROOT/.." && pwd)"          # 仓库根
OUT="$ROOT/src-tauri/binaries"

TRIPLE="$(rustc -vV | sed -n 's/^host: //p')"
[ -n "$TRIPLE" ] || { echo "无法确定宿主三元组（rustc 不在 PATH？）" >&2; exit 1; }

SRC="${BLOCKCELL_BIN:-$REPO/target/$PROFILE/blockcell}"
if [ ! -x "$SRC" ]; then
  echo "找不到可执行文件：$SRC" >&2
  echo "先编译：cd \"$REPO\" && npm --prefix webui-v2 run build && cargo build --release -p blockcell --features webui-v2" >&2
  exit 1
fi

mkdir -p "$OUT"
DEST="$OUT/blockcell-$TRIPLE"
cp -f "$SRC" "$DEST"
chmod +x "$DEST"
echo "sidecar 就绪：$DEST"
"$DEST" --version 2>/dev/null || true
