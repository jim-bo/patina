#!/usr/bin/env bash
# Builds the Linux x86_64 tarball and AppImage.
#
#   packaging/linux/build-linux.sh VERSION OUT_DIR
#
# Needs what packaging/linux/build-portable.sh needs, which makes the program
# run on older systems too.
set -euo pipefail

VERSION=${1:?version}
OUT=${2:?output dir}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
WORK=$(mktemp -d)
ARCH=x86_64

cd "$ROOT"
packaging/linux/build-portable.sh patina -p patina-app
BIN=target/x86_64-unknown-linux-gnu/dist/patina
mkdir -p "$OUT"

# Tarball: the binary, desktop file, icon and read-me.
NAME="patina-$VERSION-linux-$ARCH"
mkdir -p "$WORK/$NAME"
cp "$BIN" packaging/linux/patina.desktop packaging/icons/patina.png packaging/README.md "$WORK/$NAME/"
tar -C "$WORK" -czf "$OUT/$NAME.tar.gz" "$NAME"

# AppImage. The binary is self-contained apart from the system's graphics
# stack (Vulkan/GL, X11/Wayland), which an AppImage should not bundle.
APPDIR="$WORK/Patina.AppDir"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
cp "$BIN" "$APPDIR/usr/bin/patina"
cp packaging/linux/patina.desktop "$APPDIR/usr/share/applications/"
cp packaging/linux/patina.desktop "$APPDIR/"
convert packaging/icons/patina.png -resize 256x256 "$APPDIR/usr/share/icons/hicolor/256x256/apps/patina.png" 2>/dev/null \
  || cp packaging/icons/patina.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/patina.png"
cp "$APPDIR/usr/share/icons/hicolor/256x256/apps/patina.png" "$APPDIR/patina.png"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/patina" "$@"
RUN
chmod +x "$APPDIR/AppRun"

TOOL="$WORK/appimagetool"
curl -fsSL --retry 3 -o "$TOOL" \
  https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
chmod +x "$TOOL"
# --appimage-extract-and-run avoids needing FUSE on the build machine.
ARCH=$ARCH VERSION=$VERSION "$TOOL" --appimage-extract-and-run --no-appstream \
  "$APPDIR" "$OUT/patina-$VERSION-linux-$ARCH.AppImage"
ls -la "$OUT"
