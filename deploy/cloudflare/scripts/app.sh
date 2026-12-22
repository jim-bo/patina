#!/usr/bin/env bash
# Lays out the site's /app/ from scripts/build-web.sh's output: the HTML
# shell (the viewer people use, laptop and phone) becomes /app/ itself,
# and trunk's page, the classic all-egui viewer, moves to
# /app/classic.html. The shell finds the wasm there.
#
#   deploy/cloudflare/scripts/app.sh crates/patina-app/dist deploy/cloudflare/public/app
set -euo pipefail
dist=${1:?the web build (crates/patina-app/dist, with shell/ inside)}
out=${2:?where /app/ goes}
[ -f "$dist/index.html" ] && [ -f "$dist/shell/index.html" ] || {
  echo "$dist needs index.html and shell/index.html (run scripts/build-web.sh)" >&2
  exit 1
}
rm -rf "$out"
cp -r "$dist" "$out"
mv "$out/index.html" "$out/classic.html"
cp "$out/shell/index.html" "$out/index.html"
