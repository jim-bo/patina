#!/usr/bin/env bash
# Build the archive for preparing the catalog's slides on a Linux server
# (docs/view-only.md, "On a server"): warm.sh, the list of slides and a
# patina-server that runs on any x86_64 Linux with glibc 2.17 or newer (2012;
# Red Hat 7, Ubuntu 14.04). Needs cargo-zigbuild and zig
# (`pip install cargo-zigbuild ziglang`), Node 22 and Python 3.11.
#
#   scripts/warm-bundle.sh OUT_DIR
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:?usage: scripts/warm-bundle.sh OUT_DIR}
target=x86_64-unknown-linux-gnu
rustup target add "$target" >/dev/null 2>&1 || true
CARGO_PROFILE_RELEASE_STRIP=symbols cargo zigbuild --release -p patina-server --target "$target.2.17"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
dir=$work/patina-warm
mkdir "$dir"
cp "target/$target/release/patina-server" deploy/cloudflare/warm-server/warm.sh "$dir/"
node deploy/cloudflare/scripts/warm-catalog.mjs --slide-list "$dir/slides.tsv"
git rev-parse HEAD >"$dir/VERSION"
cp LICENSE* "$dir/" 2>/dev/null || true
mkdir -p "$out"
tar -C "$work" -czf "$out/patina-warm-linux-x86_64.tar.gz" patina-warm
(cd "$out" && sha256sum patina-warm-linux-x86_64.tar.gz)
