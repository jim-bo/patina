#!/bin/zsh
# The repository's own end-to-end scripts, headless input (bug 8) and the pan
# benchmarks. Needs a GPU and opens windows: run in a normal terminal, and run
# nothing else heavy at the same time (one benchmark at a time).
# e2e/viewer.txt needs `patina-server --demo` on 127.0.0.1:7171, as CI starts it.
# Output: $OUT/logs/e2e-bench.log
cd "${0:A:h}/../.."
OUT=${OUT:-test-data/overnight}
exec > >(tee $OUT/logs/e2e-bench.log) 2>&1
rm -f e2e-out/project.patina
./target/release/patina-server --demo > $OUT/logs/demo-server.log 2>&1 &
DEMO=$!
sleep 2
for s in viewer project analysis; do
  echo "=== e2e/$s.txt"
  PATINA_CONFIG_DIR=$PWD/$OUT/config-e2e-$s PATINA_DATA_DIR=$PWD/$OUT/data-e2e \
    ./target/release/patina --models crates/patina-analysis/tests/fixtures --automation e2e/$s.txt 2>&1 \
    | grep -E "ERROR|panick" | head -20
  echo "exit ${pipestatus[1]}"
done
kill $DEMO

echo "=== headless key/click/scroll (bug 8)"
printf 'demo\nwait\nkey Plus\nclick 400 300\nscroll 400 300 -100\nstate\nquit\n' > $OUT/headless-input.txt
PATINA_CONFIG_DIR=$PWD/$OUT/config-e2e-headless ./target/release/patina --headless --automation $OUT/headless-input.txt 2>&1 | tail -3
echo "exit ${pipestatus[1]}"

echo "=== pan benchmark"
PATINA_CONFIG_DIR=$PWD/$OUT/config-bench ./target/release/patina test-data/corpus/large-aperio-cmu1/CMU-1.svs --bench 2>&1 | grep -E '^bench'
if [[ -f test-data/big-50ch.ome.zarr/zarr.json ]]; then
  PATINA_CONFIG_DIR=$PWD/$OUT/config-bench ./target/release/patina test-data/big-50ch.ome.zarr --bench 2>&1 | grep -E '^bench'
fi
echo E2E_BENCH_DONE
