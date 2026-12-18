//! The `patina serve` server on this computer, seen from outside it: is one
//! running, start one in the background, stop it, and the line that adds
//! it to Claude Code.
//!
//! The desktop app uses this when it starts: if no server answers on
//! 127.0.0.1:7272 it starts `patina serve` as its own process, which keeps
//! running after the app quits, so agents have one MCP (`patina-server`)
//! for data and for the open windows. `patina serve --background` and
//! `--stop` do the same from a terminal.
//!
//! A server counts as ours when it accepts the token in `local-token` in
//! the data folder. Anything else on the port is left alone.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Where `patina serve` listens unless told otherwise.
pub const ADDR: ([u8; 4], u16) = ([127, 0, 0, 1], 7272);

/// The file in the data folder that holds the agents' token.
pub const MCP_TOKEN: &str = "mcp-token";

/// The file in the data folder that the background server writes to.
pub const LOG: &str = "serve.log";

/// What answers at the local server's address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// Our server: it accepts the data folder's token.
    Running,
    /// Nothing is listening.
    Nothing,
    /// Something else holds the port, or a server that refuses our token.
    Other(String),
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into()
}

fn token(data: &Path) -> String {
    std::fs::read_to_string(data.join("local-token"))
        .map(|t| t.trim().to_owned())
        .unwrap_or_default()
}

/// Who answers at `addr`, judged by the token in `data`.
pub fn probe(data: &Path, addr: SocketAddr) -> Probe {
    let reply = agent(Duration::from_millis(1500))
        .get(format!("http://{addr}/api/v1/me"))
        .header("authorization", format!("Bearer {}", token(data)))
        .call();
    match reply {
        Err(_) => Probe::Nothing,
        Ok(r) if r.status().is_success() => Probe::Running,
        Ok(r) if r.status() == 401 => Probe::Other(format!(
            "Another Patina server is running on {addr}, with a different data folder."
        )),
        Ok(r) => Probe::Other(format!(
            "Another program is using {addr} ({}), so Patina could not start its server there.",
            r.status()
        )),
    }
}

/// Start `exe serve ARGS` as its own process (no terminal; output in
/// `serve.log` in `data`), and wait up to `wait` for it to answer. `exe`
/// is the `patina` program. Ok when our server answers, whoever started
/// it: two apps starting at once end with one server.
pub fn start_background(
    exe: &Path,
    data: &Path,
    addr: SocketAddr,
    args: &[String],
    wait: Duration,
) -> Result<(), String> {
    std::fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
    let log_path = data.join(LOG);
    let log =
        std::fs::File::create(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
    let err = log
        .try_clone()
        .map_err(|e| format!("{}: {e}", log_path.display()))?;
    let mut cmd = Command::new(exe);
    cmd.arg("serve")
        .args(args)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err);
    detach(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", exe.display()))?;
    let deadline = Instant::now() + wait;
    loop {
        match probe(data, addr) {
            Probe::Running => return Ok(()),
            Probe::Other(m) => return Err(m),
            Probe::Nothing => {}
        }
        if let Ok(Some(status)) = child.try_wait() {
            // Lost a race to another start? Then that one answers now.
            std::thread::sleep(Duration::from_millis(300));
            if probe(data, addr) == Probe::Running {
                return Ok(());
            }
            return Err(format!(
                "Patina's server stopped as it started ({status}). {}",
                last_lines(&log_path)
            ));
        }
        if Instant::now() > deadline {
            return Err(format!(
                "Patina's server did not answer within {} s. {}",
                wait.as_secs(),
                last_lines(&log_path)
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Our server at `addr`, started with `exe` if nothing answers there.
/// Returns whether it was started now.
pub fn ensure_running(exe: &Path, data: &Path, addr: SocketAddr) -> Result<bool, String> {
    match probe(data, addr) {
        Probe::Running => Ok(false),
        Probe::Other(m) => Err(m),
        Probe::Nothing => {
            let args = [
                "--data".to_owned(),
                data.display().to_string(),
                "--addr".to_owned(),
                addr.to_string(),
            ];
            start_background(exe, data, addr, &args, Duration::from_secs(10)).map(|()| true)
        }
    }
}

/// Ask our server at `addr` to stop, and wait for it to go. Ok(false)
/// when none was running.
pub fn stop(data: &Path, addr: SocketAddr) -> Result<bool, String> {
    match probe(data, addr) {
        Probe::Nothing => return Ok(false),
        Probe::Other(m) => return Err(m),
        Probe::Running => {}
    }
    let reply = agent(Duration::from_secs(5))
        .post(format!("http://{addr}/api/v1/server/stop"))
        .header("authorization", format!("Bearer {}", token(data)))
        .send_empty()
        .map_err(|e| format!("{addr}: {e}"))?;
    if !reply.status().is_success() {
        return Err(format!("{addr} did not stop ({})", reply.status()));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if probe(data, addr) == Probe::Nothing {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("{addr} is still answering after 10 s"))
}

/// The command that adds this server to Claude Code as `patina-server`.
/// It reads the token file when run, so the token never shows on screen.
pub fn mcp_command(data: &Path, addr: SocketAddr) -> String {
    let file: PathBuf = data.join(MCP_TOKEN);
    format!(
        "claude mcp add --transport http patina-server http://{addr}/mcp --header \"Authorization: Bearer $(cat '{}')\"",
        file.display()
    )
}

fn last_lines(log: &Path) -> String {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().rev().take(5).collect();
    if lines.is_empty() {
        return format!("Its log is {}.", log.display());
    }
    let mut lines = lines;
    lines.reverse();
    format!("From {}: {}", log.display(), lines.join(" / "))
}

/// Set on a server started by [`start_background`]: it calls [`detach_self`]
/// as it starts.
const DETACH_ENV: &str = "PATINA_SERVE_DETACH";

/// Run apart from this process: a terminal's Ctrl-C, the terminal closing,
/// or the app quitting does not stop the server. On Unix the server leaves
/// this process's session itself ([`detach_self`]): a process group of its
/// own is not enough, as it keeps the terminal, and closing that terminal
/// stopped it.
fn detach(cmd: &mut Command) {
    #[cfg(unix)]
    {
        cmd.env(DETACH_ENV, "1");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

/// Called first by `patina serve`: when [`start_background`] started it,
/// start a session of its own, with no terminal, so that no terminal's
/// hangup, and nothing that stops the starter's session, reaches it.
/// (`setsid` in the child rather than before `exec`, which needs `unsafe`.)
pub fn detach_self() {
    #[cfg(unix)]
    {
        if std::env::var_os(DETACH_ENV).is_none() {
            return;
        }
        match rustix::process::setsid() {
            Ok(_) => log::info!("running in a session of its own, apart from any terminal"),
            Err(e) => log::warn!("could not leave the starter's session: {e}"),
        }
    }
}
