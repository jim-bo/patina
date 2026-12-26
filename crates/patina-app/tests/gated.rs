//! A dataset whose publisher asks each person to accept its terms, against a
//! stand-in for Hugging Face: connecting an account in the window, what each
//! refusal says, streaming and copying a slide, and where the token goes.
//!
//! One test, because the account and the stand-in's address are the whole
//! program's. The settings folder is not the person's own, so the keychain
//! is left alone. `PATINA_SCREENSHOT_DIR` saves the card in each state.

mod common;

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};
use sha2::Digest;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const TOKEN: &str = "hf_standInToken";

/// What the account may do, and what the servers were asked.
#[derive(Default)]
struct World {
    accepted: bool,
    /// Signed addresses given out before this one have run out.
    signed: u32,
    /// Path and `authorization` of each request to the hub.
    hub: Vec<(String, String)>,
    /// `authorization` of each request to the file host.
    files: Vec<String>,
}

type Shared = Arc<Mutex<World>>;

fn serve(answer: impl Fn(&str, &str) -> Vec<u8> + Send + Sync + 'static) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let Ok(mut s) = s else { continue };
            let answer = answer.clone();
            std::thread::spawn(move || {
                let mut req = Vec::new();
                let mut b = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut b) {
                        Ok(n) if n > 0 => req.extend_from_slice(&b[..n]),
                        _ => return,
                    }
                }
                let req = String::from_utf8_lossy(&req).into_owned();
                let path = req.split(' ').nth(1).unwrap_or_default().to_owned();
                let _ = s.write_all(&answer(&path, &req));
            });
        }
    });
    url
}

fn header(req: &str, name: &str) -> String {
    req.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim().to_owned())
        .unwrap_or_default()
}

fn reply(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

/// The hub, which knows accounts, and the file host it sends readers to.
fn stand_in(slide: Vec<u8>, w: &Shared) -> String {
    let size = slide.len();
    // New each run, so that the disk cache holds nothing of it.
    let etag = format!(
        "ETag: \"{}\"\r\n",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    let sha: String = sha2::Sha256::digest(&slide)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let seen = w.clone();
    let files = serve(move |path, req| {
        let mut w = seen.lock().unwrap();
        w.files.push(header(req, "authorization"));
        if path != format!("/blob?signed={}", w.signed) {
            return reply("403 Forbidden", "", b"expired");
        }
        let range = header(req, "range");
        let Some((from, to)) = range.strip_prefix("bytes=").and_then(|r| r.split_once('-')) else {
            return reply("200 OK", &etag, &slide);
        };
        let from: usize = from.parse().unwrap();
        let to = to.parse().unwrap_or(size - 1).min(size - 1);
        reply(
            "206 Partial Content",
            &format!("{etag}Content-Range: bytes {from}-{to}/{size}\r\n"),
            &slide[from..=to],
        )
    });
    let seen = w.clone();
    serve(move |path, req| {
        let mut w = seen.lock().unwrap();
        let auth = header(req, "authorization");
        w.hub.push((path.to_owned(), auth.clone()));
        let known = auth == format!("Bearer {TOKEN}");
        if path == "/api/whoami-v2" {
            return if known {
                reply("200 OK", "", br#"{"name":"reader-1"}"#)
            } else {
                reply("401 Unauthorized", "", b"{}")
            };
        }
        if path.starts_with(&format!("/api/datasets/lab/gated/tree/{COMMIT}")) {
            // Open to anyone, as on the real one.
            let list = json!([{"type": "file", "size": size, "path": "wsis/S1.tif",
                "lfs": {"oid": sha, "size": size}}]);
            return reply("200 OK", "", list.to_string().as_bytes());
        }
        if !known {
            return reply(
                "401 Unauthorized",
                "X-Error-Code: GatedRepo\r\nX-Error-Message: Access to dataset lab/gated is restricted. Please log in.\r\n",
                b"",
            );
        }
        if !w.accepted {
            return reply(
                "403 Forbidden",
                "X-Error-Code: GatedRepo\r\nX-Error-Message: Access to dataset lab/gated is restricted and you are not in the authorized list.\r\n",
                b"",
            );
        }
        if path == "/api/datasets/lab/gated/auth-check" {
            return reply("200 OK", "", b"{}");
        }
        if path == format!("/datasets/lab/gated/resolve/{COMMIT}/wsis/S1.tif") {
            let to = format!("Location: {files}/blob?signed={}\r\n", w.signed);
            return reply("302 Found", &to, b"");
        }
        reply("404 Not Found", "", b"")
    })
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..6_000 {
        h.step();
        if h.state().is_settled() && !h.state().automation_busy() {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

/// Step until the window says `text`.
fn wait_for(h: &mut Harness<'_, ViewerApp>, text: &str) {
    for _ in 0..2_000 {
        h.step();
        if h.query_all_by_label_contains(text).next().is_some() {
            h.run_steps(2);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the window never said {text:?}");
}

fn call(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Result<Value, String> {
    h.state_mut().invoke(id, &args, Source::Agent)
}

fn shot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR").map(std::path::PathBuf::from) {
        std::fs::create_dir_all(&out).unwrap();
        h.render().unwrap().save(out.join(name)).unwrap();
    }
}

fn paste(h: &mut Harness<'_, ViewerApp>, text: &str) {
    h.get_by_label("Access token").focus();
    h.run_steps(2);
    h.event(egui::Event::Paste(text.to_owned()));
    h.run_steps(2);
    h.get_by_label("Connect").click();
}

#[test]
fn a_person_connects_their_own_account() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let disk = dir.path().join("disk");
    std::fs::create_dir_all(config.join("catalog")).unwrap();
    std::fs::create_dir_all(&disk).unwrap();
    std::fs::write(
        config.join("catalog/gated.toml"),
        format!("schema = 1\nid = \"gated\"\nversion = \"1\"\ntitle = \"A gated study\"\nhomepage = \"https://huggingface.co/datasets/lab/gated\"\nlicence = \"CC-BY-NC-SA-4.0\"\nterms = \"login\"\nslides = 1\n\n[source]\nadapter = \"huggingface\"\nrepo = \"lab/gated\"\nrevision = \"{COMMIT}\"\nprefix = \"wsis/\"\nanonymous = false\n\n[[files]]\nmatch = \"{{name}}.tif\"\nrole = \"slide\"\nslide = \"{{name}}\"\n"),
    )
    .unwrap();
    let file = dir.path().join("slide.tif");
    let mut page = patina_phi::synth::Page::grey(512, 256, Vec::new());
    page.tile = Some(256);
    patina_phi::synth::write_tiff(&file, &[page]).unwrap();
    let w = Shared::default();
    let hub = stand_in(std::fs::read(&file).unwrap(), &w);
    patina_slide::hf::use_endpoint(&hub);

    let options = StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);

    // The list of files needs no account; the slides do.
    call(&mut h, "catalog.browse", json!({"id": "gated"})).unwrap();
    wait_for(&mut h, "needs your own Hugging Face account");
    wait_for(&mut h, "S1");
    h.get_by_label("Read and accept the terms");
    h.get_by_label("Create a token");
    shot(&mut h, "gated-1-no-account.png");
    let open = |h: &Harness<'_, ViewerApp>| {
        let n = h.get_by_label("Open");
        !n.accesskit_node().is_disabled()
    };
    assert!(!open(&h), "Open waits for access");
    let said = call(&mut h, "catalog.access", json!({"id": "gated"})).unwrap();
    assert_eq!(said["access"], "no-token", "{said}");
    for (id, args) in [
        ("catalog.add-to-project", json!({"id": "gated"})),
        (
            "catalog.keep-copy",
            json!({"id": "gated", "folder": disk.display().to_string()}),
        ),
    ] {
        let e = call(&mut h, id, args).unwrap_err();
        assert!(e.contains("huggingface.co/datasets/lab/gated"), "{id}: {e}");
    }

    // A mistyped token is not kept.
    paste(&mut h, "hf_wrong");
    wait_for(&mut h, "does not accept the token");
    assert!(patina_app::hf_account::current().is_none());

    // The right one, before the terms are accepted.
    paste(&mut h, TOKEN);
    wait_for(&mut h, "has no access to this dataset yet");
    wait_for(&mut h, "Connected as reader-1, until you close Patina.");
    shot(&mut h, "gated-2-terms-not-accepted.png");
    assert!(!open(&h));

    w.lock().unwrap().accepted = true;
    h.get_by_label("Check again").click();
    wait_for(&mut h, "You have access to this dataset.");
    shot(&mut h, "gated-3-access.png");
    assert!(open(&h));

    // Agents learn that there is access, not whose it is.
    let said = call(&mut h, "catalog.access", json!({"id": "gated"})).unwrap();
    assert_eq!(said["access"], "granted", "{said}");
    assert!(!said.to_string().contains("reader-1"), "{said}");

    // It streams, and a signed address that ran out is asked for again.
    let url = format!("hf://datasets/lab/gated@{COMMIT}/wsis/S1.tif");
    let source = patina_slide::HttpSource::open(&url).unwrap();
    w.lock().unwrap().signed += 1;
    use patina_slide::ByteSource as _;
    let head = source.read_at(0, 2).unwrap();
    assert!(head == b"II" || head == b"MM");
    let added = call(&mut h, "catalog.add-to-project", json!({"id": "gated"})).unwrap();
    assert_eq!(added["added"], 1, "{added}");
    call(
        &mut h,
        "catalog.open",
        json!({"id": "gated", "slide": "S1"}),
    )
    .unwrap();
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["width"], 512, "{st}");
    assert!(!st.to_string().contains("signed="), "{st}");

    // A copy is checked against the SHA-256 the hub lists.
    call(
        &mut h,
        "catalog.keep-copy",
        json!({"id": "gated", "folder": disk.display().to_string()}),
    )
    .unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let c = call(&mut h, "catalog.copies", json!({})).unwrap()["copies"][0].clone();
        if c["state"] == "complete" {
            break;
        }
        assert!(std::time::Instant::now() < end, "{c}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // Disconnecting forgets the token.
    call(&mut h, "catalog.browse", json!({"id": "gated"})).unwrap();
    wait_for(&mut h, "You have access to this dataset.");
    h.get_by_label("Disconnect").click();
    wait_for(&mut h, "needs your own Hugging Face account");
    assert!(patina_app::hf_account::current().is_none());

    // The token went to the hub alone, and into no file.
    let w = w.lock().unwrap();
    assert!(!w.files.is_empty());
    assert!(w.files.iter().all(String::is_empty), "{:?}", w.files);
    assert!(w.hub.iter().any(|(_, a)| a.contains(TOKEN)));
    let mut dirs = vec![dir.path().to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            } else if let Ok(b) = std::fs::read(e.path()) {
                for secret in [TOKEN, "signed="] {
                    assert!(
                        !b.windows(secret.len()).any(|x| x == secret.as_bytes()),
                        "{secret} in {}",
                        e.path().display()
                    );
                }
            }
        }
    }
}
