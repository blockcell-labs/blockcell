#!/usr/bin/env bash
set -euo pipefail

root=${1:?Missing Tauri bundle directory}
identity=${APPLE_SIGNING_IDENTITY:?Missing signing identity}
work=$(mktemp -d "${RUNNER_TEMP:?}/blockcell-dmg.XXXXXX")
trap 'rm -rf "$work"' EXIT

stage="$work/volume"
mkdir -m 755 "$stage"
app="$stage/BlockCell Desktop.app"
ditto "$root/macos/BlockCell Desktop.app" "$app"
codesign --verify --deep --strict "$app"
if [[ -n "${APPLE_ID:-}" ]]; then
  xcrun stapler validate "$app"
fi
ln -s /Applications "$stage/Applications"

image="$work/BlockCell Desktop.dmg"
for attempt in 1 2 3; do
  echo "Creating $image (attempt $attempt/3)"
  if hdiutil create -ov -fs HFS+ -format UDZO -volname 'BlockCell Desktop' -srcfolder "$stage" "$image"; then
    break
  fi
  if [[ "$attempt" == 3 ]]; then
    echo '::error::Failed to create the macOS disk image after three attempts.' >&2
    exit 1
  fi
  sleep "$((attempt * 3))"
done

if [[ "$identity" != - ]]; then
  codesign --sign "$identity" --timestamp --identifier dev.blockcell.desktop.dmg "$image"
  codesign --verify --strict "$image"
fi
mkdir -p "$root/dmg"
mv "$image" "$root/dmg/"
