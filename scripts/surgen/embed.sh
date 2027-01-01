#!/bin/bash
# Embed the SurGen slides in slides.txt with UNI2-h, 500 tiles each, for the
# study in docs/slide-prediction.md. Each slide (4 GB on average) is downloaded
# while the one before it is embedded, and deleted when it is done.
# Usage: scripts/surgen/embed.sh FOLDER [HOW MANY SLIDES]
# FOLDER needs models/uni2-h.json (patina-server models download uni2-h).
# Run it again to go on where it stopped. FOLDER/log.txt says how far it is.
set -u
HERE=$(cd "$(dirname "$0")" && pwd); W=$1; MANY=${2:-1000}
FROM=https://ftp.ebi.ac.uk/biostudies/fire/S-BIAD/285/S-BIAD1285/Files/SR386_WSIs
EMBED=${EMBED:-$HERE/../../target/release/examples/embed_slide}
TILES=${TILES:-500}; AT_ONCE=${AT_ONCE:-24}; KEEP_FREE_GB=${KEEP_FREE_GB:-20}
PART=$((16 * 1024 * 1024))
mkdir -p "$W/slides" "$W/emb"
say() { echo "$(date '+%F %T') $*" >> "$W/log.txt"; }

# One part of a file, tried until it is whole.
part() {
  local a=$(($1 * PART)) b=$((($1 + 1) * PART - 1)) f i
  f=$(printf '%s/%05d' "$TO" "$1"); [ "$b" -ge "$SIZE" ] && b=$((SIZE - 1))
  for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
    [ -f "$f" ] && [ "$(wc -c < "$f")" -eq $((b - a + 1)) ] && return 0
    curl -sf --connect-timeout 20 --speed-limit 5000 --speed-time 30 -r "$a-$b" -o "$f" "$URL" || sleep $((i * 2))
  done
  [ -f "$f" ] && [ "$(wc -c < "$f")" -eq $((b - a + 1)) ]
}
export -f part; export PART

# A slide, in parts side by side: the archive is slow for each connection.
get() {
  local out="$W/slides/$1" t; t=$(date +%s)
  [ -f "$out" ] && return 0
  export URL="$FROM/$1" TO="$out.parts" SIZE
  SIZE=$(curl -sfI -m 60 --retry 8 --retry-all-errors --retry-delay 3 "$URL" | tr -d '\r' | awk 'tolower($1)=="content-length:"{print $2}')
  [ -n "$SIZE" ] || { say "FAILED $1: the archive does not answer"; return 1; }
  if [ $(($(df -k "$W" | awk 'NR==2{print $4}') / 1048576)) -lt $((KEEP_FREE_GB + 2 * SIZE / 1073741824)) ]; then
    say "STOPPED: less than $KEEP_FREE_GB GB would be free"; touch "$W/full"; return 1
  fi
  mkdir -p "$TO"
  seq 0 $(((SIZE - 1) / PART)) | xargs -P "$AT_ONCE" -I{} bash -c 'part {}' || { say "FAILED $1: download not whole"; return 1; }
  cat "$TO"/* > "$out.new" && [ "$(wc -c < "$out.new")" -eq "$SIZE" ] && mv "$out.new" "$out" && rm -r "$TO" || return 1
  say "got $1, $((SIZE / 1000000)) MB in $(($(date +%s) - t)) s"
}

# Keep a Mac awake for as long as this runs.
command -v caffeinate > /dev/null && caffeinate -i -w $$ &
rm -f "$W/full" "$W/finished"; say "started, $MANY slides at most"
todo=()
while read -r s; do [ -f "$W/emb/${s%.czi}.h5" ] || todo+=("$s"); done < <(head -n "$MANY" "$HERE/slides.txt")
for ((i = 0; i < ${#todo[@]}; i++)); do
  s=${todo[i]}
  if ((i == 0)); then get "$s" & next=$!; fi
  wait "$next"; have=$?
  [ -f "$W/full" ] && break
  if ((i + 1 < ${#todo[@]})); then get "${todo[i + 1]}" & next=$!; fi
  [ $have -eq 0 ] || continue
  out="$W/emb/${s%.czi}.h5"
  if r=$("$EMBED" "$W/models/uni2-h.json" "$W/slides/$s" "$out.new" 0.5 "$TILES" 2>&1); then
    mv "$out.new" "$out"; say "done $s: $r"
  else
    say "FAILED $s: $(echo "$r" | tail -1)"
  fi
  rm -f "$W/slides/$s"
done
wait "${next:-}" 2> /dev/null
say "ended: $(ls "$W/emb" | grep -c 'h5$') embedded"; touch "$W/finished"
