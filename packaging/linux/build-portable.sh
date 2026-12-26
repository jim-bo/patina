#!/usr/bin/env bash
# Builds one program of the release for Linux x86_64 so that it runs on
# Red Hat, Rocky and Alma Linux 8 and newer, which many clusters use, and on
# Ubuntu 20.04 and newer, whatever this machine runs. Zig links it against
# the older C library (glibc) and puts the C++ library inside.
#
#   packaging/linux/build-portable.sh PROGRAM -p PACKAGE [cargo's options]
#
# The result is target/x86_64-unknown-linux-gnu/dist/PROGRAM. Fails when it
# still needs a newer glibc. Needs zig and cargo-zigbuild
# (`pip install cargo-zigbuild ziglang`).
set -euo pipefail

GLIBC=2.28
PROGRAM=${1:?program}
shift
TARGET=x86_64-unknown-linux-gnu

cd "$(dirname "$0")/../.."
rustup target add "$TARGET"
cargo zigbuild --profile dist --locked --target "$TARGET.$GLIBC" "$@"

BIN="target/$TARGET/dist/$PROGRAM"
NEEDS=$(objdump -T "$BIN" | grep -oE 'GLIBC_[0-9.]+' | sed 's/GLIBC_//' | sort -Vu | tail -1)
echo "$PROGRAM needs glibc $NEEDS"
if [ "$(printf '%s\n' "$NEEDS" "$GLIBC" | sort -V | tail -1)" != "$GLIBC" ]; then
  echo "$PROGRAM needs glibc $NEEDS; the release promises $GLIBC" >&2
  exit 1
fi
# The C++ library is newer here than on those systems, so it has to be inside.
if objdump -p "$BIN" | grep -q 'NEEDED.*libstdc++'; then
  echo "$PROGRAM needs this machine's libstdc++" >&2
  exit 1
fi
