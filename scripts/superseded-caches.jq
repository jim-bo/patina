# Reads GitHub's list of Actions caches and prints the id and key of each one
# that a newer cache of the same kind has replaced. Only build caches
# (rust-cache, the deployed web viewer) and the slide corpus are considered; anything else is kept.
# Used by .github/workflows/cache-tidy.yml.
def kind:
  if test("^v0-rust-.+-[0-9a-f]{8}-[0-9a-f]{8}$") then sub("-[0-9a-f]{8}-[0-9a-f]{8}$"; "")
  elif test("^corpus-core-[0-9a-f]{64}-[0-9a-f]{12}$") then "corpus-core"
  elif test("^web-viewer-[0-9a-f]{20}$") then "web-viewer"
  else empty end;
[.actions_caches[] | . + {kind: (.key | kind)}]
| group_by(.kind)[]
| sort_by(.created_at) | .[:-1][]
| "\(.id) \(.key)"
