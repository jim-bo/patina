#!/bin/zsh
# The patina-desktop MCP over HTTP, headless. Needs a GPU: run in a normal
# terminal. Starts `patina --mcp-http 7300 --headless` in the background with
# its own settings folder, runs the calls, then stops it.
# Output: $OUT/logs/desktop-mcp.log
cd "${0:A:h}/../.."
ROOT=$PWD
OUT=${OUT:-test-data/overnight}
CFG=$ROOT/$OUT/config-mcp
mkdir -p $CFG
PATINA_CONFIG_DIR=$CFG PATINA_DATA_DIR=$ROOT/$OUT/data ./target/release/patina \
  --models crates/patina-analysis/tests/fixtures --mcp-http 7300 --headless > $OUT/logs/desktop-mcp-app.log 2>&1 &
APP=$!
sleep 6
exec > >(tee $OUT/logs/desktop-mcp.log) 2>&1
d() { python3 e2e/overnight/mcp.py http://127.0.0.1:7300/mcp $CFG/mcp-token "$@"; echo; }
d initialize --max 600
d tools/list --names | wc -l
d file_open_path "{\"target\":\"$ROOT/test-data/corpus/large-aperio-cmu1/CMU-1.svs\"}" --max 300
d wait
d screenshot '{"max_size":512}' --max 200
d state_get --max 500
d objects_add '{"rectangle":[10000,10000,500,500],"class":"Tumor"}'
echo "### people-only steps are refused"
d review_sign_off '{}'
d review_answer '{"key":"x","answer":"strip"}'
echo "### wrong types are ignored (N47); unknown tool"
d view_set '{"zoom":"big"}'
d nonexistent_tool '{}'
echo "### a fluorescence-only model on RGB starts, then fails (N48)"
d analysis_detect '{"detector":"tiny-stardist","whole_slide":true}'
sleep 5
d analysis_status
kill $APP
echo DESKTOP_MCP_DONE
