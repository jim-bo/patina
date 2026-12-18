#!/bin/zsh
# Start the windowed desktop app for the area scripts, isolated from your own
# library and settings, with the tiny test detector. Needs a GPU, so run it in
# a normal terminal (or the Claude app's Terminal panel), not a sandbox. Then,
# from another terminal at the repository root:
#
#   python3 e2e/overnight/drive.py e2e/overnight/t01-viewer.txt
#
# Stop with `printf 'quit\n' | python3 e2e/overnight/drive.py -` or Ctrl-C.
cd "${0:A:h}/../.."
OUT=${OUT:-test-data/overnight}
PATINA_CONFIG_DIR=$PWD/$OUT/config PATINA_DATA_DIR=$PWD/$OUT/data \
  ./target/release/patina --models crates/patina-analysis/tests/fixtures \
  --automation-port ${PORT:-7878} 2>&1 | tee $OUT/logs/app.log
