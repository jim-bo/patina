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

    // Apart from the starter's terminal session, so closing that terminal
    // does not stop it.
    #[cfg(unix)]
    assert!(log_has(&data, "running in a session of its own"));

    assert!(local::stop(&data, addr).unwrap());
    assert_eq!(local::probe(&data, addr), Probe::Nothing);
    // A stop always leaves its reason in serve.log.
    assert!(log_has(&data, "stopping: asked to stop"));
    assert!(log_has(&data, "stopped"));
}

/// serve.log contains `text`, within a few seconds.
fn log_has(data: &Path, text: &str) -> bool {
    let log = data.join(local::LOG);
    for _ in 0..50 {
        if std::fs::read_to_string(&log).is_ok_and(|l| l.contains(text)) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    eprintln!("{}", std::fs::read_to_string(&log).unwrap_or_default());
    false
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
