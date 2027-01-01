//! Reading an open file of the Cancer Research Data Commons, against a
//! stand-in for it. One test, because its address is the whole program's.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use patina_slide::crdc;
use patina_slide::{ByteSource, HttpSource};

/// Answer each request with what `answer` makes of its text.
fn serve(answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> String {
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
                let _ = s.write_all(&answer(&String::from_utf8_lossy(&req)));
            });
        }
    });
    url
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

#[test]
fn a_file_is_read_through_addresses_that_run_out() {
    // More than one block, so that later reads ask again.
    let data: Vec<u8> = (0..6u32 << 20).map(|i| (i % 251) as u8).collect();
    // New each run, so that the disk cache holds nothing of it.
    let etag = format!(
        "ETag: \"{}\"\r\n",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    // How many addresses were given, and what the commons does now.
    let state = Arc::new(Mutex::new((0, "up")));

    let (seen, bytes) = (state.clone(), data.clone());
    let store = serve(move |req| {
        let signed = format!("/blob?signed={} ", seen.lock().unwrap().0);
        if !req.contains(&signed) {
            return reply("403 Forbidden", "", b"expired");
        }
        let range = req.lines().find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("range: bytes=")
                .map(str::to_owned)
        });
        let Some(range) = range else {
            return reply("200 OK", &etag, &bytes);
        };
        let (from, to) = range.trim().split_once('-').unwrap();
        let from: usize = from.parse().unwrap();
        let to = to.parse().unwrap_or(bytes.len()).min(bytes.len() - 1);
        reply(
            "206 Partial Content",
            &format!("{etag}Content-Range: bytes {from}-{to}/{}\r\n", bytes.len()),
            &bytes[from..=to],
        )
    });
    let seen = state.clone();
    let commons = serve(move |req| {
        assert!(!req.to_ascii_lowercase().contains("authorization"));
        let mut s = seen.lock().unwrap();
        match s.1 {
            "down" => reply("502 Bad Gateway", "", b""),
            "closed" => reply("403 Forbidden", "", b""),
            _ if !req.starts_with(
                "GET /user/data/download/dg.4DFC/0034B61B-4352-47A5-BC0A-45F35E56FC2C ",
            ) =>
            {
                reply("404 Not Found", "", b"")
            }
            _ => {
                s.0 += 1;
                let to = format!(r#"{{"url": "{store}/blob?signed={}"}}"#, s.0);
                reply("200 OK", "", to.as_bytes())
            }
        }
    });
    crdc::use_endpoint(&commons);

    let url = "crdc://dg.4DFC/0034B61B-4352-47A5-BC0A-45F35E56FC2C/a.svs";
    let source = HttpSource::open(url).unwrap();
    assert_eq!(source.len(), data.len() as u64);
    let read = |at: usize| source.read_at(at as u64, 100);
    assert_eq!(read(10).unwrap(), data[10..110]);

    // The hour is over: the store refuses, and a new address is asked for.
    state.lock().unwrap().0 += 1;
    assert_eq!(read(5 << 20).unwrap(), data[5 << 20..(5 << 20) + 100]);

    let open = |url: &str| HttpSource::open(url).err().unwrap().to_string();
    let other = "crdc://dg.4DFC/0034B61B-4352-47A5-BC0A-000000000000/a.svs";
    assert!(open(other).contains("no such file"), "{}", open(other));
    state.lock().unwrap().1 = "closed";
    assert!(open(url).contains("not open to everyone"));
    state.lock().unwrap().1 = "down";
    assert!(open(url).contains("not answering"));
}
