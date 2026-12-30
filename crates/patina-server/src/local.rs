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

/// The file in a profile's server folder that holds its port.
pub const PORT_FILE: &str = "port";

/// Ports a second profile's server may take (7273 is `patina --mcp-http`).
const PROFILE_PORTS: std::ops::RangeInclusive<u16> = 7274..=7299;

/// Patina's usual settings folder on this platform, ignoring
/// `PATINA_CONFIG_DIR`.
pub fn platform_config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Patina"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/Patina"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|c| c.join("patina"))
    }
}

/// The local server's address for the server folder `data`: 7272 for the
/// usual settings folder, and for another profile (`PATINA_CONFIG_DIR`)
/// a port of its own, picked once from 7274-7299 and kept in `data/port`,
/// so both can run at once and `claude mcp add` lines stay valid.
pub fn addr_for(data: &Path) -> SocketAddr {
    let at = |port: u16| SocketAddr::from(([127, 0, 0, 1], port));
    if let Some(port) = std::fs::read_to_string(data.join(PORT_FILE))
        .ok()
        .and_then(|t| t.trim().parse::<u16>().ok())
        .filter(|p| *p != 0)
    {
        return at(port);
    }
    if platform_config_dir().is_some_and(|d| d.join("server") == data) {
        return ADDR.into();
    }
    for port in PROFILE_PORTS {
        // Free now, and not another profile's (whose server may be down).
        if std::net::TcpListener::bind(at(port)).is_ok() && !port_taken(data, port) {
            let _ = std::fs::create_dir_all(data);
            if std::fs::write(data.join(PORT_FILE), format!("{port}\n")).is_ok() {
                return at(port);
            }
        }
    }
    ADDR.into()
}

/// Whether another profile next to `data` (a sibling settings folder's
/// `server/port`) already claims `port`. Profiles are usually kept side
/// by side, such as `~/Patina-open` and `~/Patina-teaching`.
fn port_taken(data: &Path, port: u16) -> bool {
    let Some(profiles) = data.parent().and_then(Path::parent) else {
        return false;
    };
    let Ok(dirs) = std::fs::read_dir(profiles) else {
        return false;
    };
    dirs.flatten().any(|d| {
        let other = d.path().join("server");
        other != data
            && std::fs::read_to_string(other.join(PORT_FILE))
                .is_ok_and(|t| t.trim().parse::<u16>().ok() == Some(port))
    })
}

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
    start_background_locked(exe, data, addr, args, wait).map(|_| ())
}

fn start_background_locked(
    exe: &Path,
    data: &Path,
    addr: SocketAddr,
    args: &[String],
    wait: Duration,
) -> Result<bool, String> {
    std::fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
    // Hold an exclusive lock on the data folder while starting so two
    // starts at once never spawn a second server that could still be
    // starting up (and bind the port later) after the first one is stopped.
    let lock_path = data.join("start.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("{}: {e}", lock_path.display()))?;
    lock.lock()
        .map_err(|e| format!("{}: {e}", lock_path.display()))?;
    match probe(data, addr) {
        Probe::Running => return Ok(false),
        Probe::Other(m) => return Err(m),
        Probe::Nothing => {}
    }
    let log_path = data.join(LOG);
    let start = || {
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
        cmd.spawn()
            .map_err(|e| format!("could not start {}: {e}", exe.display()))
    };
    let mut child = start()?;
    let deadline = Instant::now() + wait;
    let mut ended = None;
    let mut free_since = None;
    loop {
        match probe(data, addr) {
            Probe::Running => return Ok(true),
            Probe::Other(m) => return Err(m),
            Probe::Nothing => {}
        }
        if ended.is_none() {
            ended = child.try_wait().ok().flatten();
        }
        // Lost a race to another start? Then that one has the port, and
        // answers in a moment.
        if ended.is_none() || in_use(addr) {
            free_since = None;
        } else {
            free_since.get_or_insert_with(Instant::now);
        }
        // The port was taken and nobody has it now. The other start is about
        // to listen, or a server was still stopping: then this one can start.
        let waits = free_since.is_none() || port_was_taken(&log_path);
        if waits
            && free_since.is_some_and(|t| t.elapsed() > Duration::from_secs(1))
            && Instant::now() < deadline
        {
            child = start()?;
            (ended, free_since) = (None, None);
        }
        if let Some(status) = ended
            && (!waits || Instant::now() > deadline)
        {
            // It may have come and answered since the look above.
            if probe(data, addr) == Probe::Running {
                return Ok(true);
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

/// Whether the server that wrote `log` ended because its port was taken: the
/// number of that error on Linux, macOS and Windows.
fn port_was_taken(log: &Path) -> bool {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    [98, 48, 10048]
        .iter()
        .any(|n| text.contains(&format!("(os error {n})")))
}

/// Whether a program listens at `addr`, answering or not.
fn in_use(addr: SocketAddr) -> bool {
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok()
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
            start_background_locked(exe, data, addr, &args, Duration::from_secs(10))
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

/// Set on a server started by [`start_background`]: it calls [`own_session`]
/// first thing.
pub const DETACHED_ENV: &str = "PATINA_SERVE_DETACHED";

/// Run apart from this process: a terminal's Ctrl-C, the app quitting, or
/// the terminal that started the app closing, does not stop the server.
/// On unix the child starts its own session ([`own_session`]), which also
/// takes it out of this process group; a new process group alone would
/// leave it in the terminal's session.
pub(crate) fn detach(cmd: &mut Command) {
    #[cfg(unix)]
    cmd.env(DETACHED_ENV, "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

/// In a server started by [`start_background`], leave the starting
/// terminal's session (`setsid`), so closing that terminal can't stop it.
pub fn own_session() {
    #[cfg(unix)]
    if std::env::var_os(DETACHED_ENV).is_some()
        && let Err(e) = rustix::process::setsid()
    {
        eprintln!("could not leave the starting terminal's session: {e}");
    }
}
