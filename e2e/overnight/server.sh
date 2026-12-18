#!/bin/zsh
# Build the browser version and start a throwaway `patina serve` on port 7290
# with its own data folder, so your real server (127.0.0.1:7272) is not
# touched. Prints a one-time sign-in link for the browser; the agents' token
# is in $OUT/server/mcp-token (local-token on builds before #108).
#
#   zsh e2e/overnight/server.sh
#   NO_WEB_BUILD=1 zsh e2e/overnight/server.sh   # reuse crates/patina-app/dist
cd "${0:A:h}/../.."
OUT=${OUT:-test-data/overnight}
if [[ ${NO_WEB_BUILD:-0} != 1 ]]; then
  (cd crates/patina-app && ~/.cargo/bin/trunk build --release > ../../$OUT/logs/trunk.log 2>&1) || { echo "trunk build failed: $OUT/logs/trunk.log"; exit 1; }
fi
PATINA_CONFIG_DIR=$PWD/$OUT/config-server PATINA_DATA_DIR=$PWD/$OUT/data \
  ./target/release/patina serve --addr 127.0.0.1:${SERVER_PORT:-7290} \
  --data $OUT/server --slides $OUT/server-slides --web crates/patina-app/dist \
  --models crates/patina-analysis/tests/fixtures 2>&1 | tee $OUT/logs/serve.log
