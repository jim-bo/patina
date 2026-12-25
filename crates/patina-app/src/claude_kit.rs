//! `patina claude-code`: the Claude Code kit for agent notes (Phase 15, N4;
//! see `docs/claude-code.md`).
//!
//! - `install` writes the skills (how to read a slide with Patina, and the
//!   wording of pathology and of radiology) into a Claude Code settings
//!   folder, and with `--mirror` adds the mirror hook.
//! - `hook` is the mirror hook itself: Claude Code runs it after each
//!   Patina tool call and when a turn ends. It posts what Claude wrote in
//!   the chat since the last time as narration in the open window's Notes
//!   panel, so the person watching Patina reads along.
//! - `uninstall` takes both out again.
//!
//! The mirror hook is opt-in and never runs for the usual settings folder,
//! the profile kept for slides with PHI: chat text would go into notes.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The skills, as installed: the folder name under `<claude dir>/skills/`
/// and the text. The two language guides are also what a session working on
/// this repository loads (`.claude/skills`).
pub const SKILLS: [(&str, &str); 3] = [
    (
        "patina-slide-reading",
        include_str!("../claude-code/SKILL.md"),
    ),
    (
        "patina-pathology-language",
        include_str!("../claude-code/patina-pathology-language/SKILL.md"),
    ),
    (
        "patina-radiology-language",
        include_str!("../claude-code/patina-radiology-language/SKILL.md"),
    ),
];
/// What marks our hook in settings.json.
const HOOK_MARK: &str = "claude-code hook";
/// The tools whose calls the hook follows: both of Patina's MCP servers.
const MATCHER: &str = "mcp__patina-server__.*|mcp__patina-desktop__.*";
/// The most text one narration note takes (notes take 4 KB).
const MAX_NOTE: usize = 3800;

const USAGE: &str = "Usage: patina claude-code install [--claude-dir DIR] [--mirror]
       patina claude-code uninstall [--claude-dir DIR]
       patina claude-code hook        (run by Claude Code; reads its hook input on stdin)

  install      write Patina's skills into DIR/skills: how to read a slide, and the
               wording of pathology and radiology
  --mirror     also add the mirror hook to DIR/settings.json: what Claude writes
               while using Patina shows as narration in the window's Notes panel.
               Not for the usual settings folder (the PHI profile): set
               PATINA_CONFIG_DIR to an open profile first
  --claude-dir Claude Code's settings folder (default $CLAUDE_CONFIG_DIR or ~/.claude)
  uninstall    remove the skills and the hook";

pub fn main(args: Vec<String>) -> i32 {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return 0;
    }
    let mut claude_dir = None;
    let mut mirror = false;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--claude-dir" => match it.next() {
                Some(d) => claude_dir = Some(PathBuf::from(d)),
                None => return usage("--claude-dir needs a folder"),
            },
            "--mirror" => mirror = true,
            other => return usage(&format!("unknown option {other}")),
        }
    }
    let claude_dir = claude_dir.or_else(default_claude_dir);
    match args.first().map(String::as_str) {
        Some("hook") => {
            let mut input = String::new();
            let _ = std::io::stdin().read_to_string(&mut input);
            // A hook never gets in Claude's way: problems go to stderr, and
            // the exit code is always 0.
            if let Err(e) = hook(&input) {
                eprintln!("patina mirror hook: {e}");
            }
            0
        }
        Some("install") => {
            let Some(dir) = claude_dir else {
                return usage("no Claude Code settings folder: pass --claude-dir");
            };
            let config = crate::default_config_dir();
            match install(&dir, mirror, config.as_deref(), &exe()) {
                Ok(lines) => {
                    for l in lines {
                        println!("{l}");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        Some("uninstall") => {
            let Some(dir) = claude_dir else {
                return usage("no Claude Code settings folder: pass --claude-dir");
            };
            match uninstall(&dir) {
                Ok(lines) => {
                    for l in lines {
                        println!("{l}");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        _ => usage("say install, uninstall or hook"),
    }
}

fn usage(why: &str) -> i32 {
    eprintln!("{why}\n\n{USAGE}");
    2
}

fn exe() -> String {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "patina".into())
}

/// `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub fn default_claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")))
}

/// The usual settings folder is the profile kept for slides with PHI;
/// other profiles are set with `PATINA_CONFIG_DIR`.
pub fn is_phi_profile(config: &Path) -> bool {
    patina_server::local::platform_config_dir().is_some_and(|d| same_dir(&d, config))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Write the skills and, with `mirror`, the hook. Returns what it did.
pub fn install(
    claude_dir: &Path,
    mirror: bool,
    config: Option<&Path>,
    exe: &str,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    if mirror {
        let config = config.ok_or("no Patina settings folder")?;
        if is_phi_profile(config) {
            return Err(format!(
                "The mirror hook is off for {}, the profile for slides with PHI: what Claude writes in the chat would go into notes. Run this with PATINA_CONFIG_DIR set to an open profile, such as PATINA_CONFIG_DIR=$HOME/Patina-open.",
                config.display()
            ));
        }
    }
    for (name, text) in SKILLS {
        let skill_dir = claude_dir.join("skills").join(name);
        std::fs::create_dir_all(&skill_dir).map_err(|e| format!("{}: {e}", skill_dir.display()))?;
        let file = skill_dir.join("SKILL.md");
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
        out.push(format!("Skill written to {}", file.display()));
    }
    if mirror {
        let config = config.expect("checked above");
        let settings = claude_dir.join("settings.json");
        let mut v = read_settings(&settings)?;
        let command = format!(
            "PATINA_CONFIG_DIR={} {} {HOOK_MARK}",
            shell_quote(&config.to_string_lossy()),
            shell_quote(exe)
        );
        remove_hooks(&mut v);
        let handler =
            json!({ "type": "command", "command": command, "async": true, "timeout": 15 });
        let hooks = v
            .as_object_mut()
            .ok_or("settings.json is not a JSON object")?
            .entry("hooks")
            .or_insert_with(|| json!({}));
        let hooks = hooks
            .as_object_mut()
            .ok_or("settings.json: hooks is not an object")?;
        for (event, group) in [
            (
                "PostToolUse",
                json!({ "matcher": MATCHER, "hooks": [handler.clone()] }),
            ),
            ("Stop", json!({ "hooks": [handler.clone()] })),
        ] {
            let list = hooks.entry(event).or_insert_with(|| json!([]));
            list.as_array_mut()
                .ok_or_else(|| format!("settings.json: hooks.{event} is not a list"))?
                .push(group);
        }
        write_settings(&settings, &v)?;
        out.push(format!(
            "Mirror hook added to {} for the Patina profile {}",
            settings.display(),
            config.display()
        ));
    }
    Ok(out)
}

/// Take the skills and the hook out again.
pub fn uninstall(claude_dir: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (name, _) in SKILLS {
        let skill_dir = claude_dir.join("skills").join(name);
        if skill_dir.is_dir() {
            std::fs::remove_dir_all(&skill_dir)
                .map_err(|e| format!("{}: {e}", skill_dir.display()))?;
            out.push(format!("Removed {}", skill_dir.display()));
        }
    }
    let settings = claude_dir.join("settings.json");
    if settings.is_file() {
        let mut v = read_settings(&settings)?;
        if remove_hooks(&mut v) {
            write_settings(&settings, &v)?;
            out.push(format!(
                "Removed the mirror hook from {}",
                settings.display()
            ));
        }
    }
    if out.is_empty() {
        out.push("Nothing to remove".into());
    }
    Ok(out)
}

fn read_settings(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(t) if t.trim().is_empty() => Ok(json!({})),
        Ok(t) => serde_json::from_str(&t).map_err(|e| {
            format!(
                "{} is not valid JSON ({e}); not changing it",
                path.display()
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Write settings.json, keeping the old one as settings.json.bak.
fn write_settings(path: &Path, v: &Value) -> Result<(), String> {
    if path.is_file() {
        let bak = path.with_extension("json.bak");
        std::fs::copy(path, &bak).map_err(|e| format!("{}: {e}", bak.display()))?;
    }
    let text = serde_json::to_string_pretty(v).expect("json") + "\n";
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Drop our hook handlers (and groups left empty). True when any went.
fn remove_hooks(v: &mut Value) -> bool {
    let mut removed = false;
    let Some(hooks) = v.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    for list in hooks.values_mut() {
        let Some(groups) = list.as_array_mut() else {
            continue;
        };
        for g in groups.iter_mut() {
            if let Some(hs) = g.get_mut("hooks").and_then(Value::as_array_mut) {
                let before = hs.len();
                hs.retain(|h| !h["command"].as_str().is_some_and(|c| c.contains(HOOK_MARK)));
                removed |= hs.len() != before;
            }
        }
        groups.retain(|g| g["hooks"].as_array().is_none_or(|h| !h.is_empty()));
    }
    hooks.retain(|_, l| l.as_array().is_none_or(|a| !a.is_empty()));
    removed
}

fn shell_quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+:=@".contains(c))
    {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

// ---- the hook ----

/// Where the hook posts: a server's /mcp. A trait so tests can stand in
/// for it.
pub trait Mcp {
    /// Call one /mcp tool; its result as JSON.
    fn call(&self, tool: &str, args: Value) -> Result<Value, String>;
}

/// A Patina server's /mcp.
pub struct Live {
    pub url: String,
    pub token: String,
}

impl Live {
    /// The local server of the Patina profile `config`, as the desktop
    /// app starts it.
    pub fn for_profile(config: &Path) -> Result<Self, String> {
        let data = config.join("server");
        let token = std::fs::read_to_string(data.join(patina_server::local::MCP_TOKEN))
            .map_err(|e| format!("no MCP token for this profile's server ({e})"))?;
        Ok(Self {
            url: format!("http://{}", patina_server::local::addr_for(&data)),
            token: token.trim().to_owned(),
        })
    }
}

impl Mcp for Live {
    fn call(&self, tool: &str, args: Value) -> Result<Value, String> {
        let agent = patina_remote::http::Agent::new(&patina_remote::ConnectOptions::default())
            .map_err(|e| e.to_string())?;
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}});
        let r = agent
            .call(
                "POST",
                &format!("{}/mcp", self.url.trim_end_matches('/')),
                Some(&self.token),
                Some(body.to_string().as_bytes()),
                "application/json",
            )
            .map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_slice(&r.body).map_err(|e| e.to_string())?;
        if let Some(e) = v.get("error") {
            return Err(e["message"].as_str().unwrap_or("MCP error").to_owned());
        }
        let result = &v["result"];
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        if result["isError"] == true {
            return Err(text.to_owned());
        }
        if let Some(s) = result.get("structuredContent") {
            return Ok(s.clone());
        }
        Ok(serde_json::from_str(text).unwrap_or(Value::String(text.into())))
    }
}

/// Run the mirror hook on Claude Code's hook input, for the Patina
/// profile in `PATINA_CONFIG_DIR`.
pub fn hook(input: &str) -> Result<(), String> {
    let Some(config) = crate::default_config_dir() else {
        return Ok(());
    };
    if is_phi_profile(&config) {
        return Ok(());
    }
    let live = Live::for_profile(&config)?;
    hook_for(input, &config, &live)
}

/// The hook for the Patina profile `config`.
pub fn hook_for(input: &str, config: &Path, mcp: &dyn Mcp) -> Result<(), String> {
    if is_phi_profile(config) {
        // Off for the PHI profile, even if someone added it by hand.
        return Ok(());
    }
    let h: Value = serde_json::from_str(input).map_err(|e| format!("hook input: {e}"))?;
    let session = h["session_id"].as_str().unwrap_or("default");
    let state_file = config
        .join("server")
        .join("mirror")
        .join(format!("{}.json", safe_name(session)));
    let mut state: Value = std::fs::read_to_string(&state_file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    let (text, last) = match h["transcript_path"].as_str() {
        Some(t) => new_text(Path::new(t), state["last"].as_str())?,
        None => (Vec::new(), None),
    };
    let mut text = text;
    // A turn's last words, when the transcript has not caught up yet.
    if h["hook_event_name"] == "Stop"
        && text.is_empty()
        && let Some(t) = h["last_assistant_message"].as_str()
        && state["last_stop"].as_str() != Some(t)
    {
        text.push(t.to_owned());
        state["last_stop"] = json!(t);
    }
    if let Some(l) = last {
        state["last"] = json!(l);
    }
    let _ = std::fs::create_dir_all(state_file.parent().expect("parent"));
    let _ = std::fs::write(&state_file, state.to_string());
    let text = text.join("\n\n");
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    post(mcp, text)
}

fn safe_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect()
}

/// The assistant's text in the transcript after the line `after` (its
/// uuid), and the uuid of the last line read.
pub fn new_text(
    transcript: &Path,
    after: Option<&str>,
) -> Result<(Vec<String>, Option<String>), String> {
    let t = std::fs::read_to_string(transcript)
        .map_err(|e| format!("{}: {e}", transcript.display()))?;
    let lines: Vec<Value> = t
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let start = match after {
        Some(u) => lines
            .iter()
            .position(|l| l["uuid"].as_str() == Some(u))
            .map_or(0, |i| i + 1),
        // First run in this session: only from the last person's message
        // on, not the whole conversation.
        None => lines
            .iter()
            .rposition(|l| l["type"] == "user" && l["message"]["content"].is_string())
            .unwrap_or(0),
    };
    let mut text = Vec::new();
    for l in &lines[start.min(lines.len())..] {
        if l["type"] != "assistant" {
            continue;
        }
        let content = &l["message"]["content"];
        let parts: Vec<&str> = match content {
            Value::String(s) => vec![s.as_str()],
            Value::Array(a) => a
                .iter()
                .filter(|c| c["type"] == "text")
                .filter_map(|c| c["text"].as_str())
                .collect(),
            _ => Vec::new(),
        };
        for p in parts {
            if !p.trim().is_empty() {
                text.push(p.trim().to_owned());
            }
        }
    }
    let last = lines
        .iter()
        .rev()
        .find_map(|l| l["uuid"].as_str())
        .map(str::to_owned);
    Ok((text, last))
}

/// Post `text` as narration into the agent's live session in the one
/// open window, if there is one.
fn post(mcp: &dyn Mcp, text: &str) -> Result<(), String> {
    let viewers = mcp.call("list_viewers", json!({}))?;
    let list = viewers
        .get("viewers")
        .or(Some(&viewers))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // Only with exactly one window: otherwise which one is the agent's?
    let [viewer] = list.as_slice() else {
        return Ok(());
    };
    let id = viewer["id"].clone();
    let notes = mcp.call(
        "viewer_call",
        json!({ "viewer": id, "tool": "notes_list", "arguments": { "kind": "narration", "limit": 1 } }),
    )?;
    let notes = notes.get("result").cloned().unwrap_or(notes);
    // Only into a live agent session: the hook never starts one.
    let Some(session) = notes["sessions"].as_array().and_then(|s| {
        s.iter()
            .rev()
            .find(|s| s["status"] == "live" && s["source"] != "person")
            .and_then(|s| s["id"].as_str())
            .map(str::to_owned)
    }) else {
        return Ok(());
    };
    let text = clip(text, MAX_NOTE);
    mcp.call(
        "viewer_call",
        json!({ "viewer": id, "tool": "notes_post", "arguments": { "kind": "narration", "text": text, "session": session } }),
    )?;
    Ok(())
}

fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn install_adds_the_skill_and_hook_and_uninstall_takes_them_out() {
        let claude = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        // Someone's own settings stay.
        std::fs::write(
            claude.path().join("settings.json"),
            r#"{"model": "x", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "say done"}]}]}}"#,
        )
        .unwrap();
        install(
            claude.path(),
            true,
            Some(config.path()),
            "/opt/My Apps/patina",
        )
        .unwrap();
        // Twice is the same as once.
        install(
            claude.path(),
            true,
            Some(config.path()),
            "/opt/My Apps/patina",
        )
        .unwrap();
        for (name, _) in SKILLS {
            let file = claude.path().join("skills").join(name).join("SKILL.md");
            let skill = std::fs::read_to_string(file).unwrap();
            assert!(
                skill.starts_with(&format!("---\nname: {name}\ndescription: ")),
                "{name}"
            );
        }
        let v: Value = serde_json::from_str(
            &std::fs::read_to_string(claude.path().join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(v["model"], "x");
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2, "{v}");
        let ours = &v["hooks"]["PostToolUse"][0];
        assert_eq!(ours["matcher"], MATCHER);
        let cmd = ours["hooks"][0]["command"].as_str().unwrap();
        assert!(
            cmd.contains("'/opt/My Apps/patina' claude-code hook"),
            "{cmd}"
        );
        assert!(cmd.starts_with("PATINA_CONFIG_DIR="), "{cmd}");
        assert_eq!(ours["hooks"][0]["async"], true);
        assert!(claude.path().join("settings.json.bak").is_file());
        uninstall(claude.path()).unwrap();
        let v: Value = serde_json::from_str(
            &std::fs::read_to_string(claude.path().join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            v["hooks"]["Stop"][0]["hooks"][0]["command"], "say done",
            "{v}"
        );
        assert!(v["hooks"].get("PostToolUse").is_none(), "{v}");
        for (name, _) in SKILLS {
            assert!(!claude.path().join("skills").join(name).exists(), "{name}");
        }
    }

    #[test]
    fn the_mirror_hook_is_never_installed_for_the_phi_profile() {
        let Some(phi) = patina_server::local::platform_config_dir() else {
            return;
        };
        let claude = tempfile::tempdir().unwrap();
        let e = install(claude.path(), true, Some(&phi), "patina").unwrap_err();
        assert!(e.contains("PHI"), "{e}");
        assert!(!claude.path().join("settings.json").exists());
        // The skill alone is fine anywhere.
        install(claude.path(), false, Some(&phi), "patina").unwrap();
        // And the hook does nothing there even if added by hand.
        let calls = Fake::default();
        hook_for(
            r#"{"session_id": "s", "hook_event_name": "Stop", "last_assistant_message": "hello"}"#,
            &phi,
            &calls,
        )
        .unwrap();
        assert!(calls.calls.lock().unwrap().is_empty());
    }

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<(String, Value)>>,
        sessions: Value,
    }

    impl Mcp for Fake {
        fn call(&self, tool: &str, args: Value) -> Result<Value, String> {
            self.calls.lock().unwrap().push((tool.into(), args.clone()));
            Ok(match (tool, args["tool"].as_str()) {
                ("list_viewers", _) => json!([{"id": "v1"}]),
                ("viewer_call", Some("notes_list")) => {
                    json!({"sessions": self.sessions.clone(), "notes": []})
                }
                _ => json!({"id": "n9"}),
            })
        }
    }

    #[test]
    fn the_hook_posts_new_chat_text_into_the_live_session_once() {
        let config = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("t.jsonl");
        let lines = [
            json!({"type": "user", "uuid": "u0", "message": {"role": "user", "content": "earlier question"}}),
            json!({"type": "assistant", "uuid": "a0", "message": {"content": [{"type": "text", "text": "old answer"}]}}),
            json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": "read this node"}}),
            json!({"type": "assistant", "uuid": "a1", "message": {"content": [{"type": "text", "text": "Looking at the sinuses first."}, {"type": "tool_use", "name": "x"}]}}),
            json!({"type": "user", "uuid": "r1", "message": {"content": [{"type": "tool_result", "content": "ok"}]}}),
        ];
        let write = |lines: &[Value]| {
            std::fs::write(
                &transcript,
                lines
                    .iter()
                    .map(|l| l.to_string() + "\n")
                    .collect::<String>(),
            )
            .unwrap()
        };
        write(&lines);
        let input = json!({"session_id": "abc", "transcript_path": transcript, "hook_event_name": "PostToolUse", "tool_name": "mcp__patina-server__viewer_call"}).to_string();
        let fake = Fake {
            sessions: json!([{"id": "s1", "status": "live", "source": "mcp"}]),
            ..Default::default()
        };
        hook_for(&input, config.path(), &fake).unwrap();
        {
            let calls = fake.calls.lock().unwrap();
            let posted = &calls.last().unwrap().1;
            assert_eq!(posted["tool"], "notes_post");
            assert_eq!(posted["arguments"]["text"], "Looking at the sinuses first.");
            assert_eq!(posted["arguments"]["kind"], "narration");
            assert_eq!(posted["arguments"]["session"], "s1");
        }
        // Nothing new: nothing posted.
        fake.calls.lock().unwrap().clear();
        hook_for(&input, config.path(), &fake).unwrap();
        assert!(fake.calls.lock().unwrap().is_empty());
        // New text later is posted once.
        let mut more = lines.to_vec();
        more.push(json!({"type": "assistant", "uuid": "a2", "message": {"content": [{"type": "text", "text": "Two foci found."}]}}));
        write(&more);
        hook_for(&input, config.path(), &fake).unwrap();
        let calls = fake.calls.lock().unwrap().clone();
        assert_eq!(
            calls.last().unwrap().1["arguments"]["text"],
            "Two foci found."
        );
        // No live agent session: the hook does not start one.
        let idle = Fake {
            sessions: json!([{"id": "s1", "status": "done", "source": "mcp"}]),
            ..Default::default()
        };
        more.push(json!({"type": "assistant", "uuid": "a3", "message": {"content": [{"type": "text", "text": "Done."}]}}));
        write(&more);
        hook_for(&input, config.path(), &idle).unwrap();
        assert!(
            idle.calls
                .lock()
                .unwrap()
                .iter()
                .all(|(_, a)| a["tool"] != "notes_post")
        );
    }
}
