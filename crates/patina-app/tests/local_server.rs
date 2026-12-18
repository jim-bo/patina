//! The desktop app starting `patina serve` on its own: the real `patina`
//! program in the background, with a temporary data folder and port.

use std::net::SocketAddr;
use std::path::Path;

use patina_server::local::{self, Probe};

fn free_addr() -> SocketAddr {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

#[test]
fn starts_once_outlives_its_starter_and_stops() {
    let exe = Path::new(env!("CARGO_BIN_EXE_patina"));
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("server");
    let addr = free_addr();

    assert!(local::ensure_running(exe, &data, addr).unwrap(), "started");
    assert_eq!(local::probe(&data, addr), Probe::Running);
    // A second window finds it running.
    assert!(!local::ensure_running(exe, &data, addr).unwrap());
    // The agents' token works on /mcp.
    let token = std::fs::read_to_string(data.join("mcp-token")).unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let r = agent
        .post(format!("http://{addr}/mcp"))
        .header("authorization", format!("Bearer {}", token.trim()))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .send(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
        .unwrap();
    assert_eq!(r.status(), 200);

    #[cfg(target_os = "linux")]
    {
        // It left our session, so closing the terminal that started the
        // app can't take it down.
        let server = server_session(&data).expect("server process");
        assert_ne!(server, own_session(), "server runs in its own session");
    }

    assert!(local::stop(&data, addr).unwrap());
    assert_eq!(local::probe(&data, addr), Probe::Nothing);
    let log = std::fs::read_to_string(data.join(local::LOG)).unwrap();
    assert!(log.contains("stopping: a stop request"), "{log}");
}

/// Session id from `/proc/PID/stat` (field 6; the command name in
/// brackets may hold spaces).
#[cfg(target_os = "linux")]
fn session_of(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 2..];
    rest.split(' ').nth(3)?.parse().ok()
}

#[cfg(target_os = "linux")]
fn own_session() -> u32 {
    session_of(&std::fs::read_to_string("/proc/self/stat").unwrap()).unwrap()
}

#[cfg(target_os = "linux")]
fn server_session(data: &Path) -> Option<u32> {
    let want = data.to_string_lossy().to_string();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Ok(cmd) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let cmd = String::from_utf8_lossy(&cmd).replace('\0', " ");
        if cmd.contains(" serve") && cmd.contains(&want) {
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            return session_of(&stat);
        }
    }
    None
}

/// Two profiles (`PATINA_CONFIG_DIR`) each run their own server, on their
/// own port, and `patina serve --stop` finds each one again.
#[test]
fn two_profiles_run_side_by_side() {
    let exe = Path::new(env!("CARGO_BIN_EXE_patina"));
    let root = tempfile::tempdir().unwrap();
    let run = |profile: &str, arg: &str| {
        let out = std::process::Command::new(exe)
            .args(["serve", arg])
            .env("PATINA_CONFIG_DIR", root.path().join(profile))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    run("A", "--background");
    run("B", "--background");
    let data = |p: &str| root.path().join(p).join("server");
    let (a, b) = (local::addr_for(&data("A")), local::addr_for(&data("B")));
    assert_ne!(a, b);
    assert_eq!(local::probe(&data("A"), a), Probe::Running);
    assert_eq!(local::probe(&data("B"), b), Probe::Running);
    // Each profile's line for Claude Code names its own port and token.
    let line = local::mcp_command(&data("B"), b);
    assert!(
        line.contains(&format!("{b}/mcp")) && line.contains("B/server"),
        "{line}"
    );
    assert!(run("A", "--stop").contains("Stopped"));
    assert!(run("B", "--stop").contains("Stopped"));
    assert_eq!(local::probe(&data("B"), b), Probe::Nothing);
}

#[test]
fn two_starts_at_once_leave_one_server() {
    let exe = Path::new(env!("CARGO_BIN_EXE_patina"));
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("server");
    // The token file first, as a first start would leave it, so both
    // starters judge the winner by the same token.
    let addr = free_addr();
    assert!(local::ensure_running(exe, &data, addr).unwrap());
    local::stop(&data, addr).unwrap();

    let a = {
        let data = data.clone();
        std::thread::spawn(move || local::ensure_running(exe, &data, addr))
    };
    let b = {
        let data = data.clone();
        std::thread::spawn(move || local::ensure_running(exe, &data, addr))
    };
    let (a, b) = (a.join().unwrap(), b.join().unwrap());
    assert!(a.is_ok(), "{a:?}");
    assert!(b.is_ok(), "{b:?}");
    assert_eq!(local::probe(&data, addr), Probe::Running);
    local::stop(&data, addr).unwrap();
}
