#!/usr/bin/env bash
# Build the view-only site's snapshot from showcase.tsv, with no computer
# of your own: start a scratch patina-server, load the showcase's public
# slides on it from the data catalog (streamed from their publishers;
# nothing is downloaded whole) with their annotation layers, add the
# showcase's own annotations (scripts/showcase.mjs), and publish the
# projects with `patina-server publish-static`.
#
#   scripts/showcase.sh OUT [--tile-levels N]
#
# Needs `patina-server` on PATH (or PATINA_SERVER) and node.
# Extra arguments go to publish-static.
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
out="${1:?usage: showcase.sh OUT [publish-static options]}"
shift
server="${PATINA_SERVER:-patina-server}"
port="${PORT:-7391}"
url="http://127.0.0.1:$port"

work="$(mktemp -d)"
data="$work/data"
mkdir -p "$data"
pass="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9')"

PATINA_PASSWORD="$pass" "$server" --data "$data" user add publisher --admin >/dev/null
# Slide QC (showcase.mjs runs it) is still an experimental workflow.
PATINA_EXPERIMENTAL_WORKFLOWS=1 "$server" --data "$data" --addr "127.0.0.1:$port" --no-web --no-docs >"$work/server.log" 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null || true; rm -rf "$work"' EXIT
for _ in $(seq 60); do curl -fs "$url/api/v1/server" >/dev/null && break; sleep 1; done

token="$(curl -fsS "$url/api/v1/auth/login" -H 'content-type: application/json' \
    -d "{\"login\":\"publisher\",\"password\":\"$pass\",\"client\":\"showcase\"}" |
    node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log(JSON.parse(s).token))')"
# The repository's locks, so the server lists no bucket again.
mkdir -p "$data/catalog-locks"
cp "$root"/catalog/locks/*.lock.tsv "$data/catalog-locks/"
node "$here/scripts/showcase.mjs" "$url" "$token" "$here/showcase.tsv"

args=()
while IFS= read -r p; do args+=(--project "$p"); done < <(
    curl -fsS "$url/api/v1/projects" -H "authorization: Bearer $token" |
        node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const j=JSON.parse(s);for(const p of (j.projects??j))console.log(p.id)})')
for id in $(grep -v '^#' "$here/showcase.tsv" | grep . | cut -f1 | sort -u); do args+=(--catalog "$id"); done

kill $pid; wait $pid 2>/dev/null || true
"$server" --data "$data" publish-static --out "$out" "${args[@]}" "$@"
