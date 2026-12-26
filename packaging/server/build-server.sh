#!/usr/bin/env bash
# Builds the Linux x86_64 server bundle: patina-server, the browser build
# with its HTML shell (web/) and the documentation site (docs/), which the server finds next to
# itself and serves at / and /docs/.
#
#   packaging/server/build-server.sh VERSION OUT_DIR
#
# Needs trunk, mdbook and Node 22 (npm) on PATH, the wasm32-unknown-unknown target, and what
# packaging/linux/build-portable.sh needs, which makes the program run on older systems too.
set -euo pipefail

VERSION=${1:?version}
OUT=${2:?output dir}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
WORK=$(mktemp -d)
ARCH=x86_64
NAME="patina-server-$VERSION-linux-$ARCH"

cd "$ROOT"
packaging/linux/build-portable.sh patina-server -p patina-server --features patina-server/postgres,patina-server/firestore
scripts/build-web.sh
mdbook build

mkdir -p "$OUT" "$WORK/$NAME"
cp target/x86_64-unknown-linux-gnu/dist/patina-server "$WORK/$NAME/"
cp -r crates/patina-app/dist "$WORK/$NAME/web"
cp -r target/book "$WORK/$NAME/docs"
cp packaging/server/README.md "$WORK/$NAME/"
"$WORK/$NAME/patina-server" --help >/dev/null
tar -C "$WORK" -czf "$OUT/$NAME.tar.gz" "$NAME"
# The Docker image is built from the unpacked bundle.
rm -rf "$OUT/server-bundle"
cp -r "$WORK/$NAME" "$OUT/server-bundle"
ls -la "$OUT"
