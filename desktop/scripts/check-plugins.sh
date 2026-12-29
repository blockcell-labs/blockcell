#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -gt 1 || ( $# -eq 1 && $1 != --full ) ]]; then
  echo '用法：npm run test:plugins [-- --full]' >&2
  exit 2
fi
if [[ $(uname -s) != Darwin ]]; then echo '插件平台验收需要 macOS。' >&2; exit 1; fi
unset BLOCKCELL_PLUGIN_SIGNING_KEY_FILE
manifest=src-tauri/Cargo.toml
stage='准备检查'
trap 'echo "插件验收未通过：$stage" >&2' ERR

stage='前端测试与生产构建'
echo "1/6 $stage"
npm test
npm run build

stage='对话生成与项目隔离'
echo "2/6 $stage"
(cd .. && cargo test --locked -p blockcell-agent --lib desktop_project::tests)

stage='桌面注册库、运行时、发布工具及壳权限'
echo "3/6 $stage"
cargo test --locked --manifest-path "$manifest" --features market-publisher --lib --test macos_shell -- --test-threads=1
cargo build --locked --manifest-path "$manifest"

stage='隔离的 ZIP 分享和签名市场发布演练'
echo "4/6 $stage"
cargo build --locked --manifest-path "$manifest" --features market-publisher --example plugin-market --message-format=json-render-diagnostics | python3 -B tests/plugin_market_smoke.py

stage='本机资源拦截对照测试'
echo "5/6 $stage"
python3 -B -m unittest discover -s tests -p test_plugin_network.py

stage='原生窗口隔离策略'
echo "6/6 $stage"
if [[ ${1:-} == --full ]]; then
  stage='完整 WKWebView 七项检查'
  npm run test:plugin-window
  echo '插件平台完整本机验收通过。未验证生产市场。'
else
  npm run test:plugin-window -- --policy
  echo '插件平台基础验收通过。未验证真实窗口及生产市场；正式发布必须执行完整验收。'
fi
