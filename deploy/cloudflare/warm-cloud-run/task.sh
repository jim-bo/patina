#!/usr/bin/env bash
# One machine's share of preparing the catalog on Google Cloud Run. Not run by
# hand: scripts/gcp-warm-catalog.mjs puts it in the job's bucket, which Cloud
# Run shows to every machine as the folder $WORK:
#
#   $WORK/slides.tsv                          in: version, id, address
#   $WORK/packs/overview/VERSION/ID.pack      out, as warm-catalog.mjs --from reads
#   $WORK/reports/MACHINE-ATTEMPT.jsonl       out: one line per slide
#   $WORK/reports/MACHINE-ATTEMPT.json        out: what it took
#
# Slides already made are skipped, so a machine that is started again goes on.
set -u -o pipefail
export LC_ALL=C
work=${WORK:?}
n=${CLOUD_RUN_TASK_INDEX:?} of=${CLOUD_RUN_TASK_COUNT:?} attempt=${CLOUD_RUN_TASK_ATTEMPT:-0}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
name=$n-$attempt
received() { awk -F'[: ]+' '{ sub(/^ +/, "") } /:/ && $1 != "lo" { s += $2 } END { printf "%d", s }' /proc/net/dev; }

mkdir -p "$work/reports"
declare -A version
while IFS=$'\t' read -r v id uri; do
  [[ -f $work/packs/overview/$v/$id.pack ]] && continue
  version[$id]=$v
  mkdir -p "$work/packs/overview/$v"
  echo "$uri"
done < <(awk -v n="$n" -v of="$of" 'FNR % of == n' "$work/slides.tsv") >"$tmp/list"

before=$(received)
start=$(date +%s%N)
mkfifo "$tmp/reports"
# On Cloud Run local files are memory, so nothing downloaded is kept and each
# pack leaves as soon as it is made.
PATINA_STREAM_CACHE=off PATINA_CONFIG_DIR=$tmp/config RUST_LOG=off \
  patina-server pack-tiles --out "$tmp/packs" --slides "${SLIDES:-12}" <"$tmp/list" >"$tmp/reports" &
server=$!
while grep VmHWM "/proc/$server/status" >"$tmp/peak.new" 2>/dev/null && [[ -s $tmp/peak.new ]]; do
  mv "$tmp/peak.new" "$tmp/peak"
  sleep 0.5
done &
made=0 failed=0
while read -r line; do
  [[ $line =~ \"image\":\"([0-9a-f]{20})\" ]] || continue
  id=${BASH_REMATCH[1]}
  if [[ $line == *'"error":'* ]]; then
    failed=$((failed + 1))
  elif mv "$tmp/packs/$id.pack" "$work/packs/overview/${version[$id]}/$id.pack"; then
    made=$((made + 1))
  else
    failed=$((failed + 1))
    line="{\"image\":\"$id\",\"error\":\"could not be saved\"}"
  fi
  echo "$line" >>"$tmp/lines"
done <"$tmp/reports"
wait "$server"
code=$?
end=$(date +%s%N)
wait
times >"$tmp/times"
cpu=$(awk 'NR == 2 { for (i = 1; i <= 2; i++) { split($i, t, /[ms]/); s += t[1] * 60 + t[2] } printf "%.1f", s }' "$tmp/times")
peak=$(awk '{ printf "%d", $2 / 1000 }' "$tmp/peak" 2>/dev/null)
[[ -f $tmp/lines ]] && cp "$tmp/lines" "$work/reports/$name.jsonl"
tee "$work/reports/$name.json" <<EOF
{"machine":$n,"attempt":$attempt,"asked":$(wc -l <"$tmp/list"),"made":$made,"failed":$failed,"seconds":$(awk -v a="$start" -v b="$end" 'BEGIN { printf "%.1f", (b - a) / 1e9 }'),"cpu_seconds":$cpu,"received_mb":$((($(received) - before) / 1000000)),"peak_mb":${peak:-0}}
EOF
# Stopped by itself, or nothing worked: let Cloud Run start it again.
((code == 0)) && ((made > 0 || failed == 0))
