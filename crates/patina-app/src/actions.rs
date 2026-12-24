//! The action log: every command that changed something, who ran it, with
//! what arguments and what came of it. Agents read it to see what a person
//! did, and people read it to see what an agent did.

use std::collections::VecDeque;

use patina_api::{CommandResult, Value, json};

/// Entries kept; older ones drop off.
const LOG_LIMIT: usize = 1000;

/// Who ran a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A person: menus, shortcuts, toolbar and canvas tools.
    User,
    /// An `--automation` script.
    Script,
    /// An agent over MCP or the automation socket.
    Agent,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::User => "user",
            Source::Script => "script",
            Source::Agent => "agent",
        }
    }
}

#[derive(Debug, Default)]
pub struct ActionLog {
    entries: VecDeque<Value>,
    seq: u64,
}

impl ActionLog {
    pub fn push(
        &mut self,
        source: Source,
        command: &str,
        args: &Value,
        result: &CommandResult,
        time: Option<String>,
    ) {
        self.seq += 1;
        let mut e = json!({
            "seq": self.seq,
            "time": time,
            "source": source.name(),
            "command": command,
        });
        if args.as_object().is_some_and(|o| !o.is_empty()) {
            e["args"] = args.clone();
        }
        match result {
            Ok(Value::Null) => {}
            Ok(v) => e["result"] = v.clone(),
            Err(err) => e["error"] = err.clone().into(),
        }
        self.entries.push_back(e);
        if self.entries.len() > LOG_LIMIT {
            self.entries.pop_front();
        }
    }

    pub fn to_json(&self) -> Value {
        Value::Array(self.entries.iter().cloned().collect())
    }
}

/// The current UTC time as RFC 3339, without a date library.
pub fn now_rfc3339() -> Option<String> {
    patina_core::time::now_rfc3339()
}

/// A seed for annotation ids that differs between sessions.
pub fn id_seed() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        t ^ u64::from(std::process::id()).rotate_left(32)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut b = [0; 8];
        let random = web_sys::window()
            .and_then(|w| w.crypto().ok())
            .and_then(|c| c.get_random_values_with_u8_array(&mut b).ok());
        match random {
            Some(_) => u64::from_le_bytes(b),
            None => {
                js_sys::Math::random().to_bits() ^ js_sys::Date::now().to_bits().rotate_left(32)
            }
        }
    }
}

/// The name new annotations record as their author when a person draws.
pub fn user_name() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "user".into())
    }
    #[cfg(target_arch = "wasm32")]
    {
        "user".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_records_source_args_and_errors() {
        let mut log = ActionLog::default();
        log.push(
            Source::Agent,
            "objects.add",
            &json!({"rectangle": [0, 0, 1, 1]}),
            &Ok(json!({"id": "x"})),
            None,
        );
        log.push(
            Source::User,
            "edit.undo",
            &json!({}),
            &Err("nothing".into()),
            None,
        );
        let v = log.to_json();
        assert_eq!(v[0]["source"], "agent");
        assert_eq!(v[0]["result"]["id"], "x");
        assert!(v[1].get("args").is_none());
        assert_eq!(v[1]["error"], "nothing");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn time_is_rfc3339() {
        let t = now_rfc3339().unwrap();
        assert_eq!(t.len(), 20);
        assert!(t.ends_with('Z') && t.starts_with("20"));
    }
}
