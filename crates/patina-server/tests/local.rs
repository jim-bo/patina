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
    server.setup_single_user("me").unwrap();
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
    let admin = server
        .db
        .create_user("admin", "Admin", Some("admin-password-1"), true)
        .unwrap();
    let token = "a-test-token-for-the-admin-account";
    server
        .db
        .add_token(admin.id, &patina_server::auth::token_hash(token), "test")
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
