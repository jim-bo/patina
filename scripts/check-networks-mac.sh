#!/bin/bash
# Do Patina's networks find the same on this Mac's graphics card as on its
# processor? Builds Patina with Metal, downloads four public models and runs
# both on one public slide, in one new folder. Changes nothing else.
# Usage: scripts/check-networks-mac.sh NEW_FOLDER [BRANCH]
# The results are in NEW_FOLDER/log.txt; the folder takes about 8 GB, and is
# yours to delete. The numbers in docs/where-methods-run.md come from it.
set -u
W=$1; BRANCH=${2:-main}; mkdir -p "$W/config"; cd "$W" || exit 1
exec > "$W/log.txt" 2>&1
trap 'echo "exit $?" > "$W/finished"' EXIT
export PATINA_CONFIG_DIR="$W/config" CARGO_TARGET_DIR="$W/target" PATH="$HOME/.cargo/bin:$PATH"
echo "== started $(date)"; sysctl -n machdep.cpu.brand_string hw.ncpu; pmset -g batt | head -2; pmset -g | grep -i lowpower
git clone -q --depth 1 --branch "$BRANCH" https://github.com/jim-bo/patina patina || exit 1
cd patina && git rev-parse HEAD
echo "== building $(date)"
cargo build -q --release -p patina-server --features metal --example device_check || exit 1
cargo build -q --release -p patina-analysis --example fetch_models || exit 1
E="$W/target/release/examples"
echo "== downloads $(date)"
"$E/fetch_models" "$W/models" stardist-he cellpose-sam kongnet-he dinov2-small || exit 1
for d in metal cpu; do
  echo "== $d $(date)"
  PATINA_DEVICE=$d /usr/bin/time -l "$E/device_check" "$W/models" guides/slides/pancreas-he.ome.tif "$W/$d.json" 2>&1 |
    grep -vE "^ +[0-9]+ +(page|block|messages|signals|voluntary|involuntary|average|instructions|cycles)"
done
echo "== one against the other"
"$E/device_check" --compare "$W/cpu.json" "$W/metal.json"
uptime; echo "== done $(date)"
