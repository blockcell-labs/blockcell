#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
: "${BLOCKCELL_PLUGIN_MARKET_URL:?缺少正式市场 HTTPS 目录地址}"
: "${BLOCKCELL_PLUGIN_KEY_ID:?缺少正式市场密钥标识}"
: "${BLOCKCELL_PLUGIN_PUBLIC_KEY:?缺少正式市场公钥}"
: "${MARKET_OUT:?缺少待验收的公开发布目录}"
unset BLOCKCELL_PLUGIN_SIGNING_KEY_FILE BLOCKCELL_BIN
if [[ $(uname -s) != Darwin ]]; then echo '正式插件构建仅支持 macOS' >&2; exit 1; fi
(cd .. && npm --prefix webui-v2 ci && npm --prefix webui-v2 run build && cargo build --locked --release --target-dir target -p blockcell --features webui-v2)
bash scripts/prepare-sidecar.sh release
npm run test:plugins -- --full
npm run plugin:market -- verify-live "$MARKET_OUT"
cargo tauri build
