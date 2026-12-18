#!/usr/bin/env python3
"""A tiny MCP-over-HTTP client for patina-server (/mcp) and `patina --mcp-http`.

    python3 e2e/overnight/mcp.py URL TOKEN_FILE tools/list [--names]
    python3 e2e/overnight/mcp.py URL TOKEN_FILE initialize
    python3 e2e/overnight/mcp.py URL TOKEN_FILE TOOL ['{"json": "args"}'] [--max N]

Prints the JSON-RPC reply (cut to --max characters, default 3000). With
tools/list --names, prints one line per tool: name | required | properties.
HTTP errors are printed as 'HTTP <code>: <body>'.
"""
import json
import sys
import urllib.error
import urllib.request

url, tokfile, name = sys.argv[1], sys.argv[2], sys.argv[3]
args = json.loads(sys.argv[4]) if len(sys.argv) > 4 and not sys.argv[4].startswith("--") else {}
mx = int(sys.argv[sys.argv.index("--max") + 1]) if "--max" in sys.argv else 3000
tok = open(tokfile).read().strip()

if name == "tools/list":
    body = {"jsonrpc": "2.0", "id": 1, "method": name, "params": {}}
elif name == "initialize":
    body = {"jsonrpc": "2.0", "id": 1, "method": name, "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "overnight", "version": "0"}}}
else:
    body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": name, "arguments": args}}

req = urllib.request.Request(url, data=json.dumps(body).encode(), headers={
    "Authorization": "Bearer " + tok,
    "Content-Type": "application/json",
    "Accept": "application/json, text/event-stream"})
try:
    out = urllib.request.urlopen(req, timeout=300).read().decode()
except urllib.error.HTTPError as e:
    out = f"HTTP {e.code}: {e.read().decode()}"

if name == "tools/list" and "--names" in sys.argv and not out.startswith("HTTP"):
    for t in json.loads(out)["result"]["tools"]:
        schema = t.get("inputSchema", {})
        print(t["name"], "|", ",".join(schema.get("required", [])), "|",
              ",".join(schema.get("properties", {}).keys()))
else:
    print(out if len(out) <= mx else out[:mx] + f"... [{len(out)} chars]")
