#!/bin/zsh
# patina-server MCP checks against the throwaway server from server.sh.
# Run from any terminal once the server prints its link. Output:
# $OUT/logs/server-mcp.log. Each block names the finding it checks.
cd "${0:A:h}/../.."
ROOT=$PWD
OUT=${OUT:-test-data/overnight}
URL=http://127.0.0.1:${SERVER_PORT:-7290}
TOK=$OUT/server/mcp-token; [[ -f $TOK ]] || TOK=$OUT/server/local-token
SS=$OUT/server-slides
exec > >(tee $OUT/logs/server-mcp.log) 2>&1
m() { python3 e2e/overnight/mcp.py $URL/mcp $TOK "$@"; echo; }
text() { python3 -c 'import json,sys; j=json.load(sys.stdin); print(j["result"]["content"][0]["text"])'; }

m whoami
m tools/list --names
echo "### project"
P=$(python3 e2e/overnight/mcp.py $URL/mcp $TOK create_project '{"name":"Server overnight"}' --max 999999 | text | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')
echo "PROJECT=$P"

echo "### register_slides: names relative to the slide folder fail (N38); admin can escape the folder (N37)"
m register_slides "{\"project\":\"$P\",\"slides\":[{\"path\":\"CMU-1.svs\",\"case\":\"X\"},{\"path\":\"/etc/passwd\",\"case\":\"ABS\"}],\"dataset\":\"All\"}"
m register_slides "{\"project\":\"$P\",\"slides\":[{\"path\":\"$SS/CMU-1.svs\",\"case\":\"S1\"},{\"path\":\"$SS/OS-2.ndpi\",\"case\":\"S2\"},{\"path\":\"$SS/exemplar-001-cycle-07.ome.tiff\",\"case\":\"MX1\"},{\"path\":\"$ROOT/test-data/corpus/aperio-jp2k/JP2K-33003-1.svs\",\"case\":\"OUTSIDE\"}],\"tags\":[\"needs-review\"]}"
m list_server_files '{"dir":"/etc"}' --max 300
echo "### an empty 'All' dataset is left from the failed call (N40)"
m list_datasets "{\"project\":\"$P\"}"

echo "### catalog_load streams 3 TCGA-CHOL slides"
m catalog_plan "{\"project\":\"$P\",\"id\":\"tcga-chol\",\"filter\":\"TCGA-W5-AA2Z\"}"
m catalog_load "{\"project\":\"$P\",\"id\":\"tcga-chol\",\"filter\":\"TCGA-W5-AA2Z\"}"
sleep 15
m list_slides "{\"project\":\"$P\"}" --max 1500
m phi_status "{\"project\":\"$P\"}" --max 1500
S=$(python3 e2e/overnight/mcp.py $URL/mcp $TOK list_slides "{\"project\":\"$P\"}" --max 999999 | text | python3 -c 'import json,sys; print([s["id"] for s in json.load(sys.stdin) if s["name"]=="CMU-1.svs"][0])')
echo "CMU-1 slide id: $S"

echo "### PHI: agents may tighten, never clear or loosen (N26 on the desktop)"
m set_phi "{\"project\":\"$P\",\"slides\":[\"$S\"],\"state\":\"contains_phi\",\"reason\":\"test\"}"
m set_phi "{\"project\":\"$P\",\"slides\":[\"$S\"],\"state\":\"flagged\",\"reason\":\"loosen\"}"
m set_phi "{\"project\":\"$P\",\"slides\":[\"$S\"],\"state\":\"unknown\",\"reason\":\"clear\"}"

echo "### detection and measurement"
m detect_cells "{\"project\":\"$P\",\"slide\":\"$S\",\"detector\":\"nuclei-threshold\",\"rect\":[30500,8000,1000,1000]}"
sleep 10
m detections_summary "{\"project\":\"$P\",\"slide\":\"$S\"}" --max 600
m measure_cells "{\"project\":\"$P\",\"slide\":\"$S\"}" --max 600
m list_jobs "{\"project\":\"$P\",\"active\":false}" --max 2000

echo "### workflows: one template unless PATINA_EXPERIMENTAL_WORKFLOWS=1 (N42)"
m list_templates
m get_template '{"template":"he-tumour"}'
m check_template "{\"toml\":$(python3 -c 'import json,sys; print(json.dumps(open("workflows/slide-qc.toml").read()))')}" --max 600
W=$(python3 e2e/overnight/mcp.py $URL/mcp $TOK create_workflow "{\"project\":\"$P\",\"name\":\"Overnight PHI\",\"template\":\"phi-review\",\"reviewers\":[\"$(whoami)\"],\"protocol\":\"Public test slides\"}" --max 999999 | text | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')
echo "WORKFLOW=$W"
m distribute_cases "{\"project\":\"$P\",\"workflow\":\"$W\"}" --max 1500
m workflow_status "{\"project\":\"$P\",\"workflow\":\"$W\"}" --max 2500
m run_workflow_steps "{\"project\":\"$P\",\"workflow\":\"$W\"}" --max 800
m run_workflow_steps "{\"project\":\"$P\",\"workflow\":\"$W\",\"step\":\"copy\"}" --max 800
m my_work --max 1500

echo "### errors agents see (N39, N41) and ignored arguments (N11)"
m get_tile "{\"project\":\"$P\",\"slide\":\"999\",\"level\":0,\"col\":0,\"row\":0}"
m save_annotations "{\"project\":\"$P\",\"slide\":\"$S\",\"features\":[],\"base_revision\":0}"
m tag_slides "{\"project\":\"$P\",\"slides\":[\"$S\"],\"add\":[\"x\"],\"bogus\":1}"
m audit_log "{\"project\":\"$P\",\"limit\":5}" --max 1500
printf 'wrongtoken' > $OUT/badtoken
python3 e2e/overnight/mcp.py $URL/mcp $OUT/badtoken whoami

echo "### a non-admin user is confined to the slide folders; symlinked slides refused (N50)"
PATINA_PASSWORD=overnight-reader-1 ./target/release/patina-server --data $OUT/server user add reader1 --name "Reader One"
./target/release/patina-server --data $OUT/server group add ReaderLab --level private
./target/release/patina-server --data $OUT/server group member ReaderLab reader1 --owner
curl -s -X POST $URL/api/v1/auth/login -H 'Content-Type: application/json' \
  -d '{"login":"reader1","password":"overnight-reader-1"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])' > $OUT/reader1-token
r() { python3 e2e/overnight/mcp.py $URL/mcp $OUT/reader1-token "$@"; echo; }
RP=$(python3 e2e/overnight/mcp.py $URL/mcp $OUT/reader1-token create_project '{"name":"Reader project","group":"ReaderLab"}' --max 999999 | text | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')
r list_server_files '{"dir":"/etc"}'
r register_slides "{\"project\":\"$RP\",\"slides\":[{\"path\":\"$SS/CMU-1.svs\",\"case\":\"LINK\"},{\"path\":\"$(ls $SS/TCGA-W5-AA34*.svs)\",\"case\":\"REAL\"},{\"path\":\"/etc/passwd\",\"case\":\"ABS\"}]}" --max 2000
echo "PROJECT=$P WORKFLOW=$W"
echo SERVER_MCP_DONE
