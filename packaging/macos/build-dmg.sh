#!/usr/bin/env bash
# Builds a universal (arm64 + x86_64) Patina.app and wraps it in a .dmg.
#
#   packaging/macos/build-dmg.sh VERSION OUT_DIR
#
# Needs a Mac with both Rust targets installed:
#   rustup target add aarch64-apple-darwin x86_64-apple-darwin
set -euo pipefail

VERSION=${1:?version}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
# Absolute, because the zip step below runs from another directory.
mkdir -p "${2:?output dir}"
OUT=$(cd "$2" && pwd)
WORK=$(mktemp -d)
export MACOSX_DEPLOYMENT_TARGET=11.0

cd "$ROOT"
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --profile dist --locked -p patina-app --target "$target"
done

APP="$WORK/Patina.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/patina" \
  target/aarch64-apple-darwin/dist/patina \
  target/x86_64-apple-darwin/dist/patina
lipo -info "$APP/Contents/MacOS/patina"

# Info.plist: CFBundleShortVersionString must be numbers only (1.2.3).
SHORT=${VERSION%%-*}
sed -e "s/@VERSION@/$VERSION/" -e "s/@SHORT_VERSION@/$SHORT/" \
  packaging/macos/Info.plist.in > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"

# Icon: an .icns made from the 1024 px PNG.
ICONSET="$WORK/Patina.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z $size $size packaging/icons/patina.png --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double packaging/icons/patina.png --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Patina.icns"

# Signing. There is no Apple Developer account yet, so the bundle is only
# ad-hoc signed. That keeps it runnable on Apple silicon, but Gatekeeper will
# still say it is from an unidentified developer (see packaging/README.md).
#
# TODO(signing): once there is a Developer ID, import the certificate into a
# temporary keychain from repository secrets (APPLE_CERTIFICATE_P12,
# APPLE_CERTIFICATE_PASSWORD) and replace "-" below with the identity, adding
# --options runtime --timestamp for the hardened runtime.
codesign --force --deep --sign - "$APP"
codesign --verify --verbose "$APP"

# Disk image with a drag-to-Applications link.
STAGE="$WORK/dmg"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
cp packaging/README.md "$STAGE/Read me first.md"
DMG="$OUT/patina-$VERSION-macos-universal.dmg"
hdiutil create -volname "Patina $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG"

# TODO(signing): notarize and staple once signing is set up:
#   xcrun notarytool submit "$DMG" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" \
#     --password "$APPLE_APP_PASSWORD" --wait
#   xcrun stapler staple "$DMG"

# Also ship the bare app as a zip for people who prefer it.
(cd "$WORK" && ditto -c -k --keepParent Patina.app "$OUT/patina-$VERSION-macos-universal.app.zip")
ls -la "$OUT"
