#!/usr/bin/env bash
# Get a fresh Linux machine (a cloud session, a CI runner, a new laptop VM)
# ready to build and test Patina, and warm the build caches so the first
# real build is incremental:
#
#   bash scripts/dev-setup.sh          # tools + warm builds (about 15 min cold)
#   bash scripts/dev-setup.sh --tools  # tools only
#
# Idempotent: a second run skips what is already there and finishes in
# seconds. Installs, as needed:
#   - the Rust toolchain named by rust-version in Cargo.toml, with the
#     wasm32 target, rustfmt and clippy;
#   - trunk (the browser bundler), the version full.yml uses;
#   - Mesa's software Vulkan (lavapipe), which patina-app's UI tests and
#     the desktop app under Xvfb need on a machine with no GPU; and Xvfb;
#   - Playwright for Node, only if `require("playwright")` fails (cloud
#     sessions come with it and a matching Chromium);
#   - numpy/tifffile/imagecodecs for the OME fixtures.
# It also turns on the hook that refuses to push a private key.
# Then it builds, without debug info (debug info fills a cloud session's
# disk): the native app and server, the browser bundle, and the synthetic
# test data in test-data/synthetic (scripts/make-synthetic-data.mjs).
# See docs/testing.md "Testing in a cloud session".
set -euo pipefail
cd "$(dirname "$0")/.."
TRUNK_VERSION=0.22.2
tools_only=0
[ "${1:-}" = "--tools" ] && tools_only=1
SUDO=""
[ "$(id -u)" = 0 ] || SUDO="sudo"
say() { printf '== %s\n' "$*"; }

# Refuse to push a private key (scripts/check-secrets.mjs).
git config core.hooksPath .githooks

rust_version="$(sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
if ! command -v rustup >/dev/null; then
    say "rustup"
    curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
fi
if ! rustup toolchain list | grep -q "^$rust_version"; then
    say "Rust $rust_version"
    rustup toolchain install "$rust_version" --profile minimal -c rustfmt,clippy -t wasm32-unknown-unknown
fi
# If the default toolchain is older than rust-version (a cloud image's
# stable can lag), use the named one in this checkout only.
have="$(rustc --version | awk '{print $2}')"
if [ "$(printf '%s\n%s\n' "$rust_version" "$have" | sort -V | head -1)" != "$rust_version" ]; then
    say "rustc $have is older than $rust_version: rustup override for this checkout"
    rustup override set "$rust_version" >/dev/null
fi
rustup component add rustfmt clippy >/dev/null 2>&1 || true
rustup target add wasm32-unknown-unknown >/dev/null 2>&1 || true

if ! command -v trunk >/dev/null || ! trunk --version | grep -q "$TRUNK_VERSION"; then
    say "trunk $TRUNK_VERSION"
    curl -fsSL --retry 3 "https://github.com/trunk-rs/trunk/releases/download/v$TRUNK_VERSION/trunk-x86_64-unknown-linux-gnu.tar.gz" |
        $SUDO tar xz -C /usr/local/bin
fi

need_apt=()
dpkg -s mesa-vulkan-drivers >/dev/null 2>&1 || need_apt+=(mesa-vulkan-drivers libvulkan1)
command -v xvfb-run >/dev/null || need_apt+=(xvfb)
if [ ${#need_apt[@]} -gt 0 ]; then
    say "apt: ${need_apt[*]}"
    $SUDO apt-get update -qq
    DEBIAN_FRONTEND=noninteractive $SUDO apt-get install -y -qq "${need_apt[@]}" >/dev/null
fi

if ! node -e 'require("playwright")' >/dev/null 2>&1; then
    say "Playwright"
    npm install --no-save --no-package-lock playwright@1
    npx playwright install --with-deps chromium
fi

if ! python3 -c 'import numpy, tifffile, imagecodecs' >/dev/null 2>&1; then
    say "Python packages for the OME fixtures"
    python3 -m pip install --quiet numpy tifffile imagecodecs "zarr>=3" ||
        python3 -m pip install --quiet --break-system-packages numpy tifffile imagecodecs "zarr>=3"
fi

[ "$tools_only" = 1 ] && { say "tools ready"; exit 0; }

export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_RELEASE_DEBUG=0
say "build the app and server (debug)"
cargo build -p patina-app --bin patina -p patina-server --bin patina-server
say "build the browser bundle"
(cd crates/patina-app && trunk build)
say "make the synthetic test data"
node scripts/make-synthetic-data.mjs
say "ready: node e2e/layout/run.mjs checks layout at laptop and phone sizes"
