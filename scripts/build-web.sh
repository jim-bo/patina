#!/usr/bin/env bash
# Builds everything the server serves at /app/ into crates/patina-app/dist:
# the wasm viewer (trunk) at the top, and the HTML shell (web-shell/,
# Svelte) under shell/, served at /app/shell/.
#
#   scripts/build-web.sh
#   scripts/build-web.sh --shell-only   keep the wasm viewer in dist/ as it is
#
# Needs trunk, the wasm32-unknown-unknown target, and Node 22 with npm.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
[ "${1:-}" = --shell-only ] || (cd crates/patina-app && trunk build --release)
(cd web-shell && npm ci --no-audit --no-fund && npm run build)
rm -rf crates/patina-app/dist/shell
cp -r web-shell/dist crates/patina-app/dist/shell
# How big the viewer is, for the shell to say how far along its download is:
# a compressed answer doesn't.
page=crates/patina-app/dist/index.html
if ! grep -q patina:viewer-bytes "$page"; then
  bytes=$(wc -c < "$(ls crates/patina-app/dist/patina-*_bg.wasm)" | tr -d ' ')
  sed -i.bak "s#</head>#<meta name=\"patina:viewer-bytes\" content=\"$bytes\"></head>#" "$page"
  rm "$page.bak"
fi
