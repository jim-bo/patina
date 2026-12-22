#!/usr/bin/env bash
# Check Patina's DICOMweb with the real 3D Slicer app.
#
#   scripts/slicer-check/run.sh SLICER_FOLDER FOLDER_OF_DCM_FILES... (or idc:<StudyInstanceUID>)
#
# SLICER_FOLDER is an unpacked Linux build of 3D Slicer 5.12 or later
# (https://download.slicer.org, "stable"). Needs a built patina-server
# (cargo build -p patina-server), xvfb, curl, and Slicer's libraries:
#   apt-get install xvfb libxcb-icccm4 libxcb-image0 libxcb-keysyms1 \
#     libxcb-render-util0 libxcb-xinerama0 libxcb-xkb1 libxkbcommon-x11-0 \
#     libpulse-mainloop-glib0 libglu1-mesa libnss3
#
# Stores the files, has Slicer import and load every study over DICOMweb,
# compares each volume and segmentation with Slicer reading the server's own
# stored files from disk, then sends a segmentation and a volume made in
# Slicer back through its Send window and loads them again. Scratch and
# screenshots go to $WORK (default /tmp/slicer-check).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
export WORK="${WORK:-/tmp/slicer-check}"
SLICER="$(cd "$1" && pwd)/Slicer"
shift
mkdir -p "$WORK"
rm -rf "$WORK/data" "$WORK/slicer-db" "$WORK/shots"
mkdir -p "$WORK/data" "$WORK/shots"
# Slicer's DICOMweb library sends Host without the port, so the server is
# told its address.
printf '[server]\npublic_url = "http://127.0.0.1:7390"\n' > "$WORK/data/server.toml"
BIN="$ROOT/target/debug/patina-server"
PATINA_PASSWORD="a good password" "$BIN" --data "$WORK/data" user add alice --admin >/dev/null
"$BIN" --data "$WORK/data" --addr 127.0.0.1:7390 --no-web --no-docs > "$WORK/server.log" 2>&1 &
SERVER=$!
trap 'kill $SERVER 2>/dev/null || true' EXIT
curl -s --retry 20 --retry-delay 1 --retry-connrefused -o /dev/null http://127.0.0.1:7390/

# The OHIF check's set-up: sign in, make a project, store the studies.
cp "$ROOT/scripts/ohif-check/setup.py" "$WORK/setup.py"
"${PYTHON:-python3}" -I "$WORK/setup.py" "$@"

xvfb-run -a -s "-screen 0 1600x1000x24" "$SLICER" --no-splash --testing \
  --python-script "$HERE/check.py" > "$WORK/slicer.log" 2>&1 || true
grep -E '^(ok  |FAIL|done)' "$WORK/slicer.log" || true
if ! grep -q '^done, 0 failed' "$WORK/slicer.log"; then
  echo "failed; see $WORK/slicer.log" >&2
  exit 1
fi
echo "screenshots: $WORK/shots"
