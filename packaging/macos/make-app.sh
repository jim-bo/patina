#!/usr/bin/env bash
# Wraps a built patina binary in Patina.app, so it runs as a proper Mac app:
# its own name and icon in the Dock and menu bar, slide files that open in it
# from Finder, and a bundle id for window restore and settings.
#
#   packaging/macos/make-app.sh BINARY OUT_DIR [VERSION]
#
# build-dmg.sh uses it for releases; for a local try:
#   cargo build --release -p patina-app
#   packaging/macos/make-app.sh target/release/patina target
#   open target/Patina.app
set -euo pipefail

BIN=${1:?binary}
OUT=${2:?output dir}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
VERSION=${3:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)}
WORK=$(mktemp -d "${TMPDIR:-/tmp}/patina-app.XXXXXX")

APP="$OUT/Patina.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/patina"

# Info.plist: CFBundleShortVersionString must be numbers only (1.2.3).
SHORT=${VERSION%%-*}
sed -e "s/@VERSION@/$VERSION/" -e "s/@SHORT_VERSION@/$SHORT/" \
  "$ROOT/packaging/macos/Info.plist.in" > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"

# Icon: an .icns made from the 1024 px PNG, and from the simpler drawing
# (patina-small.png, 64 px) up to 64 px, where the logo's cells would blur.
icon() {
  local src=patina.png
  if [ "$1" -le 64 ]; then src=patina-small.png; fi
  sips -z "$1" "$1" "$ROOT/packaging/icons/$src" --out "$2" >/dev/null
}
ICONSET="$WORK/Patina.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  icon $size "$ICONSET/icon_${size}x${size}.png"
  icon $((size * 2)) "$ICONSET/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Patina.icns"
rm -rf "$WORK"

# Ad-hoc signature (see build-dmg.sh for Developer ID signing).
codesign --force --deep --sign - "$APP"
echo "$APP"
