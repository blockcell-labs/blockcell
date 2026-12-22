#!/usr/bin/env bash
#
# 一条命令起桌面版（开发模式：Vite 热更新 + Tauri 真窗口 + 真网关 sidecar）
#
#   ./dev.sh              # 调试构建，改前端即时热更新
#   ./dev.sh --release    # 发布构建（前端用 dist/，不启 Vite，首次会慢几分钟）
#   ./dev.sh --no-build   # 跳过前端/后端编译，直接用已有产物（最快，适合反复重启）
#
# 它做了四件事，缺一步窗口就是白的：
#   1. 确认 node / cargo 可用（本机 ~/.cargo/bin/cargo 是坏软链，会回落到 rustup toolchain）
#   2. 编出 blockcell 可执行文件并复制成 Tauri sidecar（binaries/blockcell-<triple>）
#   3. 起 Vite dev server（5175）—— tauri.conf.json 的 devUrl 指向它
#   4. cargo run 起壳；壳自己拉 sidecar、探活、注入 window.__BLOCKCELL__，然后开窗口
#
# 退出（⌘Q 或 Ctrl-C）会一并收掉 Vite，不留后台进程。

set -euo pipefail

MODE="dev"
for arg in "$@"; do
  case "$arg" in
    --release) MODE="release" ;;
    --no-build) MODE="nobuild" ;;
    -h|--help) /usr/bin/sed -n '2,20p' "$0" | /usr/bin/sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "未知参数：${arg}（可用：--release / --no-build）" >&2; exit 2 ;;
  esac
done

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"   # desktop/
REPO="$(cd "$HERE/.." && pwd)"
TAURI_DIR="$HERE/src-tauri"
DEV_PORT=5175

log()  { printf '\033[36m[dev]\033[0m %s\n' "$*"; }
warn() { printf '\033[33m[dev]\033[0m %s\n' "$*"; }
die()  { printf '\033[31m[dev]\033[0m %s\n' "$*" >&2; exit 1; }

# 本机测试/构建脚本里 BASH_ENV 会把 mkdir 之类解析到需要 node 的 shim
unset BASH_ENV || true

# ---------- 1. 工具链 ----------
export PATH="/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"

command -v node >/dev/null 2>&1 || die "找不到 node。装一个 Node 20+（brew install node）"
command -v npm  >/dev/null 2>&1 || die "找不到 npm"
[ "$(node -p 'process.versions.node.split(".")[0]')" -ge 18 ] || die "Node 版本过低（需要 18+，建议 20+）"

# 选 cargo：本机同时存在 Homebrew cargo（1.92，太旧）与 rustup toolchain（1.96）。
# 必须按 rust-toolchain.toml 的 channel 找 rustup 里的真二进制 —— PATH 里的 cargo
# 可能是旧版，会直接报 "package requires rustc 1.96 or newer"。
CHANNEL="$(/usr/bin/sed -n 's/^channel *= *"\(.*\)"/\1/p' "$REPO/rust-toolchain.toml" 2>/dev/null | /usr/bin/head -1)"
[ -n "$CHANNEL" ] || CHANNEL="stable"

HOST_TRIPLE="x86_64-apple-darwin"
[ "$(/usr/bin/uname -m)" = "arm64" ] && HOST_TRIPLE="aarch64-apple-darwin"

pick_cargo() {
  for candidate in \
    "$HOME/.rustup/toolchains/$CHANNEL-$HOST_TRIPLE/bin/cargo" \
    "$HOME"/.rustup/toolchains/"$CHANNEL"-*/bin/cargo \
    "$HOME"/.rustup/toolchains/stable-*/bin/cargo; do
    if [ -x "$candidate" ] && "$candidate" --version >/dev/null 2>&1; then
      echo "$candidate"
      return 0
    fi
  done
  command -v cargo 2>/dev/null || true
}

CARGO="$(pick_cargo)"
[ -n "$CARGO" ] || die "找不到可用的 cargo。装 Rust：https://rustup.rs"
# cargo 会去 PATH 里找 rustc，而 PATH 前面的 Homebrew rustc 是 1.92 → 直接报
# "rustc 1.92.0 is not supported"。把 toolchain 的 bin 前置，并显式导出 RUSTC。
TOOLCHAIN_BIN="$(/usr/bin/dirname "$CARGO")"
export RUSTC="$TOOLCHAIN_BIN/rustc"
export PATH="$TOOLCHAIN_BIN:$PATH"
TRIPLE="$("$RUSTC" -vV | /usr/bin/sed -n 's/^host: //p')"
[ -n "$TRIPLE" ] || die "无法确定宿主三元组"
CARGO_VERSION="$("$CARGO" --version)"
log "node $(node -v) · ${CARGO_VERSION} · ${TRIPLE}（channel ${CHANNEL}）"

# ---------- 2. 依赖 ----------
cd "$HERE"
if [ ! -d node_modules ] || [ ! -f node_modules/mermaid/dist/mermaid.min.js ]; then
  log "安装前端依赖（首次会慢一点）"
  npm install
fi

# ---------- 3. sidecar ----------
SIDECAR="$TAURI_DIR/binaries/blockcell-$TRIPLE"
if [ "$MODE" = "release" ]; then
  PROFILE_DIR="release"
  BUILD_ARGS=(--release -p blockcell)
else
  PROFILE_DIR="debug"
  BUILD_ARGS=(-p blockcell)
fi
BIN="$REPO/target/$PROFILE_DIR/blockcell"

if [ "$MODE" != "nobuild" ]; then
  WEBUI="$REPO/webui"
  WEBUI_V2="$REPO/webui-v2"
  if [ ! -x "$WEBUI_V2/node_modules/.bin/vite" ] || [ ! -x "$WEBUI_V2/node_modules/.bin/tsc" ]; then
    npm --prefix "$WEBUI_V2" ci
  fi
  V2_INPUTS=("$WEBUI_V2/src" "$WEBUI_V2/public" "$WEBUI_V2/index.html" "$WEBUI_V2/package-lock.json"
    "$WEBUI_V2/tsconfig.json" "$WEBUI_V2/vite.config.js" "$REPO/desktop/chat-ui" "$REPO/desktop/src/lib/chat-ui.ts"
    "$REPO/desktop/src/lib/web-run-state.ts" "$REPO/desktop/src/components/chat-card.css" "$REPO/desktop/src/components/work-card.css" "$REPO/desktop/plugin-sdk")
  if [ ! -s "$WEBUI_V2/dist/index.html" ] || [ -n "$(find "${V2_INPUTS[@]}" -newer "$WEBUI_V2/dist/index.html" -print -quit)" ]; then
    npm --prefix "$WEBUI_V2" run build
  fi
  if [ ! -s "$WEBUI/dist/index.html" ] || ! node "$WEBUI/scripts/source-hashes.mjs" --check >/dev/null 2>&1; then
    log "内嵌 WebUI 缺失或已过期，正在重新构建…"
    (
      cd "$WEBUI"
      if [ ! -x node_modules/.bin/vite ] || [ ! -x node_modules/.bin/tsc ]; then
        npm ci
      fi
      npm run build
      node scripts/source-hashes.mjs --check
    )
  fi
  # 开发模式也照常跑 cargo build：它是增量的，没改动时不到 1 秒。
  # 以前这里是「可执行文件存在就复用」，结果改了主仓 Rust 代码后 ./dev.sh
  # 悄悄用旧二进制起网关 —— 改了等于没改。要跳过编译请显式 --no-build。
  log "编译 blockcell（${PROFILE_DIR}，增量）…"
  ( cd "$REPO" && "$CARGO" build "${BUILD_ARGS[@]}" --features webui-v2 )
fi
[ -x "$BIN" ] || die "找不到 $BIN —— 先跑一次不带 --no-build 的 ./dev.sh"

mkdir -p "$TAURI_DIR/binaries"
if [ ! -x "$SIDECAR" ] || [ "$BIN" -nt "$SIDECAR" ]; then
  /bin/cp -f "$BIN" "$SIDECAR"
  /bin/chmod +x "$SIDECAR"
  log "sidecar 已更新：binaries/blockcell-$TRIPLE"
fi

# ---------- 4. 前端 ----------
VITE_PID=""
cleanup() {
  if [ -n "$VITE_PID" ] && kill -0 "$VITE_PID" 2>/dev/null; then
    kill "$VITE_PID" 2>/dev/null || true
    wait "$VITE_PID" 2>/dev/null || true
    log "Vite 已停止"
  fi
}
trap cleanup EXIT INT TERM

# 注意：Vite 默认只监听 localhost（本机解析到 ::1），127.0.0.1 连不上。
# 探活必须用 localhost，和 tauri.conf.json 的 devUrl 保持一致。
if [ "$MODE" = "release" ]; then
  log "构建前端（release 用 dist/，不需要 dev server）"
  npm run build
else
  if /usr/bin/curl -s -o /dev/null "http://localhost:${DEV_PORT}/" 2>/dev/null; then
    warn "localhost:${DEV_PORT} 已有服务在跑，直接复用（不会在退出时关掉它）"
  else
    log "启动 Vite dev server（:${DEV_PORT}）"
    npm run dev > /tmp/blockcell-desktop-vite.log 2>&1 &
    VITE_PID=$!
    for _ in $(seq 1 60); do
      /usr/bin/curl -s -o /dev/null "http://localhost:${DEV_PORT}/" 2>/dev/null && break
      kill -0 "$VITE_PID" 2>/dev/null || die "Vite 启动失败，看 /tmp/blockcell-desktop-vite.log"
      /bin/sleep 0.5
    done
    /usr/bin/curl -s -o /dev/null "http://localhost:${DEV_PORT}/" || die "Vite 没有就绪，看 /tmp/blockcell-desktop-vite.log"
    log "Vite 就绪"
  fi
fi

# ---------- 5. 起壳 ----------
log "启动 BlockCell Desktop（关窗=收到托盘，⌘Q 才退出）"
cd "$TAURI_DIR"
if [ "$MODE" = "release" ]; then
  BLOCKCELL_BIN="$SIDECAR" "$CARGO" run --release
else
  BLOCKCELL_BIN="$SIDECAR" "$CARGO" run
fi
