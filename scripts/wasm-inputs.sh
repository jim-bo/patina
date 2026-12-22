#!/usr/bin/env bash
# Prints a hash of everything the browser build of the viewer (trunk, in
# scripts/build-web.sh) can depend on: every file in git except folders the
# Rust code never reads, and the compiler's version. The deploy workflow
# keeps the finished build under this name and skips the compile when it is
# there. A folder missing from the list below costs a needless rebuild; one
# wrongly on it would ship an old viewer, so add to it with care.
set -euo pipefail
cd "$(dirname "$0")/.."
{
  rustc -V
  echo "trunk ${TRUNK_VERSION:-}"
  git ls-files -s -- . ':!web-shell' ':!deploy' ':!e2e' ':!mockups' ':!spikes' ':!.github' ':!packaging' ':!docs/reference'
} | sha256sum | cut -c1-20
