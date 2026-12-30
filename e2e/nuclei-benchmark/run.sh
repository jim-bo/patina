#!/usr/bin/env bash
# Every run of one method that runs.toml lists, on this machine's share (SHARD).
# With ONLY="ocelot puma", only on those sets.
#   ./run.sh METHOD ORIGINALS_PYTHON      the second is not needed for nuclei-threshold
set -euo pipefail
cd "$(dirname "$0")"
method=$1 original=${2-}
read -ra sets < <(python -c "import tomllib; print(*tomllib.load(open('runs.toml', 'rb'))['$method']['sets'])")
for set in "${sets[@]}"; do
  if [[ -n "${ONLY-}" && " $ONLY " != *" $set "* ]]; then continue; fi
  if [ -n "$original" ]; then "$original" original.py "$method" "$set"; fi
  for run in patina-same patina-shipped; do
    if grep -A20 -F "[$method]" runs.toml | sed '1!{/^\[/,$d}' | grep -q "^$run = '"; then
      python patina.py "$method" "$run" "$set"
    fi
  done
done
