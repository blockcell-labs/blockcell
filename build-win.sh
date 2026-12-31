#!/usr/bin/env bash
set -euo pipefail

case "${1:-}" in
  -h|--help)
    echo '用法：./build-win.sh [--ci]  在 macOS 上构建 Windows x64 单文件桌面版'
    echo '  --ci  用 npm ci 重新安装两套前端依赖（默认复用已安装的依赖）'
    echo '  输出：desktop/packages/blockcell-desktop-v<版本>-windows-amd64.exe'
    exit 0 ;;
  ''|--ci) ;;
  *) echo "未知参数：$1，请使用 --help 查看用法。" >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || { echo '参数过多，请使用 --help 查看用法。' >&2; exit 2; }

die() { echo "构建失败：$*" >&2; exit 1; }
root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
target=x86_64-pc-windows-msvc
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/desktop/src-tauri/target}"
[[ "$CARGO_TARGET_DIR" = /* ]] || CARGO_TARGET_DIR="$PWD/$CARGO_TARGET_DIR"
cd "$root"

for tool in node npm rustup; do
  command -v "$tool" >/dev/null || die "找不到 $tool，请先安装 Node.js 和 Rustup。"
done
channel="$(sed -n 's/^channel *= *"\([^"]*\)"/\1/p' rust-toolchain.toml)"
if ! rustup target list --installed --toolchain "$channel" 2>/dev/null | grep -Fxq "$target" &&
   [[ "$(rustup run stable rustc --version 2>/dev/null)" == "rustc $channel "* ]]; then
  channel=stable
fi
rustup target list --installed --toolchain "$channel" | grep -Fxq "$target" ||
  die "请先运行 rustup target add $target --toolchain $channel"
export RUSTUP_TOOLCHAIN="$channel"
export PATH="$(dirname "$(rustup which --toolchain "$channel" cargo)"):${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
for prefix in /opt/homebrew /usr/local; do
  if [[ -d "$prefix/opt/llvm/bin" ]]; then
    export PATH="$prefix/opt/llvm/bin:$prefix/opt/lld/bin:$PATH"
    break
  fi
done
command -v cargo-xwin >/dev/null || die '请先运行 cargo install cargo-xwin --locked'
for tool in clang-cl llvm-lib llvm-rc lld-link; do
  command -v "$tool" >/dev/null || die "找不到 $tool，请安装 LLVM 和 LLD（brew install llvm lld）。"
done

for frontend in webui-v2 desktop; do
  echo "==> 构建 $frontend"
  if [[ "${1:-}" == --ci || ! -x "$frontend/node_modules/.bin/vite" || ! -x "$frontend/node_modules/.bin/tsc" ]]; then
    npm --prefix "$frontend" ci
  fi
  npm --prefix "$frontend" run build
done

cd desktop
echo '==> 生成 Windows 图标'
if [[ -x node_modules/.bin/tauri ]]; then
  tauri=(node_modules/.bin/tauri)
elif command -v cargo-tauri >/dev/null; then
  tauri=(cargo tauri)
else
  die '缺少 Tauri CLI，请使用 ./build-win.sh --ci 安装锁定的依赖。'
fi
"${tauri[@]}" icon src-tauri/icons/icon.png --output src-tauri/gen/icons

echo '==> 交叉编译 Windows x64 便携版（首次编译及最终链接可能较久）'
export CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_OPT_LEVEL=z
export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
export TAURI_CONFIG="$(cat ../.github/tauri.release.json)"
cd src-tauri
cargo xwin build --locked --release --target "$target" --bin blockcell-desktop \
  --features tauri/custom-protocol --jobs "${CARGO_BUILD_JOBS:-4}"

node - "$CARGO_TARGET_DIR/$target/release/blockcell-desktop.exe" <<'NODE'
const fs = require('node:fs');
const path = require('node:path');
const source = process.argv[2];
const exe = fs.readFileSync(source);
const offset = exe.readUInt32LE(0x3c);
if (exe.readUInt16LE(0) !== 0x5a4d || exe.readUInt32LE(offset) !== 0x4550 ||
    exe.readUInt16LE(offset + 4) !== 0x8664 || exe.readUInt16LE(offset + 24 + 68) !== 2) {
  throw new Error('产物不是 Windows x64 GUI 可执行文件');
}
const {version} = require('./tauri.conf.json');
const output = path.resolve('../packages', `blockcell-desktop-v${version}-windows-amd64.exe`);
fs.mkdirSync(path.dirname(output), {recursive: true});
const temporary = `${output}.${process.pid}.tmp`;
fs.writeFileSync(temporary, exe, {flag: 'wx', mode: 0o755});
fs.renameSync(temporary, output);
console.log(`构建完成（${(exe.length / 1048576).toFixed(2)} MiB）：${output}`);
NODE
