#!/bin/zsh
# Figures (#107) and the viewer relay (#108-#111) on the throwaway server.
#   zsh e2e/overnight/figures-relay.sh PROJECT_ID
# PROJECT_ID is the "Server overnight" project server-mcp.sh prints.
# Writes $OUT/shots/80-figure-preview.png and 81-relay-shot.png.
# For the relay part, first open the sign-in link from server.sh in a browser
# and tick Settings > Agents > "Let AI agents drive this tab" (off by default).
cd "${0:A:h}/../.."
OUT=${OUT:-test-data/overnight}
URL=http://127.0.0.1:${SERVER_PORT:-7290}
TOK=$OUT/server/mcp-token; [[ -f $TOK ]] || TOK=$OUT/server/local-token
P=${1:?project id}
exec > >(tee $OUT/logs/figures-relay.log) 2>&1
m() { python3 e2e/overnight/mcp.py $URL/mcp $TOK "$@"; }
text() { python3 -c 'import json,sys; j=json.load(sys.stdin); print(j["result"]["content"][0]["text"])'; }
sid() { m list_slides "{\"project\":\"$P\"}" --max 999999 | text | python3 -c "import json,sys; print([s['id'] for s in json.load(sys.stdin) if s['name'].startswith('$1')][0])"; }
rev() { m get_figure "{\"project\":\"$P\",\"figure\":\"$F\"}" --max 999999 | text | python3 -c 'import json,sys; print(json.load(sys.stdin)["revision"])'; }

HE=$(sid CMU-1.svs); MX=$(sid exemplar-001); DX=$(sid TCGA-W5-AA2Z-01Z)
F=$(m create_figure "{\"project\":\"$P\",\"name\":\"Overnight fig\"}" --max 999999 | text | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')
echo "FIGURE=$F"
m add_figure_panel "{\"project\":\"$P\",\"figure\":\"$F\",\"base_revision\":$(rev),\"slide\":\"$HE\",\"caption\":\"CMU-1 overview\"}" --max 400; echo
m add_figure_panel "{\"project\":\"$P\",\"figure\":\"$F\",\"base_revision\":$(rev),\"slide\":\"$HE\",\"region\":[30500,8000,2000,1500],\"inset_of\":\"p1\",\"caption\":\"Inset\"}" --max 400; echo
echo "### multiplex panel renders nearly black (N51)"
m add_figure_panel "{\"project\":\"$P\",\"figure\":\"$F\",\"base_revision\":$(rev),\"slide\":\"$MX\",\"channels\":[\"Channel 1\",\"Channel 2\"]}" --max 400; echo
m add_figure_panel "{\"project\":\"$P\",\"figure\":\"$F\",\"base_revision\":$(rev),\"slide\":\"$DX\"}" --max 400; echo
echo "### stale revision is a conflict"
m add_figure_panel "{\"project\":\"$P\",\"figure\":\"$F\",\"base_revision\":0,\"slide\":\"$HE\"}" --max 400; echo
m get_figure "{\"project\":\"$P\",\"figure\":\"$F\"}" --max 99999999 | text | python3 -c 'import json,sys; f=json.load(sys.stdin); print(f["legend"]); print(f["issues"])'
m preview_figure "{\"project\":\"$P\",\"figure\":\"$F\"}" --max 99999999 | python3 -c "
import json,sys,base64
for c in json.load(sys.stdin)['result']['content']:
    if c.get('type')=='image': open('$OUT/shots/80-figure-preview.png','wb').write(base64.b64decode(c['data']))"
echo "### exports come back inline (N52)"
for fmt in png tiff svg; do
  m export_figure "{\"project\":\"$P\",\"figure\":\"$F\",\"format\":\"$fmt\"}" --max 99999999 | wc -c | xargs echo "$fmt reply bytes:"
done
m export_figure "{\"project\":\"$P\",\"figure\":\"$F\",\"format\":\"png\",\"dpi\":1200}" --max 99999999 | wc -c | xargs echo "png at 1200 dpi reply bytes:"

echo "### viewer relay"
m list_viewers --max 800; echo
echo "### open_in_viewer reads region as [x0,y0,x1,y1], figure tools as [x,y,w,h] (N53)"
m open_in_viewer "{\"project\":\"$P\",\"slide\":\"$HE\",\"region\":[30500,8000,2000,1500]}" --max 600; echo
sleep 4
m viewer_call '{"tool":"objects_add","arguments":{"rectangle":[31000,8200,500,500],"name":"via relay"}}' --max 400; echo
m viewer_screenshot '{"max_size":600}' --max 99999999 | python3 -c "
import json,sys,base64
for c in json.load(sys.stdin).get('result',{}).get('content',[]):
    if c.get('type')=='image': open('$OUT/shots/81-relay-shot.png','wb').write(base64.b64decode(c['data']))"
echo FIGURES_RELAY_DONE
