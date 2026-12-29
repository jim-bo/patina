#!/bin/bash
# Times `patina anatomy` on this Mac's graphics card and processor, on ten
# public CT series, in one temporary folder. Changes nothing else.
# Usage: scripts/time-anatomy-mac.sh NEW_FOLDER [BRANCH]
# The results are in NEW_FOLDER/log.txt; the folder takes about 5 GB, and is
# yours to delete. The numbers in docs/anatomy.md come from it.
set -u
W=$1; BRANCH=${2:-main}; mkdir -p "$W/out" "$W/ct" "$W/models" "$W/config"; cd "$W" || exit 1
exec > "$W/log.txt" 2>&1
trap 'echo "exit $?" > "$W/finished"' EXIT
export PATINA_CONFIG_DIR="$W/config" CARGO_TARGET_DIR="$W/target" PATH="$HOME/.cargo/bin:$PATH"
echo "== started $(date)"; pmset -g batt | head -2; pmset -g | grep -i lowpower
git clone -q --depth 1 --branch "$BRANCH" https://github.com/jim-bo/patina patina || exit 1
(cd patina && git rev-parse HEAD && mkdir -p crates/patina-anatomy/examples &&
 echo 'fn main() { std::process::exit(patina_anatomy::cli::main(std::env::args().skip(1).collect())) }' > crates/patina-anatomy/examples/anatomy.rs &&
 cargo build -q --release -p patina-anatomy --examples) || exit 1
A="$W/target/release/examples/anatomy"
echo "== the card against the processor, small networks"
(cd patina && PATINA_TEST_CARD=1 cargo test --release -p patina-anatomy --lib gpu -- --nocapture 2>&1 | tail -20)
echo "== downloads"
get() {
  curl -sS "https://idc-open-data.s3.amazonaws.com/?list-type=2&prefix=$2/&max-keys=1000" | grep -o '<Key>[^<]*</Key>' | sed 's/<[^>]*>//g' > "$W/$1.keys"
  mkdir -p "$W/ct/$1"; (cd "$W/ct/$1" && sed 's#^#https://idc-open-data.s3.amazonaws.com/#' "$W/$1.keys" | xargs -P 8 -n 8 curl -sS --fail --remote-name-all)
  echo "$1 $(ls "$W/ct/$1" | wc -l) of $(wc -l < "$W/$1.keys") files"
}
get c4kc 5d025c8b-ac15-418c-a643-89e2ac64327f
get pda 30ab3901-2a3b-4fd4-a703-7fafaf05d453
get sar 379cbd76-13ad-4bfd-ba8e-29e323d3dc35
get ucec c26d2910-deef-445b-9739-fa96f9bc3dcb
get colonography ffdefb1b-b632-4e94-93a2-a07ee16a62a6
get hcc c93d04f7-2805-4b29-a62d-bb8c04cd7d48
get lidc 82bcf8a4-3c86-48ce-8e71-9a787e497f9a
get pediatric b067f40f-fc69-4405-b6fc-935ae6f1ce58
get stageii 49290e2a-701a-4d99-b9ba-f9aa1045f767
get lihc 148fdd9e-39d5-4cc0-86e3-108830771a9a
run() { # name device output [--fast]
  echo "-- $1 $2 ${4:-} $3"
  /usr/bin/time -l "$A" "$W/ct/$1" --out "$W/out/$3.dcm" --models "$W/models" --device "$2" ${4:-} > "$W/one.txt" 2>&1
  grep -E "structures outlined|graphics card|rror| real |maximum resident|peak memory|swaps" "$W/one.txt" || tail -5 "$W/one.txt"
}
echo "== warm up, not counted"; run hcc gpu warm; run hcc gpu warm-fast --fast
echo "== busiest programs"; uptime; top -l 2 -n 8 -o cpu -stats command,cpu | tail -8
echo "== timing"
for s in c4kc pda sar ucec colonography hcc lidc pediatric stageii lihc; do run $s gpu $s-gpu; run $s cpu $s-cpu; done
echo "== repeats"; run c4kc gpu c4kc-gpu2; run c4kc gpu c4kc-gpu3
for i in 1 2; do run hcc gpu hcc-fast-gpu$i --fast; run hcc cpu hcc-fast-cpu$i --fast; done
uptime; sysctl vm.swapusage; echo "== done $(date)"
