//! Streaming over real HTTP, offline: a small range server on 127.0.0.1
//! serves a pyramidal TIFF written here, and the streamed slide must read
//! exactly what the same reader reads from the file. No network needed, so
//! this runs in CI.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use patina_slide::stream::DiskCache;
use patina_slide::{ByteSource, FileSource, HttpSource, OmeTiffSlide};
use patina_types::{TileData, TileKey, TileSource};

const TILE: u32 = 256;

fn px(level: u32, x: u64, y: u64) -> [u8; 3] {
    let (x, y) = (x << level, y << level);
    [
        ((x * 3 + y) % 251) as u8,
        ((y * 5) % 241) as u8,
        ((x ^ y) % 256) as u8,
    ]
}

/// A little-endian classic TIFF: three tiled, uncompressed RGB levels in
/// the main IFD chain (the last padded to whole tiles, as ASAP writes
/// CAMELYON), then an untiled thumbnail.
fn write_tiff() -> Vec<u8> {
    write_tiff_with(1, 2, |tile| tile)
}

/// The same, its tiles stored as `encode` makes them, under the TIFF's
/// numbers for that `compression` and `photometric`.
fn write_tiff_with(
    compression: u32,
    photometric: u32,
    encode: impl Fn(Vec<u8>) -> Vec<u8>,
) -> Vec<u8> {
    struct Ifd {
        w: u32,
        h: u32,
        stored_w: u32,
        stored_h: u32,
        level: u32,
        tiled: bool,
    }
    let ifds = [
        Ifd {
            w: 1000,
            h: 700,
            stored_w: 1000,
            stored_h: 700,
            level: 0,
            tiled: true,
        },
        Ifd {
            w: 500,
            h: 350,
            stored_w: 500,
            stored_h: 350,
            level: 1,
            tiled: true,
        },
        Ifd {
            w: 250,
            h: 175,
            stored_w: 256,
            stored_h: 256,
            level: 2,
            tiled: true,
        },
        Ifd {
            w: 100,
            h: 70,
            stored_w: 100,
            stored_h: 70,
            level: 3,
            tiled: false,
        },
    ];
    let mut out = vec![b'I', b'I', 42, 0, 0, 0, 0, 0];
    let mut prev_next: usize = 4;
    for ifd in &ifds {
        // Pixel data first.
        let mut chunks: Vec<(u32, u32)> = Vec::new(); // (offset, len)
        if ifd.tiled {
            let (across, down) = (ifd.stored_w.div_ceil(TILE), ifd.stored_h.div_ceil(TILE));
            for ty in 0..down {
                for tx in 0..across {
                    let start = out.len() as u32;
                    let mut tile = Vec::new();
                    for y in 0..TILE {
                        for x in 0..TILE {
                            let (gx, gy) = (tx * TILE + x, ty * TILE + y);
                            let p = if gx < ifd.w && gy < ifd.h {
                                px(ifd.level, u64::from(gx), u64::from(gy))
                            } else {
                                [0, 0, 0]
                            };
                            tile.extend_from_slice(&p);
                        }
                    }
                    out.extend(encode(tile));
                    chunks.push((start, out.len() as u32 - start));
                }
            }
        } else {
            let start = out.len() as u32;
            for y in 0..ifd.h {
                for x in 0..ifd.w {
                    out.extend_from_slice(&px(ifd.level + 3, u64::from(x), u64::from(y)));
                }
            }
            chunks.push((start, out.len() as u32 - start));
        }
        // Out-of-line arrays.
        let arr = |out: &mut Vec<u8>, vals: &[u32]| -> u32 {
            let at = out.len() as u32;
            for v in vals {
                out.extend_from_slice(&v.to_le_bytes());
            }
            at
        };
        let offs: Vec<u32> = chunks.iter().map(|c| c.0).collect();
        let lens: Vec<u32> = chunks.iter().map(|c| c.1).collect();
        let offs_at = if offs.len() > 1 {
            arr(&mut out, &offs)
        } else {
            offs[0]
        };
        let lens_at = if lens.len() > 1 {
            arr(&mut out, &lens)
        } else {
            lens[0]
        };
        let bps_at = out.len() as u32;
        for _ in 0..3 {
            out.extend_from_slice(&8u16.to_le_bytes());
        }
        if out.len() % 2 == 1 {
            out.push(0);
        }
        // (tag, type, count, value)
        let mut entries: Vec<(u16, u16, u32, u32)> = vec![
            (254, 4, 1, u32::from(ifd.level > 0)),
            (256, 4, 1, ifd.stored_w),
            (257, 4, 1, ifd.stored_h),
            (258, 3, 3, bps_at),
            (259, 3, 1, if ifd.tiled { compression } else { 1 }),
            (262, 3, 1, if ifd.tiled { photometric } else { 2 }),
            (277, 3, 1, 3),
            (284, 3, 1, 1),
        ];
        if ifd.tiled {
            entries.extend([
                (322, 3, 1, TILE),
                (323, 3, 1, TILE),
                (324, 4, offs.len() as u32, offs_at),
                (325, 4, lens.len() as u32, lens_at),
            ]);
        } else {
            entries.extend([
                (273, 4, 1, offs_at),
                (278, 4, 1, ifd.h),
                (279, 4, 1, lens_at),
            ]);
        }
        entries.sort_by_key(|e| e.0);
        let ifd_at = out.len() as u32;
        out[prev_next..prev_next + 4].copy_from_slice(&ifd_at.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, typ, count, val) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&typ.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            if typ == 3 && count == 1 {
                out.extend_from_slice(&(val as u16).to_le_bytes());
                out.extend_from_slice(&[0, 0]);
            } else {
                out.extend_from_slice(&val.to_le_bytes());
            }
        }
        prev_next = out.len();
        out.extend_from_slice(&[0, 0, 0, 0]);
    }
    out
}

/// Serve `data` with HTTP range support until the test ends. Counts
/// requests and records the ETag-guard headers it saw.
fn serve(data: Arc<Vec<u8>>) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/slides/test.tif", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (c, s) = (count.clone(), seen.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let data = data.clone();
            let (c, s) = (c.clone(), s.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut range = None;
                    let mut if_match = None;
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    loop {
                        let mut h = String::new();
                        if reader.read_line(&mut h).unwrap_or(0) == 0 {
                            return;
                        }
                        let h = h.trim_end();
                        if h.is_empty() {
                            break;
                        }
                        let lower = h.to_ascii_lowercase();
                        if let Some(v) = lower.strip_prefix("range: bytes=") {
                            let (a, b) = v.split_once('-').unwrap();
                            range =
                                Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()));
                        }
                        if lower.starts_with("if-match:") {
                            if_match = Some(h[9..].trim().to_owned());
                        }
                    }
                    c.fetch_add(1, Ordering::SeqCst);
                    if let Some(m) = &if_match {
                        s.lock().unwrap().push(m.clone());
                        if m != "\"v1\"" {
                            let _ = stream.write_all(
                                b"HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\n\r\n",
                            );
                            continue;
                        }
                    }
                    let Some((a, b)) = range else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
                        continue;
                    };
                    let b = b.min(data.len() - 1);
                    let body = &data[a..=b];
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {a}-{b}/{}\r\nETag: \"v1\"\r\n\r\n",
                        body.len(),
                        data.len()
                    );
                    if stream.write_all(head.as_bytes()).is_err() || stream.write_all(body).is_err()
                    {
                        return;
                    }
                }
            });
        }
    });
    (url, count, seen)
}

fn rgba(t: &patina_types::Tile) -> &[u8] {
    match &t.data {
        TileData::Rgba8(v) => v,
        _ => panic!("expected RGBA"),
    }
}

#[test]
fn streamed_tiff_reads_the_same_pixels_as_the_file() {
    let bytes = write_tiff();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.tif");
    std::fs::write(&path, &bytes).unwrap();
    let (url, requests, seen) = serve(Arc::new(bytes.clone()));

    let cache = Arc::new(DiskCache::new(dir.path().join("cache"), 64 << 20));
    let fetcher = Box::new(patina_slide::stream::HttpFetcher::new(&url));
    let src = Arc::new(HttpSource::with_fetcher(&url, fetcher, Some(cache.clone())).unwrap());
    assert_eq!(src.len(), bytes.len() as u64);
    assert_eq!(src.name(), "test.tif");
    let streamed = OmeTiffSlide::open_source(src.clone()).unwrap();
    let local = OmeTiffSlide::open_source(Arc::new(FileSource::open(&path).unwrap())).unwrap();

    let info = streamed.info();
    assert_eq!(info, local.info());
    assert_eq!(info.name, "test.tif");
    assert_eq!(info.vendor.as_deref(), Some("TIFF"));
    let dims: Vec<(u64, u64, f64)> = info
        .levels
        .iter()
        .map(|l| (l.width, l.height, l.downsample))
        .collect();
    assert_eq!(
        dims,
        [(1000, 700, 1.0), (500, 350, 2.0), (250, 175, 4.0)],
        "padded level 2 kept at its true size"
    );
    assert_eq!(info.associated, ["thumbnail"]);

    for (level, lv) in info.levels.iter().enumerate() {
        let (cols, rows) = info.tile_grid(level as u32).unwrap();
        for r in 0..rows {
            for c in 0..cols {
                let key = TileKey::new(level as u32, c, r);
                let a = streamed.read_tile(key).unwrap();
                let b = local.read_tile(key).unwrap();
                assert_eq!(rgba(&a), rgba(&b), "tile {key:?}");
                // And both are the pixels written.
                let ts = u64::from(info.tile_size);
                let (x0, y0) = (c * ts, r * ts);
                let (x, y) = ((lv.width - x0).min(ts) / 2, (lv.height - y0).min(ts) / 2);
                let i = ((y * u64::from(a.width) + x) * 4) as usize;
                assert_eq!(
                    rgba(&a)[i..i + 3],
                    px(level as u32, x0 + x, y0 + y),
                    "pixel in {key:?}"
                );
            }
        }
    }
    let first = src.stats();
    assert!(first.requests > 0);
    assert!(first.fetched <= bytes.len() as u64);
    assert!(
        !seen.lock().unwrap().is_empty(),
        "range reads carry If-Match"
    );

    // A second source on the same cache reads from disk: no new range
    // requests beyond the one that sizes the file.
    let before = requests.load(Ordering::SeqCst);
    let fetcher = Box::new(patina_slide::stream::HttpFetcher::new(&url));
    let again = Arc::new(HttpSource::with_fetcher(&url, fetcher, Some(cache)).unwrap());
    let slide = OmeTiffSlide::open_source(again.clone()).unwrap();
    slide.read_tile(TileKey::new(0, 1, 1)).unwrap();
    assert_eq!(again.stats().requests, 0);
    assert!(again.stats().disk_hits > 0);
    assert_eq!(requests.load(Ordering::SeqCst), before + 1);
}

fn jpeg(tile: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut out, 90);
    e.set_optimized_huffman_tables(false);
    let side = TILE as u16;
    e.encode(tile, side, side, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

/// `jpeg` without its Huffman tables (DHT segments).
fn without_huffman_tables(jpeg: &[u8]) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    let mut i = 2;
    while jpeg[i + 1] != 0xDA {
        let end = i + 2 + usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
        if jpeg[i + 1] != 0xC4 {
            out.extend(&jpeg[i..end]);
        }
        i = end;
    }
    assert!(out.len() < i, "it had tables");
    out.extend(&jpeg[i..]);
    out
}

/// The TIGER challenge's slides leave the Huffman tables out of the tiles
/// of their smaller levels, and out of the shared tables too: the standard
/// ones are meant (issue 311).
#[test]
fn jpeg_tiles_without_huffman_tables_read_with_the_standard_ones() {
    let open = |bytes: Vec<u8>| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.tif");
        std::fs::write(&path, bytes).unwrap();
        OmeTiffSlide::open_source(Arc::new(FileSource::open(&path).unwrap())).unwrap()
    };
    let whole = open(write_tiff_with(7, 6, |t| jpeg(&t)));
    let bare = open(write_tiff_with(7, 6, |t| without_huffman_tables(&jpeg(&t))));
    let info = whole.info();
    for level in 0..info.levels.len() as u32 {
        let (cols, rows) = info.tile_grid(level).unwrap();
        for key in (0..rows).flat_map(|r| (0..cols).map(move |c| TileKey::new(level, c, r))) {
            let (a, b) = (whole.read_tile(key), bare.read_tile(key));
            assert_eq!(rgba(&a.unwrap()), rgba(&b.unwrap()), "tile {key:?}");
        }
    }
}

/// The same tiles read from a file on disk, where wsi-rs would take the
/// slide (issue 587). As in the COBRA slides, the first tile of each level
/// brings its tables and the others do not.
#[test]
fn a_local_file_without_huffman_tables_opens_too() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, bytes: Vec<u8>| {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let whole = write("whole.tif", write_tiff_with(7, 6, |t| jpeg(&t)));
    let n = std::cell::Cell::new(0);
    let some = write_tiff_with(7, 6, |t| {
        n.set(n.get() + 1);
        if n.get() == 1 {
            jpeg(&t)
        } else {
            without_huffman_tables(&jpeg(&t))
        }
    });
    let slide = patina_slide::open(write("bare.tif", some)).unwrap();
    let whole = OmeTiffSlide::open(&whole).unwrap();
    let info = slide.info();
    for level in 0..info.levels.len() as u32 {
        let (cols, rows) = info.tile_grid(level).unwrap();
        for key in (0..rows).flat_map(|r| (0..cols).map(move |c| TileKey::new(level, c, r))) {
            let tile = pollster::block_on(slide.tile(key)).unwrap();
            assert_eq!(rgba(&tile), rgba(&whole.read_tile(key).unwrap()), "{key:?}");
        }
    }
}

#[test]
fn a_server_without_ranges_is_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/whole.tif", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nII*\0");
        }
    });
    let e = HttpSource::open(&url).err().expect("refused");
    assert!(e.to_string().contains("cannot be streamed"), "{e}");
}

/// A server that sees each connection, to count them.
fn counting_proxy(to: String) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/slides/test.tif", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(mut client) = client else { continue };
            c.fetch_add(1, Ordering::SeqCst);
            let mut server = std::net::TcpStream::connect(&to).unwrap();
            let (mut cr, mut sw) = (client.try_clone().unwrap(), server.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut cr, &mut sw));
            std::thread::spawn(move || std::io::copy(&mut server, &mut client));
        }
    });
    (url, count)
}

/// Opening a slide far away is one round trip per request, so its index is
/// read in few requests, over one connection.
#[test]
fn opening_reads_the_index_in_few_requests_on_one_connection() {
    let bytes = write_tiff();
    let (url, requests, _) = serve(Arc::new(bytes));
    let host = url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let (url, connections) = counting_proxy(host);
    let fetcher = Box::new(patina_slide::stream::HttpFetcher::new(&url));
    let src = Arc::new(HttpSource::with_fetcher(&url, fetcher, None).unwrap());
    OmeTiffSlide::open_source(src).unwrap();
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    // The size, the header, and the directories with all after them.
    assert_eq!(requests.load(Ordering::SeqCst), 3);
}
