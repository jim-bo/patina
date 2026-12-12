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
#[cfg(not(target_arch = "wasm32"))]
pub fn now_rfc3339() -> Option<String> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Some(format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    ))
}

#[cfg(target_arch = "wasm32")]
pub fn now_rfc3339() -> Option<String> {
    None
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
        0x9e37_79b9_7f4a_7c15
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
