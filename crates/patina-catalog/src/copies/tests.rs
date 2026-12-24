//! Copies against a small file server on this computer: no network needed.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicU64;

use patina_core::{TileData, TileKey};

use super::*;

/// An uncompressed, tiled 512 x 256 RGB TIFF whose pixels depend on `salt`.
fn tiff(salt: u8) -> Vec<u8> {
    const TILE: u32 = 256;
    let bytes = TILE * TILE * 3;
    let mut out = b"II*\0".to_vec();
    let mut tiles = Vec::new();
    out.extend([0u8; 4]);
    for t in 0..2u32 {
        tiles.push(out.len() as u32);
        out.extend((0..bytes).map(|i| ((i * 7 + t * 31) as u8) ^ salt));
    }
    let bits = out.len() as u32;
    out.extend([8u8, 0, 8, 0, 8, 0]);
    let offsets = out.len() as u32;
    out.extend(tiles.iter().flat_map(|t| t.to_le_bytes()));
    let counts = out.len() as u32;
    out.extend([bytes, bytes].iter().flat_map(|t| t.to_le_bytes()));
    let ifd = out.len() as u32;
    out[4..8].copy_from_slice(&ifd.to_le_bytes());
    let tags: [(u16, u16, u32, u32); 10] = [
        (256, 4, 1, 512),
        (257, 4, 1, 256),
        (258, 3, 3, bits),
        (259, 3, 1, 1),
        (262, 3, 1, 2),
        (277, 3, 1, 3),
        (322, 4, 1, TILE),
        (323, 4, 1, TILE),
        (324, 4, 2, offsets),
        (325, 4, 2, counts),
    ];
    out.extend((tags.len() as u16).to_le_bytes());
    for (tag, kind, n, v) in tags {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(n.to_le_bytes());
        out.extend(v.to_le_bytes());
    }
    out.extend([0u8; 4]);
    out
}

#[derive(Default)]
struct Site {
    files: Mutex<HashMap<String, Vec<u8>>>,
    /// Refuse every connection's request, as a lost network does.
    down: AtomicBool,
    /// Milliseconds before each 64 KB of a whole-file answer.
    slow: AtomicU64,
    /// Whole-file requests (path, first byte), in order.
    asked: Mutex<Vec<(String, u64)>>,
}

/// Serve `site` with range requests; its base URL.
fn serve(site: Arc<Site>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for c in listener.incoming() {
            let (site, c) = (site.clone(), c.unwrap());
            std::thread::spawn(move || answer(&site, c));
        }
    });
    base
}

fn answer(site: &Site, mut c: std::net::TcpStream) -> Option<()> {
    let mut r = BufReader::new(c.try_clone().ok()?);
    let mut first = String::new();
    r.read_line(&mut first).ok()?;
    let mut range = None;
    let mut agent = String::new();
    loop {
        let mut l = String::new();
        r.read_line(&mut l).ok()?;
        let l = l.trim().to_lowercase();
        if l.is_empty() {
            break;
        }
        if let Some(v) = l.strip_prefix("range: bytes=") {
            let (a, b) = v.split_once('-')?;
            range = Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()));
        }
        if let Some(v) = l.strip_prefix("user-agent: ") {
            agent = v.into();
        }
    }
    if site.down.load(Ordering::SeqCst) {
        return None;
    }
    let path = first.split(' ').nth(1)?.trim_start_matches('/').to_owned();
    let Some(body) = site.files.lock().unwrap().get(&path).cloned() else {
        let _ = c
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return None;
    };
    let whole = agent.starts_with("patina-catalog");
    let from = range.map_or(0, |r| r.0);
    let to = range
        .and_then(|r| r.1)
        .unwrap_or(usize::MAX)
        .min(body.len() - 1);
    if whole {
        site.asked.lock().unwrap().push((path, from as u64));
    }
    let head = match range {
        Some(_) => format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{to}/{}\r\n",
            body.len()
        ),
        None => "HTTP/1.1 200 OK\r\n".into(),
    };
    c.write_all(
        format!(
            "{head}Content-Length: {}\r\nConnection: close\r\n\r\n",
            to + 1 - from
        )
        .as_bytes(),
    )
    .ok()?;
    for part in body[from..=to].chunks(64 << 10) {
        if whole {
            std::thread::sleep(Duration::from_millis(site.slow.load(Ordering::SeqCst)));
            if site.down.load(Ordering::SeqCst) {
                return None;
            }
        }
        c.write_all(part).ok()?;
    }
    Some(())
}

/// A site with `n` slides (`slides/0/a.tif`, …) and a dataset describing it.
fn study(n: u8) -> (Arc<Site>, Entry, Lock) {
    let site = Arc::new(Site::default());
    let base = serve(site.clone());
    let mut entry = crate::builtin().remove(0);
    entry.id = "study".into();
    entry.layers.clear();
    let mut lock = Lock {
        catalog: "study".into(),
        version: "1".into(),
        ..Default::default()
    };
    for i in 0..n {
        let key = format!("slides/{i}/a.tif");
        let body = tiff(i);
        lock.rows.push(LockRow {
            url: format!("{base}{key}"),
            size: body.len() as u64,
            slide: format!("s{i}"),
            role: "slide".into(),
            action: "stream".into(),
            key: key.clone(),
            ..Default::default()
        });
        site.files.lock().unwrap().insert(key, body);
    }
    (site, entry, lock)
}

fn until(c: &Copies, what: &str, f: impl Fn(&CopyStatus) -> bool) -> CopyStatus {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let s = c.status("study").expect("listed");
        if f(&s) {
            return s;
        }
        assert!(Instant::now() < end, "never {what}: {s:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn pixels(url: &str) -> TileData {
    let s = patina_slide::open_url(url).unwrap();
    pollster::block_on(s.tile(TileKey::new(0, 0, 0)))
        .unwrap()
        .data
}

#[test]
fn slides_stream_until_their_copy_is_there_and_then_need_no_network() {
    let (site, entry, lock) = study(8);
    site.slow.store(40, Ordering::SeqCst);
    let home = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let c = Copies::open(home.path(), &[]);
    let s = c.keep(&entry, &lock, &lock.rows, disk.path()).unwrap();
    assert_eq!((s.files, s.files_done), (8, 0));
    // Opened while its file is far back in the line: it streams, and its
    // file is fetched next.
    let last = &lock.rows[7];
    let streamed = pixels(&last.url);
    let s = until(&c, "done", |s| s.state == CopyState::Complete);
    assert_eq!((s.files_done, s.bytes_done), (8, s.bytes));
    let order: Vec<String> = site
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|(p, _)| p.clone())
        .collect();
    let at = order.iter().position(|p| *p == last.key).unwrap();
    assert!(at < 7, "{order:?}");
    assert_eq!(c.last_folder().unwrap(), disk.path());
    assert!(disk.path().join("study/slides/7/a.tif").is_file());
    // The same URL, the same pixels, with the source gone.
    site.down.store(true, Ordering::SeqCst);
    assert_eq!(pixels(&last.url), streamed);
    assert!(c.has("study", &last.url));
    // Another Patina with this list among its own reads the copy too.
    let there = patina_slide::copies::find(&last.url).unwrap();
    drop(c);
    let other = tempfile::tempdir().unwrap();
    let reader = Copies::open(other.path(), &[home.path().to_path_buf()]);
    assert_eq!(reader.find(&last.url).unwrap(), there);
    assert!(reader.statuses().is_empty());
}

#[test]
fn pausing_resuming_and_a_lost_connection_lose_nothing() {
    let (site, entry, lock) = study(2);
    site.slow.store(60, Ordering::SeqCst);
    let home = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let c = Copies::open(home.path(), &[]);
    c.keep(&entry, &lock, &lock.rows, disk.path()).unwrap();
    until(&c, "started", |s| s.bytes_done > 100_000);
    assert_eq!(c.pause("study", true).unwrap().state, CopyState::Paused);
    std::thread::sleep(Duration::from_millis(400));
    let asked = site.asked.lock().unwrap().len();
    drop(c);
    // Started again later: still paused, and nothing is asked for.
    let c = Copies::open(home.path(), &[]);
    c.start();
    // What is there of a file stopped part way counts.
    let s = until(&c, "checked", |s| s.bytes_done > 100_000);
    assert_eq!((s.state, s.files), (CopyState::Paused, 2));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(site.asked.lock().unwrap().len(), asked);
    // The network goes while it carries on, and comes back.
    site.down.store(true, Ordering::SeqCst);
    c.pause("study", false).unwrap();
    let s = until(&c, "waiting", |s| s.state == CopyState::Waiting);
    assert!(
        s.waiting_for.unwrap().contains("no connection"),
        "{:?}",
        s.errors
    );
    site.slow.store(0, Ordering::SeqCst);
    site.down.store(false, Ordering::SeqCst);
    until(&c, "done", |s| s.state == CopyState::Complete);
    // It went on from the partial files rather than from the start.
    let asked = site.asked.lock().unwrap()[asked..].to_vec();
    assert!(asked.iter().any(|(_, from)| *from > 0), "{asked:?}");
    for (i, r) in lock.rows.iter().enumerate() {
        let got = std::fs::read(disk.path().join("study").join(&r.key)).unwrap();
        assert_eq!(got, tiff(i as u8));
    }
}

#[test]
fn a_missing_drive_is_waited_for_not_made_anew() {
    let (site, entry, lock) = study(3);
    site.slow.store(30, Ordering::SeqCst);
    let home = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let c = Copies::open(home.path(), &[]);
    c.keep(&entry, &lock, &lock.rows, disk.path()).unwrap();
    until(&c, "started", |s| s.bytes_done > 0);
    c.pause("study", true).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    drop(c);
    let (at, away) = (disk.path().join("study"), disk.path().join("unplugged"));
    std::fs::rename(&at, &away).unwrap();
    let c = Copies::open(home.path(), &[]);
    c.pause("study", false).unwrap();
    let s = until(&c, "waiting", |s| s.state == CopyState::Waiting);
    assert!(s.waiting_for.unwrap().contains("drive"));
    assert!(!at.exists());
    assert!(c.remove("study", true).is_err(), "nothing to delete there");
    // Its slides stream meanwhile.
    pixels(&lock.rows[0].url);
    std::fs::rename(&away, &at).unwrap();
    until(&c, "done", |s| {
        s.state == CopyState::Complete && s.files == 3
    });
}

#[test]
fn files_that_cannot_be_had_are_named_and_the_rest_come() {
    let (site, entry, lock) = study(3);
    site.files.lock().unwrap().remove(&lock.rows[0].key);
    // Another file under the old name, longer than it was.
    site.files
        .lock()
        .unwrap()
        .get_mut(&lock.rows[1].key)
        .unwrap()
        .extend([0u8; 10]);
    let home = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let c = Copies::open(home.path(), &[]);
    c.keep(&entry, &lock, &lock.rows, disk.path()).unwrap();
    let s = until(&c, "given up", |s| s.state == CopyState::Incomplete);
    assert_eq!((s.files_done, s.failed), (1, 2));
    assert!(s.errors[0].contains("404"), "{:?}", s.errors);
    assert!(s.errors[1].contains("changed"), "{:?}", s.errors);
    // Back at the source: carrying on tries them again.
    for (i, r) in lock.rows.iter().take(2).enumerate() {
        let mut files = site.files.lock().unwrap();
        files.insert(r.key.clone(), tiff(i as u8));
    }
    c.pause("study", false).unwrap();
    until(&c, "done", |s| s.state == CopyState::Complete);
}

#[test]
fn more_slides_join_a_copy_and_removing_it_deletes_only_its_files() {
    let (_site, entry, lock) = study(3);
    let home = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let c = Copies::open(home.path(), &[]);
    c.keep(&entry, &lock, &lock.rows[..1], disk.path()).unwrap();
    until(&c, "one", |s| {
        s.state == CopyState::Complete && s.files == 1
    });
    // Another folder is not a second copy.
    let other = tempfile::tempdir().unwrap();
    let s = c.keep(&entry, &lock, &lock.rows, other.path()).unwrap();
    assert_eq!(s.folder, disk.path().join("study"));
    until(&c, "three", |s| {
        s.state == CopyState::Complete && s.files == 3
    });
    let dir = disk.path().join("study");
    std::fs::write(dir.join("slides/0/mine.txt"), "notes").unwrap();
    c.remove("study", true).unwrap();
    assert!(c.status("study").is_none());
    let end = Instant::now() + Duration::from_secs(10);
    // Files go one after another in the background: wait for them all.
    let left = || {
        let gone = ["slides/0/a.tif", "slides/1", "slides/2"];
        gone.into_iter().find(|f| dir.join(f).exists())
    };
    while left().is_some() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(left(), None);
    assert!(dir.join("slides/0/mine.txt").is_file());
    // Streaming again.
    assert!(patina_slide::copies::find(&lock.rows[0].url).is_none());
    pixels(&lock.rows[0].url);
}

#[test]
fn what_does_not_fit_is_refused_before_anything_is_made() {
    let (_site, entry, mut lock) = study(1);
    lock.rows[0].size = u64::MAX / 4;
    let home = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let c = Copies::open(home.path(), &[]);
    let e = c.keep(&entry, &lock, &lock.rows, disk.path()).unwrap_err();
    assert!(e.contains("not enough space"), "{e}");
    assert!(!disk.path().join("study").exists() && c.statuses().is_empty());
    let e = c
        .keep(&entry, &lock, &lock.rows, Path::new("relative"))
        .unwrap_err();
    assert!(e.contains("full path"), "{e}");
}

#[test]
fn keys_stay_inside_the_copy() {
    assert_eq!(inside("a/b c.svs").unwrap(), "a/b c.svs");
    assert_eq!(inside("//x/8990f561/").unwrap(), "x/8990f561/");
    assert_eq!(inside("a/b:c?.tif").unwrap(), "a/b_c_.tif");
    assert!(inside("a/../../b").is_none());
    assert!(inside("/").is_none());
}

#[test]
fn a_whole_study_brings_everything_and_a_part_only_its_layers() {
    let entry = crate::builtin()
        .into_iter()
        .find(|e| e.id == "camelyon16")
        .unwrap();
    let all = crate::builtin_lock(&entry).unwrap();
    let slides: Vec<LockRow> = all
        .rows
        .iter()
        .filter(|r| r.role == "slide")
        .cloned()
        .collect();
    let whole = rows_for(&entry, &all, &slides, &entry.layers);
    assert_eq!(whole.len(), all.rows.len());
    let one: Vec<LockRow> = slides
        .iter()
        .filter(|r| r.slide == "tumor_001")
        .cloned()
        .collect();
    let part = rows_for(&entry, &all, &one, &entry.layers);
    let roles: Vec<&str> = part.iter().map(|r| r.role.as_str()).collect();
    assert_eq!(roles, ["slide", "annotation"]);
    // A layer from another bucket (IDC's nuclei on TCGA slides).
    let uvm = crate::builtin()
        .into_iter()
        .find(|e| e.id == "tcga-uvm")
        .unwrap();
    let all = crate::builtin_lock(&uvm).unwrap();
    let slides: Vec<LockRow> = all
        .rows
        .iter()
        .filter(|r| r.role == "slide")
        .cloned()
        .collect();
    let with = rows_for(&uvm, &all, &slides, &uvm.layers).len();
    let without = rows_for(&uvm, &all, &slides, &[]).len();
    assert_eq!(with - without, 62);
}

/// The published thing: a slide of TCGA-CHOL and a DICOM series of CPTAC-OV
/// from the Imaging Data Commons, streamed and then read from their copies.
/// Runs with `PATINA_NETWORK_TESTS=1` (it downloads about 60 MB).
#[test]
fn published_slides_read_the_same_from_their_copies_live() {
    if std::env::var_os("PATINA_NETWORK_TESTS").is_none() {
        eprintln!("skipped: set PATINA_NETWORK_TESTS=1");
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let c = Copies::open(home.path(), &[]);
    for id in ["tcga-chol", "cptac-ov"] {
        let entry = crate::builtin().into_iter().find(|e| e.id == id).unwrap();
        let all = crate::builtin_lock(&entry).unwrap();
        let slide = all
            .rows
            .iter()
            .filter(|r| r.role == "slide")
            .min_by_key(|r| r.size)
            .unwrap()
            .clone();
        let look = || {
            let s = patina_slide::open_url(&slide.url).unwrap();
            let levels = s.info().levels.len() as u32;
            let tiles: Vec<TileData> = (0..levels)
                .map(|l| {
                    pollster::block_on(s.tile(TileKey::new(l, 0, 0)))
                        .unwrap()
                        .data
                })
                .collect();
            (s.info().clone(), tiles)
        };
        let streamed = look();
        c.keep(&entry, &all, std::slice::from_ref(&slide), disk.path())
            .unwrap();
        let end = Instant::now() + Duration::from_secs(300);
        while c.status(id).unwrap().state != CopyState::Complete {
            assert!(Instant::now() < end, "{:?}", c.status(id));
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(patina_slide::copies::find(&slide.url).is_some());
        assert!(streamed == look(), "{id}: the copy differs");
        eprintln!("{id}: {} ({} bytes), same tiles", slide.slide, slide.size);
    }
}
