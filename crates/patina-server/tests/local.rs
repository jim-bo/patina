//! The `patina serve` server seen from outside: probing it, stopping it.
//! Starting one in the background needs the `patina` program, so that is
//! tested in patina-app (`tests/local_server.rs`).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use patina_server::local::{self, Probe};
use patina_server::{Config, Server};

/// A free port on 127.0.0.1.
fn free_addr() -> SocketAddr {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

/// Serve `server` at `addr` on its own thread until it is stopped; the
/// returned receiver gets a message when `run_until` returns.
fn serve(server: Arc<Server>, addr: SocketAddr) -> std::sync::mpsc::Receiver<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let stop = server.stopped();
        let app = patina_server::app(server);
        rt.block_on(patina_server::run_until(app, addr, None, |_| {}, stop))
            .unwrap();
        tx.send(()).unwrap();
    });
    // Wait for it to listen.
    for _ in 0..100 {
        if std::net::TcpStream::connect(addr).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    rx
}

fn single_user(dir: &std::path::Path) -> Arc<Server> {
    let server = Server::new(Config {
        data_dir: dir.to_path_buf(),
        single_user: Some("me".into()),
        ..Config::default()
    })
    .unwrap();
    patina_server::wait(server.setup_single_user("me")).unwrap();
    Arc::new(server)
}

#[test]
fn probe_tells_our_server_from_others() {
    let dir = tempfile::tempdir().unwrap();
    let addr = free_addr();
    assert_eq!(local::probe(dir.path(), addr), Probe::Nothing);

    let _done = serve(single_user(dir.path()), addr);
    assert_eq!(local::probe(dir.path(), addr), Probe::Running);

    // Another data folder's token: a different server, left alone.
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("local-token"), "not-this-one").unwrap();
    match local::probe(other.path(), addr) {
        Probe::Other(m) => assert!(m.contains("different data folder"), "{m}"),
        p => panic!("{p:?}"),
    }
    assert!(
        local::ensure_running(std::path::Path::new("/nonexistent"), other.path(), addr).is_err()
    );
    // Already running: nothing to start.
    assert!(
        !local::ensure_running(std::path::Path::new("/nonexistent"), dir.path(), addr).unwrap()
    );
}

#[test]
fn stop_ends_a_patina_serve_server() {
    let dir = tempfile::tempdir().unwrap();
    let addr = free_addr();
    let done = serve(single_user(dir.path()), addr);
    assert!(local::stop(dir.path(), addr).unwrap());
    done.recv_timeout(Duration::from_secs(10))
        .expect("the server stopped");
    assert_eq!(local::probe(dir.path(), addr), Probe::Nothing);
    // Nothing left to stop.
    assert!(!local::stop(dir.path(), addr).unwrap());
}

#[test]
fn only_a_patina_serve_server_stops_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        })
        .unwrap(),
    );
    let admin = patina_server::wait(server.db.create_user(
        "admin",
        "Admin",
        Some("admin-password-1"),
        true,
    ))
    .unwrap();
    let token = "a-test-token-for-the-admin-account";
    patina_server::wait(server.db.add_token(
        admin.id,
        &patina_server::auth::token_hash(token),
        "test",
    ))
    .unwrap();
    let addr = free_addr();
    let _done = serve(server, addr);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let r = agent
        .post(format!("http://{addr}/api/v1/server/stop"))
        .header("authorization", format!("Bearer {token}"))
        .send_empty()
        .unwrap();
    assert_eq!(r.status(), 403);
    assert!(std::net::TcpStream::connect(addr).is_ok(), "still serving");
}

#[test]
fn mcp_command_reads_the_token_file() {
    let cmd = local::mcp_command(
        std::path::Path::new("/Users/me/Library/Application Support/Patina/server"),
        local::ADDR.into(),
    );
    assert_eq!(
        cmd,
        "claude mcp add --transport http patina-server http://127.0.0.1:7272/mcp --header \"Authorization: Bearer $(cat '/Users/me/Library/Application Support/Patina/server/mcp-token')\""
    );
}

/// A second profile's server gets a port of its own, kept in its folder,
/// and not one a sibling profile already claimed.
#[test]
fn each_profile_keeps_its_own_port() {
    let root = tempfile::tempdir().unwrap();
    let open = root.path().join("Patina-open").join("server");
    let first = local::addr_for(&open);
    assert_ne!(first, SocketAddr::from(local::ADDR));
    assert!((7274..=7299).contains(&first.port()), "{first}");
    assert_eq!(
        std::fs::read_to_string(open.join(local::PORT_FILE))
            .unwrap()
            .trim(),
        first.port().to_string()
    );
    // Same answer next time, even while that port is in use (its server).
    let _held = std::net::TcpListener::bind(first);
    assert_eq!(local::addr_for(&open), first);
    // A sibling profile gets another one, while the first one's server is
    // up or down.
    drop(_held);
    let teaching = root.path().join("Patina-teaching").join("server");
    let second = local::addr_for(&teaching);
    assert_ne!(second, first);
    // A port written by hand wins.
    std::fs::write(open.join(local::PORT_FILE), "7390\n").unwrap();
    assert_eq!(local::addr_for(&open).port(), 7390);
}

/// Two starts at once: the one that lost the port ends straight away, while
/// the winner is still opening its data and answers nobody yet.
#[cfg(unix)]
#[test]
fn a_start_that_lost_waits_for_the_winner_to_answer() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    // `false serve` ends at once, as `patina serve` does on a taken port.
    let start = |addr| {
        let wait = Duration::from_secs(20);
        let exe = std::path::Path::new("false");
        patina_server::local::start_background(exe, dir.path(), addr, &[], wait)
    };
    let winner = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = winner.local_addr().unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(4));
        answer(winner);
    });
    start(addr).unwrap();

    // Nobody has the port: it says so at once.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap();
    drop(free);
    let from = Instant::now();
    assert!(start(addr).is_err());
    assert!(from.elapsed() < Duration::from_secs(10), "it waited");
}

/// Say yes to every request, as our server does to its own token.
#[cfg(unix)]
fn answer(listener: std::net::TcpListener) {
    use std::io::{Read, Write};
    for mut c in listener.incoming().flatten() {
        let _ = c.read(&mut [0; 4096]);
        let _ = c.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}");
    }
}

/// The port was taken when the server started, and nobody listens there now:
/// the winner is about to, or an old server has just stopped.
#[cfg(unix)]
#[test]
fn a_start_whose_port_was_taken_a_moment_ago_goes_on() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    // The winner listens after `starts` of our own server have ended.
    for starts in [1, 2] {
        let dir = tempfile::tempdir().unwrap();
        let runs = dir.path().join("runs");
        let exe = dir.path().join("server.sh");
        let script = format!(
            "#!/bin/sh\necho x >> '{}'\necho 'server error: Address already in use (os error 98)'\nexit 2\n",
            runs.display()
        );
        std::fs::write(&exe, script).unwrap();
        std::fs::set_permissions(&exe, PermissionsExt::from_mode(0o755)).unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = free.local_addr().unwrap();
        drop(free);
        std::thread::spawn(move || {
            let count = || std::fs::read_to_string(&runs).map_or(0, |t| t.lines().count());
            while count() < starts {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(400));
            answer(std::net::TcpListener::bind(addr).unwrap());
        });
        let wait = Duration::from_secs(20);
        patina_server::local::start_background(&exe, dir.path(), addr, &[], wait).unwrap();
    }
}
