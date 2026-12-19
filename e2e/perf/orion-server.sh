#!/usr/bin/env bash
# Start a scratch patina-server with the ORION CRC33_01 project (19-channel
# immunofluorescence streamed from its public S3 bucket, with the authors'
# 443,514-cell table as detections), serving a web build, for the zoom
# benchmark (e2e/perf/zoom-bench.mjs).
#
#   e2e/perf/orion-server.sh WEB_DIST [PORT]
#
# Prints the viewer's URL for the slide; Ctrl-C stops the server. Needs
# PATINA_SERVER (default target/release/patina-server) and node. Loading
# the cell table takes a few minutes the first time; the data folder
# (PATINA_PERF_DATA, default /tmp/patina-perf) is kept for later runs.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
web="${1:?usage: orion-server.sh WEB_DIST [PORT]}"
port="${2:-7393}"
server="${PATINA_SERVER:-$root/target/release/patina-server}"
data="${PATINA_PERF_DATA:-/tmp/patina-perf}"
url="http://127.0.0.1:$port"

fresh=0
if [ ! -f "$data/.ready" ]; then
    fresh=1
    rm -rf "$data"
    mkdir -p "$data/catalog-locks"
    cp "$root"/catalog/locks/*.lock.tsv "$data/catalog-locks/"
    pass="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9')"
    echo "$pass" >"$data/.pass"
    PATINA_PASSWORD="$pass" "$server" --data "$data" user add bench --admin >/dev/null
fi
pass="$(cat "$data/.pass")"
"$server" --data "$data" --addr "127.0.0.1:$port" --web "$web" --no-docs >"$data/server.log" 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null || true' EXIT
for _ in $(seq 60); do curl -fs "$url/api/v1/server" >/dev/null && break; sleep 1; done
token="$(curl -fsS "$url/api/v1/auth/login" -H 'content-type: application/json' \
    -d "{\"login\":\"bench\",\"password\":\"$pass\",\"client\":\"bench\"}" |
    node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log(JSON.parse(s).token))')"
if [ "$fresh" = 1 ]; then
    grep -P '^orion-crc\t' "$root/deploy/cloudflare/showcase.tsv" >"$data/showcase.tsv"
    node "$root/deploy/cloudflare/scripts/showcase.mjs" "$url" "$token" "$data/showcase.tsv"
    touch "$data/.ready"
fi
echo "token: $token"
echo "$token" >"$data/.token"
curl -fsS "$url/api/v1/projects" -H "authorization: Bearer $token" |
    node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{for(const p of JSON.parse(s))console.log(p.id, p.name)})'
wait $pid
