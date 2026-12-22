#!/usr/bin/env bash
# Check Patina's DICOMweb with real clients: OHIF (in headless Chromium)
# and dicomweb-client (the library 3D Slicer's DICOMweb browser uses).
#
#   scripts/ohif-check/run.sh FOLDER_OF_DCM_FILES... (or idc:<StudyInstanceUID>)
#
# Needs: a built patina-server (cargo build -p patina-server), npm, node
# with Playwright, and python3 with dicomweb-client installed. Writes
# scratch to $WORK (default /tmp/ohif-check): the OHIF build, a server data
# folder, screenshots and requests.log (every DICOMweb request OHIF made).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
WORK="${WORK:-/tmp/ohif-check}"
OHIF_VERSION="${OHIF_VERSION:-3.12.1}"
PY="${PYTHON:-python3}"
mkdir -p "$WORK" && cd "$WORK"
cp "$HERE"/*.py "$HERE"/shot.js .

# OHIF's prebuilt viewer, from its npm package (MIT), with our config.
if [ ! -d ohif/dist ]; then
  npm pack -q "@ohif/app@$OHIF_VERSION" >/dev/null
  mkdir -p ohif && tar xzf ohif-app-*.tgz -C ohif --strip-components=1
fi
cp "$HERE/app-config.js" ohif/dist/app-config.js

# A fresh server with one account.
rm -rf data && mkdir data
# dicomweb-client sends Host without the port, so the server is told its
# address rather than reading it from Host (for Retrieve and BulkData URLs).
printf '[server]\npublic_url = "http://127.0.0.1:7390"\n' > data/server.toml
PATINA_PASSWORD="a good password" "$ROOT/target/debug/patina-server" --data data user add alice --admin >/dev/null
"$ROOT/target/debug/patina-server" --data data --addr 127.0.0.1:7390 --no-web --no-docs > server.log 2>&1 &
SERVER=$!
trap 'kill $SERVER ${PROXY:-} 2>/dev/null || true' EXIT
sleep 3

"$PY" -I setup.py "$@"
: > requests.log
"$PY" -I proxy.py ohif/dist > proxy.log 2>&1 &
PROXY=$!
sleep 2

echo "== dicomweb-client (3D Slicer's library)"
"$PY" -I client_check.py

echo "== OHIF"
STUDY=$("$PY" -I -c "import json,urllib.request as u;s=json.load(open('session.json'));r=u.Request('http://127.0.0.1:7390/api/v1/projects/'+s['project']+'/dicomweb/studies',headers={'authorization':'Bearer '+s['token']});print(json.load(u.urlopen(r))[0]['0020000D']['Value'][0])")
node shot.js "$STUDY"
echo "requests by status:"; awk '{print $1}' requests.log | sort | uniq -c
echo "screenshots: $WORK/list.png $WORK/viewer.png"
