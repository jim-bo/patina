#!/usr/bin/env bash
# Lets cargo reuse Patina's own compiled crates from a kept target/.
#
#   scripts/source-times.sh restore   after the checkout, before compiling
#   scripts/source-times.sh save      after compiling
#
# Cargo compiles a crate again when a source file is newer than its result,
# and a checkout makes every file new. `save` notes in target/ which version
# of every file was compiled; `restore` gives the files that still have that
# version an old date. The rest stay new, so their crates are compiled.
set -euo pipefail
cd "$(dirname "$0")/.."
list=target/.compiled-sources
case "${1:-}" in
  save)
    # What was compiled: only a clean checkout can be named by its versions.
    git diff --quiet HEAD -- && git ls-files -s | sort > "$list"
    ;;
  restore)
    [ -f "$list" ] || { echo "nothing compiled before"; exit 0; }
    git ls-files -s | sort > "$list.now"
    same=$(comm -12 "$list" "$list.now" | wc -l)
    comm -12 "$list" "$list.now" | cut -f2- | tr '\n' '\0' | xargs -0 touch -t 202001010000
    echo "$same of $(wc -l < "$list.now") files are as compiled before"
    # Gone until the next save: if this run stops halfway, target/ holds
    # some crates of other versions, and none may pass for the old ones.
    rm -f "$list" "$list.now"
    ;;
  *) echo "usage: $0 save|restore" >&2; exit 2 ;;
esac
