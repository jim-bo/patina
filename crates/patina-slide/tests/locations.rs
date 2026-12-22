//! Storage locations against a real S3-compatible store: Versity S3
//! Gateway serving a plain folder, with files put in the folder from
//! outside the gateway (so they have no ETag), signed with SigV4.
//!
//! Runs only when `PATINA_TEST_VERSITYGW` names a `versitygw` binary:
//!
//! ```sh
//! go install github.com/versity/versitygw/cmd/versitygw@v1.12.0
//! PATINA_TEST_VERSITYGW=~/go/bin/versitygw cargo test -p patina-slide --test locations
//! ```

use std::net::TcpListener;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use patina_slide::locations::{self, Entry};
use patina_slide::{ByteSource, HttpSource};

struct Gateway(Child);

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn pattern(n: usize, salt: u8) -> Vec<u8> {
    (0..n).map(|i| ((i * 31 + i / 997) as u8) ^ salt).collect()
}

#[test]
fn versity_gateway_serves_files_already_in_the_folder() {
    let Ok(bin) = std::env::var("PATINA_TEST_VERSITYGW") else {
        eprintln!("skipped: set PATINA_TEST_VERSITYGW to a versitygw binary");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let bucket = root.path().join("slides");
    std::fs::create_dir_all(bucket.join("case 1")).unwrap();
    // Put there before the gateway starts, as an existing archive would be.
    let data = pattern(3_000_000, 0);
    std::fs::write(bucket.join("case 1/a.svs"), &data).unwrap();
    std::fs::write(bucket.join("readme.txt"), b"hello").unwrap();

    let port = free_port();
    let _gw = Gateway(
        Command::new(bin)
            .args(["--port", &format!("127.0.0.1:{port}"), "posix"])
            .arg(root.path())
            .env("ROOT_ACCESS_KEY", "patina-test")
            .env("ROOT_SECRET_KEY", "patina-test-secret")
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("start versitygw"),
    );
    let t0 = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "gateway did not start"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // The key file lives outside the gateway's folder.
    let secrets = tempfile::tempdir().unwrap();
    let keys = secrets.path().join("lab.key");
    std::fs::write(
        &keys,
        "access_key_id = \"patina-test\"\nsecret_access_key = \"patina-test-secret\"\n",
    )
    .unwrap();
    let keys = keys.display().to_string();
    let cfg = format!(
        r#"
[[storage]]
name = "lab"
kind = "s3"
endpoint = "http://127.0.0.1:{port}"
bucket = "slides"
credentials_file = {keys:?}

[[storage]]
name = "lab-anonymous"
kind = "s3"
endpoint = "http://127.0.0.1:{port}"
bucket = "slides"

[[storage]]
name = "lab-case"
kind = "s3"
endpoint = "http://127.0.0.1:{port}"
bucket = "slides"
prefix = "case 1"
credentials_file = {keys:?}
"#
    );
    locations::set(locations::parse(&cfg).unwrap());

    // Listing, one level at a time, with a key that needs encoding.
    let top = locations::list("loc://lab/").unwrap();
    assert_eq!(
        top,
        vec![
            Entry {
                name: "case 1".into(),
                url: "loc://lab/case 1/".into(),
                dir: true,
                size: None,
            },
            Entry {
                name: "readme.txt".into(),
                url: "loc://lab/readme.txt".into(),
                dir: false,
                size: Some(5),
            },
        ]
    );
    let inner = locations::list("loc://lab/case 1/").unwrap();
    assert_eq!(inner.len(), 1);
    assert_eq!(inner[0].url, "loc://lab/case 1/a.svs");
    assert_eq!(inner[0].size, Some(3_000_000));

    // Signed range reads return the file's bytes, with no ETag to lean on.
    let src = HttpSource::open("loc://lab/case 1/a.svs").unwrap();
    assert_eq!(src.len(), 3_000_000);
    let buf = src.read_at(1_234_567, 1000).unwrap();
    assert_eq!(buf, data[1_234_567..1_235_567]);
    // A location that starts inside the bucket reaches the same file.
    let src2 = HttpSource::open("loc://lab-case/a.svs").unwrap();
    let buf = src2.read_at(2_999_000, 1000).unwrap();
    assert_eq!(buf, data[2_999_000..]);

    // Without credentials the store refuses.
    assert!(HttpSource::open("loc://lab-anonymous/readme.txt").is_err());

    // A file changed in place after opening fails loudly instead of mixing
    // old and new bytes (Last-Modified stands in for the missing ETag).
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(bucket.join("case 1/a.svs"), pattern(3_000_000, 0x5a)).unwrap();
    let e = src
        .read_at(100_000, 1000)
        .expect_err("read of a changed file");
    assert!(e.to_string().contains("changed"), "{e}");
}
