//! `patina --mcp`: the viewer as a Model Context Protocol server on stdio.
//!
//! Every registry command becomes an MCP tool (`view.set` is `view_set`,
//! `objects.add` is `objects_add`), with the command's description and its
//! argument schema. Two tools are not commands because they span frames:
//! `screenshot` returns the canvas, or a slide region, as an image, and
//! `wait` returns once every visible tile has loaded.
//!
//! Messages are newline-delimited JSON-RPC 2.0 on stdin and stdout, as the
//! MCP stdio transport specifies; logs go to stderr. Tool calls run on the
//! UI thread through the same queue as `--automation-port`, so an agent's
//! changes land in the undo history and the action log (as `agent`).

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::automation::Cmd;

/// Protocol versions this server speaks, newest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Commands that only make sense for a person at the keyboard: they open
/// dialogs or edit the clipboard.
const UI_ONLY: [&str; 8] = [
    "file.open",
    "project.add-folder",
    "file.open-folder",
    "file.open-url",
    "objects.properties",
    "edit.copy",
    "edit.escape",
    "file.demo-multiplex",
];

const INSTRUCTIONS: &str = "Patina is a whole-slide image viewer for digital pathology. \
Coordinates are level-0 slide pixels (x right, y down). Start with state_get to see the open slide, \
its size, pixel size (microns_per_pixel) and the visible region; open one with file_open_path or file_demo. \
Use view_set to move the view and screenshot to look (pass region to see a slide area without changing the view). \
Annotations are QuPath-compatible GeoJSON: objects_get reads them with measurements, objects_add / objects_update / \
edit_delete change them, objects_classes lists classes. Every change can be undone with edit_undo and is recorded \
in state_action_log with source 'agent'. The person may be watching and editing too.";

/// The MCP tool name for a command id.
pub fn tool_name(id: &str) -> String {
    id.replace(['.', '-'], "_")
}

/// The MCP tool list from the registry's commands.
pub fn tools(commands: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = commands
        .iter()
        .filter(|c| !UI_ONLY.contains(&c["id"].as_str().unwrap_or("")))
        .map(|c| {
            let mut desc = c["description"].as_str().unwrap_or("").to_owned();
            if desc.is_empty() {
                desc = c["label"].as_str().unwrap_or("").to_owned();
            }
            if c["needs_slide"].as_bool() == Some(true) {
                desc += " Needs an open slide.";
            }
            if c["needs_project"].as_bool() == Some(true) {
                desc += " Needs an open project.";
            }
            let schema = match &c["params"] {
                Value::Null => json!({ "type": "object", "properties": {} }),
                p => p.clone(),
            };
            let read_only = c["read_only"].as_bool().unwrap_or(false);
            json!({
                "name": tool_name(c["id"].as_str().unwrap_or("")),
                "title": c["label"],
                "description": desc,
                "inputSchema": schema,
                "annotations": { "readOnlyHint": read_only, "destructiveHint": false },
            })
        })
        .collect();
    out.push(json!({
        "name": "screenshot",
        "title": "Screenshot",
        "description": "See the slide canvas as an image, with annotations drawn. Waits until every visible tile has loaded. With region [x0, y0, x1, y1] (level-0 slide pixels) it fits that region, captures it, and puts the view back. The text part gives the slide region shown.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "region": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4},
                "max_size": {"type": "integer", "description": "Longest edge in pixels (default 1024)."}
            }
        },
        "annotations": { "readOnlyHint": true },
    }));
    out.push(json!({
        "name": "wait",
        "title": "Wait for tiles and analysis",
        "description": "Return once every visible tile, the overview and slide images have loaded, and any running cell detection has finished.",
        "inputSchema": { "type": "object", "properties": {} },
        "annotations": { "readOnlyHint": true },
    }));
    out
}

/// How a tool call becomes an automation command.
fn to_cmd(name: &str, args: &Value, commands: &[Value]) -> Result<Cmd, String> {
    match name {
        "screenshot" => {
            let region = args["region"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_f64).collect::<Vec<_>>())
                .filter(|r| r.len() == 4)
                .map(|r| [r[0], r[1], r[2], r[3]]);
            if !args["region"].is_null() && region.is_none() {
                return Err("region must be [x0, y0, x1, y1]".into());
            }
            let max_size = args["max_size"].as_u64().unwrap_or(1024).clamp(64, 4096) as u32;
            Ok(Cmd::Capture { region, max_size })
        }
        "wait" => Ok(Cmd::Wait),
        _ => {
            let id = commands
                .iter()
                .filter_map(|c| c["id"].as_str())
                .find(|id| tool_name(id) == name && !UI_ONLY.contains(id))
                .ok_or_else(|| format!("unknown tool {name}"))?;
            let args = if args.is_null() {
                json!({})
            } else {
                args.clone()
            };
            Ok(Cmd::Run(id.to_owned(), args))
        }
    }
}

/// The `result` of a `tools/call`, from the automation reply line.
fn call_result(name: &str, reply: &str) -> Value {
    let r: Value = serde_json::from_str(reply).unwrap_or(json!({ "ok": false, "error": reply }));
    if r["ok"] != true {
        let msg = r["error"].as_str().unwrap_or("failed").to_owned();
        return json!({ "content": [{ "type": "text", "text": msg }], "isError": true });
    }
    let v = &r["result"];
    if name == "screenshot" {
        let meta = json!({ "region": v["region"], "width": v["width"], "height": v["height"] });
        return json!({
            "content": [
                { "type": "image", "data": v["data"], "mimeType": v["mime_type"] },
                { "type": "text", "text": meta.to_string() },
            ],
        });
    }
    let text = match v {
        Value::Null => "done".to_owned(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let mut out = json!({ "content": [{ "type": "text", "text": text }] });
    if v.is_object() {
        out["structuredContent"] = v.clone();
    }
    out
}

/// Answer one JSON-RPC message. `call` runs an automation command on the
/// UI thread and returns its reply line. Notifications get no answer.
pub fn handle(
    msg: &Value,
    commands: &[Value],
    call: &mut dyn FnMut(Cmd) -> Result<String, String>,
) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let method = msg["method"].as_str().unwrap_or("");
    let params = &msg["params"];
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or(VERSIONS[0]);
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "patina", "title": "Patina", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools(commands) })),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            match to_cmd(name, &params["arguments"], commands) {
                Err(e) => {
                    Ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true }))
                }
                Ok(cmd) => match call(cmd) {
                    Ok(reply) => Ok(call_result(name, &reply)),
                    Err(e) => Err((-32603, e)),
                },
            }
        }
        "resources/list" => Ok(json!({ "resources": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    })
}

/// Serve MCP on stdin and stdout on a background thread. When stdin
/// closes the client has gone, so the viewer quits.
pub fn serve_stdio(
    commands: Vec<Value>,
    mut call: impl FnMut(Cmd) -> Result<String, String> + Send + 'static,
) {
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();
        log::info!("MCP server ready on stdio");
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            let answer = match serde_json::from_str::<Value>(&line) {
                Ok(Value::Array(batch)) => {
                    let out: Vec<Value> = batch
                        .iter()
                        .filter_map(|m| handle(m, &commands, &mut call))
                        .collect();
                    (!out.is_empty()).then_some(Value::Array(out))
                }
                Ok(msg) => handle(&msg, &commands, &mut call),
                Err(e) => Some(json!({
                    "jsonrpc": "2.0", "id": null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                })),
            };
            if let Some(a) = answer
                && writeln!(stdout, "{a}")
                    .and_then(|()| stdout.flush())
                    .is_err()
            {
                break;
            }
        }
        log::info!("MCP client closed stdin; quitting");
        let _ = call(Cmd::Quit);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands() -> Vec<Value> {
        let r = patina_api::Registry::with(&[&crate::Builtins]);
        r.commands()
            .iter()
            .map(patina_api::Command::describe_json)
            .collect()
    }

    #[test]
    fn lists_registry_commands_as_tools() {
        let cmds = commands();
        let list = handle(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            &cmds,
            &mut |_| unreachable!(),
        )
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        for n in [
            "objects_add",
            "objects_get",
            "view_set",
            "edit_undo",
            "state_get",
            "screenshot",
        ] {
            assert!(names.contains(&n), "{n} missing from {names:?}");
        }
        assert!(!names.contains(&"objects_properties"));
        for t in tools {
            let n = t["name"].as_str().unwrap();
            assert!(
                n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && n.len() <= 64,
                "{n}"
            );
            assert_eq!(t["inputSchema"]["type"], "object", "{n}");
            assert!(!t["description"].as_str().unwrap().is_empty(), "{n}");
        }
    }

    #[test]
    fn initialize_negotiates_and_notifications_are_silent() {
        let cmds = commands();
        let init = handle(
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
            &cmds,
            &mut |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(init["result"]["serverInfo"]["name"], "patina");
        assert!(
            handle(
                &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                &cmds,
                &mut |_| unreachable!()
            )
            .is_none()
        );
        let bad = handle(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "nope"}),
            &cmds,
            &mut |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(bad["error"]["code"], -32601);
    }

    #[test]
    fn tool_calls_become_automation_commands() {
        let cmds = commands();
        let mut seen = Vec::new();
        let r = handle(
            &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "objects_add", "arguments": {"rectangle": [0, 0, 5, 5]}}}),
            &cmds,
            &mut |c| {
                seen.push(c);
                Ok(r#"{"ok":true,"result":{"id":"abc"}}"#.into())
            },
        )
        .unwrap();
        assert_eq!(
            seen[0],
            Cmd::Run("objects.add".into(), json!({"rectangle": [0, 0, 5, 5]}))
        );
        assert_eq!(r["result"]["structuredContent"]["id"], "abc");

        let r = handle(
            &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "screenshot", "arguments": {"region": [0, 0, 100, 100]}}}),
            &cmds,
            &mut |c| {
                assert!(matches!(c, Cmd::Capture { region: Some(_), .. }));
                Ok(r#"{"ok":true,"result":{"mime_type":"image/png","data":"AAAA","width":1,"height":1,"region":[0,0,1,1]}}"#.into())
            },
        )
        .unwrap();
        assert_eq!(r["result"]["content"][0]["type"], "image");

        let r = handle(
            &json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "edit_undo", "arguments": {}}}),
            &cmds,
            &mut |_| Ok(r#"{"ok":false,"error":"no slide open"}"#.into()),
        )
        .unwrap();
        assert_eq!(r["result"]["isError"], true);
    }
}
