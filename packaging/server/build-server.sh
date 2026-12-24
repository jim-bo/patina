#!/usr/bin/env bash
# Builds the Linux x86_64 server bundle: patina-server, the browser build
# with its HTML shell (web/) and the documentation site (docs/), which the server finds next to
# itself and serves at / and /docs/.
#
#   packaging/server/build-server.sh VERSION OUT_DIR
#
# Needs trunk, mdbook and Node 22 (npm) on PATH and the wasm32-unknown-unknown target. Build
# on the oldest Ubuntu you want to support (CI uses 22.04), because the
# binary links against the build machine's glibc.
set -euo pipefail

VERSION=${1:?version}
OUT=${2:?output dir}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
WORK=$(mktemp -d)
ARCH=x86_64
NAME="patina-server-$VERSION-linux-$ARCH"

cd "$ROOT"
cargo build --profile dist --locked -p patina-server --features patina-server/postgres,patina-server/firestore
scripts/build-web.sh
mdbook build

mkdir -p "$OUT" "$WORK/$NAME"
cp target/dist/patina-server "$WORK/$NAME/"
cp -r crates/patina-app/dist "$WORK/$NAME/web"
cp -r target/book "$WORK/$NAME/docs"
cp packaging/server/README.md "$WORK/$NAME/"
"$WORK/$NAME/patina-server" --help >/dev/null
tar -C "$WORK" -czf "$OUT/$NAME.tar.gz" "$NAME"
# The Docker image is built from the unpacked bundle.
rm -rf "$OUT/server-bundle"
cp -r "$WORK/$NAME" "$OUT/server-bundle"
ls -la "$OUT"
