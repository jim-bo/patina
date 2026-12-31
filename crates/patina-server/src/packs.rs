//! `patina-server pack-tiles`: one file per slide holding its tiles, for a
//! view-only site's tile store (`docs/view-only.md`, "Tile packs").
//!
//! A slide's zoomed-out views are about a hundred small tiles. Stored one by
//! one they cost a request each to upload, list and delete; packed, a slide
//! is one object, and the Worker reads a tile from it with a range request.
//! The tiles are the same bytes the tile server answers.
//!
//! The file, all numbers little-endian:
//!
//! | Bytes | What |
//! | --- | --- |
//! | 4 | `PTP1` |
//! | 4 | the header's length, `n` |
//! | `n` | the header, JSON ([`Header`]) |
//! | 12 per tile | the index: offset from the file's start (8), length (4) |
//! | the rest | the thumbnail and the tiles |
//!
//! A tile's place in the index is worked out from the header: levels follow
//! each other coarsest first, each row by row, and a multichannel tile has
//! one entry per channel. A tile the file is damaged at has length 0.

use std::fs::File;
use std::io::{BufRead, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use patina_core::{ChannelStats, Channels, SlideInfo, TileKey, TileSource};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::pixels;

pub const MAGIC: &[u8; 4] = b"PTP1";
/// Bytes of one index entry.
const ENTRY: usize = 12;
/// The coarsest level is always packed, unless it alone is this many times
/// the limit: then the slide has no zoomed-out view worth the name.
const COARSEST_SLACK: u64 = 4;
/// Tiles tried again after a failed read.
const TRIES: u32 = 4;

pub const USAGE: &str = "\
Pack slides' tiles into one file each, for a view-only site's tile store.

  patina-server pack-tiles --out DIR [options] < LIST

LIST has one slide address per line (s3://... of a public dataset). Each
slide becomes DIR/<image id>.pack, and one line of JSON on stdout says how it
went, as soon as it is written.

A Xenium or Visium HD run's address in the catalog is fetched whole and
deleted again. Every level of it is packed, and DIR/<image id>.cells gets
its cells and gene counts.

  --max-mpx N     pack the coarsest levels that hold at most N megapixels
                  together (default 32; each channel counts)
  --all           pack every level, down to full resolution
  --files         each line of LIST is a file on this computer, a tab, and the
                  public address it is a copy of, which gives the image's id.
                  A Xenium or Visium HD run is its folder
  --slides N      slides made at once (default 4)
  --jobs N        tiles made at once in each slide (default 8)";

/// One packed level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackLevel {
    pub level: u32,
    pub cols: u64,
    pub rows: u64,
    /// The index entry of its first tile.
    pub first: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Header {
    pub uri: String,
    pub info: SlideInfo,
    /// Channel statistics of a multichannel slide, as `/images/{id}/stats`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<Vec<ChannelStats>>,
    /// Entries per tile: the channels of a multichannel slide, else 1.
    pub per_tile: u64,
    pub levels: Vec<PackLevel>,
    /// Index entries of tiles, all levels together.
    pub tiles: u64,
    /// Whether the last index entry, after the tiles, is a JPEG thumbnail.
    pub thumbnail: bool,
}

/// The levels to pack, coarsest first: as many as hold at most `max`
/// megapixels together, every channel counted (`None`: all levels), and
/// always the coarsest unless it is far too big. Pixels, not tiles: a file's
/// tiles are 240 pixels wide in one dataset and 1,024 in the next.
pub fn choose(info: &SlideInfo, max: Option<u64>) -> Result<(u64, Vec<PackLevel>), String> {
    let per_tile = match &info.channels {
        Channels::Multi { channels, .. } => channels.len().max(1) as u64,
        Channels::Rgb => 1,
    };
    let ts = u64::from(info.tile_size.max(1));
    let mut out: Vec<PackLevel> = Vec::new();
    let mut first = 0;
    let mut pixels = 0;
    for (i, l) in info.levels.iter().enumerate().rev() {
        let (cols, rows) = (l.width.div_ceil(ts), l.height.div_ceil(ts));
        let n = cols * rows * per_tile;
        let px = l.width * l.height * per_tile;
        if let Some(max) = max.map(|m| m * 1_000_000) {
            if out.is_empty() && px > max * COARSEST_SLACK {
                return Err(format!(
                    "its smallest level is {}x{}, too big for a zoomed-out view",
                    l.width, l.height
                ));
            }
            if !out.is_empty() && pixels + px > max {
                break;
            }
        }
        pixels += px;
        out.push(PackLevel {
            level: i as u32,
            cols,
            rows,
            first,
        });
        first += n;
    }
    if out.is_empty() {
        return Err("it has no levels".into());
    }
    Ok((per_tile, out))
}

/// Run `f`, trying again after a failure: a public bucket drops a request
/// now and then.
fn again<T>(mut f: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut n = 1;
    loop {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) if n >= TRIES => return Err(e),
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_millis(500 << n));
                n += 1;
            }
        }
    }
}

struct Body {
    file: BufWriter<File>,
    at: u64,
    index: Vec<(u64, u32)>,
}

impl Body {
    fn put(&mut self, entry: usize, bytes: &[u8]) -> Result<(), String> {
        let len = u32::try_from(bytes.len()).map_err(|_| "a tile over 4 GB")?;
        self.file.write_all(bytes).map_err(|e| e.to_string())?;
        self.index[entry] = (self.at, len);
        self.at += u64::from(len);
        Ok(())
    }
}

/// What was packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packed {
    pub tiles: u64,
    /// Tiles the file is damaged at: left empty in the index.
    pub damaged: u64,
    pub bytes: u64,
}

/// Write the pack of the slide at `from` to `path`, as the image `uri` (through a `.part` file, so a stopped run
/// leaves no half pack). A few tiles that cannot be made are left empty, as
/// some published files are damaged in places; more fail the slide.
pub fn pack(
    from: &str,
    uri: &str,
    path: &Path,
    max: Option<u64>,
    jobs: usize,
) -> Result<Packed, String> {
    pack_with_mpp(from, uri, path, max, jobs, None)
}

/// Like [`pack`], overriding `Header.info.microns_per_pixel` when `mpp` is
/// `Some` (for Visium HD runs whose plain-TIFF `XResolution` is untrusted and
/// whose true pixel size comes from `scalefactors_json.json`).
pub fn pack_with_mpp(
    from: &str,
    uri: &str,
    path: &Path,
    max: Option<u64>,
    jobs: usize,
    mpp: Option<Option<f64>>,
) -> Result<Packed, String> {
    let source = again(|| crate::server::open_uri(from).map_err(|e| e.to_string()))?;
    let mut info = source.info().clone();
    if let Some(override_mpp) = mpp {
        info.microns_per_pixel = override_mpp;
    }
    let (per_tile, levels) = choose(&info, max)?;
    let multi = !info.channels.is_rgb();
    let last = levels.last().expect("choose returns a level");
    let tiles = last.first + last.cols * last.rows * per_tile;
    let stats = if multi {
        Some(again(|| {
            pixels::pollster_block_on(patina_core::channel_stats(source.as_ref()))
                .map_err(|e| e.to_string())
        })?)
    } else {
        None
    };
    // A slide without a thumbnail still opens.
    let thumb = crate::regions::thumbnail_jpeg(uri, source.as_ref()).ok();
    let header = Header {
        uri: uri.to_owned(),
        info,
        stats,
        per_tile,
        levels,
        tiles,
        thumbnail: thumb.is_some(),
    };
    let head = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    let entries = tiles as usize + usize::from(thumb.is_some());
    let index_at = 8 + head.len() as u64;
    let body_at = index_at + (entries * ENTRY) as u64;

    let part = path.with_extension("part");
    let mut file = BufWriter::new(File::create(&part).map_err(|e| e.to_string())?);
    let io = |e: std::io::Error| format!("{}: {e}", part.display());
    file.write_all(MAGIC).map_err(io)?;
    file.write_all(&(head.len() as u32).to_le_bytes())
        .map_err(io)?;
    file.write_all(&head).map_err(io)?;
    file.seek(SeekFrom::Start(body_at)).map_err(io)?;
    let mut body = Body {
        file,
        at: body_at,
        index: vec![(0, 0); entries],
    };
    if let Some(t) = &thumb {
        body.put(tiles as usize, t)?;
    }
    let body = Mutex::new(body);
    let damaged = make_tiles(uri, &source, &header, jobs, &body)?;

    let Body {
        mut file,
        at,
        index,
    } = body.into_inner().map_err(|_| "a worker panicked")?;
    file.seek(SeekFrom::Start(index_at)).map_err(io)?;
    for (offset, len) in index {
        file.write_all(&offset.to_le_bytes()).map_err(io)?;
        file.write_all(&len.to_le_bytes()).map_err(io)?;
    }
    file.into_inner()
        .map_err(|e| e.to_string())?
        .sync_all()
        .map_err(io)?;
    std::fs::rename(&part, path).map_err(io)?;
    Ok(Packed {
        tiles,
        damaged,
        bytes: at,
    })
}

/// Make the tiles; returns how many could not be.
fn make_tiles(
    uri: &str,
    source: &Arc<dyn TileSource>,
    header: &Header,
    jobs: usize,
    body: &Mutex<Body>,
) -> Result<u64, String> {
    let multi = !header.info.channels.is_rgb();
    let next = AtomicUsize::new(0);
    // The first failure, and how many. A lost connection fails far more
    // than one tile in fifty.
    let failed: Mutex<(String, u64)> = Mutex::default();
    let most = (header.tiles / 50).max(1);
    let too_many = || failed.lock().is_ok_and(|f| f.1 > most);
    std::thread::scope(|s| {
        for _ in 0..jobs.max(1) {
            s.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Ordering::Relaxed) as u64;
                    if n >= header.tiles || too_many() {
                        return;
                    }
                    let l = header
                        .levels
                        .iter()
                        .rev()
                        .find(|l| l.first <= n)
                        .expect("levels start at 0");
                    let (tile, c) = (
                        (n - l.first) / header.per_tile,
                        (n - l.first) % header.per_tile,
                    );
                    let key = TileKey::new(l.level, tile % l.cols, tile / l.cols);
                    let channels = [c as u32];
                    let made = again(|| {
                        pixels::read_tile(source, uri, key, multi.then_some(&channels[..]), multi)
                            .map_err(|e| e.message)
                    })
                    .and_then(|(_, bytes)| {
                        body.lock()
                            .map_err(|_| "a worker panicked".to_owned())?
                            .put(n as usize, &bytes)
                    });
                    if let Err(e) = made
                        && let Ok(mut f) = failed.lock()
                    {
                        if f.1 == 0 {
                            f.0 = format!("tile {}/{}/{}: {e}", key.level, key.col, key.row);
                        }
                        f.1 += 1;
                    }
                }
            });
        }
    });
    let (first, n) = failed.into_inner().map_err(|_| "a worker panicked")?;
    if n > most {
        return Err(format!("{n} tiles failed, first {first}"));
    }
    Ok(n)
}

/// The Xenium run that the catalog has at `uri`, if it is one, to be fetched.
fn catalog_run(uri: &str) -> Option<patina_catalog::LockRow> {
    let row = patina_catalog::LockRow {
        key: "run/".into(),
        role: "slide".into(),
        url: uri.to_owned(),
        ..Default::default()
    };
    row.is_run().then_some(row)
}

struct Options {
    out: PathBuf,
    max: Option<u64>,
    slides: usize,
    jobs: usize,
    files: bool,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        out: PathBuf::new(),
        max: Some(32),
        slides: 4,
        jobs: 8,
        files: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut number = || -> Result<u64, String> {
            it.next()
                .and_then(|v| v.parse().ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| format!("{a} takes a number"))
        };
        match a.as_str() {
            "--max-mpx" => o.max = Some(number()?),
            "--slides" => o.slides = number()? as usize,
            "--jobs" => o.jobs = number()? as usize,
            "--all" => o.max = None,
            "--files" => o.files = true,
            "--out" => o.out = it.next().ok_or("--out takes a folder")?.into(),
            _ => return Err(format!("unknown option {a}\n\n{USAGE}")),
        }
    }
    if o.out.as_os_str().is_empty() {
        return Err(USAGE.into());
    }
    Ok(o)
}

/// `patina-server pack-tiles`.
pub fn main(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    // The big levels are not read, so their frames need not be found.
    patina_slide::read_frames_on_demand();
    std::fs::create_dir_all(&o.out).map_err(|e| format!("{}: {e}", o.out.display()))?;
    // Read as they come, so a script can feed slides in as it goes.
    let lines = Mutex::new(std::io::BufReader::new(std::io::stdin()).lines());
    std::thread::scope(|s| {
        for _ in 0..o.slides {
            s.spawn(|| {
                loop {
                    let line = lines.lock().ok().and_then(|mut l| l.next());
                    let Some(Ok(line)) = line else { return };
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    let (from, uri) = match line.split_once('\t') {
                        Some(both) if o.files => both,
                        _ => (line, line),
                    };
                    let id = crate::db::image_id(uri);
                    let path = o.out.join(format!("{id}.pack"));
                    let start = Instant::now();
                    let mut report = json!({ "image": id, "uri": uri });
                    let public =
                        crate::publish::publishable(uri, patina_core::setup::PUBLIC_SOURCE, &[]);
                    let run = if o.files {
                        let folder = Path::new(from);
                        (patina_analysis::xenium::is_run(folder)
                            || patina_analysis::visium_hd::is_run(folder))
                        .then(|| folder.to_owned())
                    } else {
                        catalog_run(uri).map(|_| o.out.join(format!("{id}.run")))
                    };
                    let made = if o.files && from == uri {
                        Err("give a file, a tab and its public address".into())
                    } else if let Some(folder) = run {
                        let there = match catalog_run(uri) {
                            Some(row) if !o.files => patina_catalog::fetch(&row, &folder)
                                .map(|f| f.path)
                                .map_err(|e| e.to_string()),
                            _ => Ok(folder.clone()),
                        };
                        let made = there
                            .and_then(|run| crate::cell_packs::pack_run(&run, uri, &path, o.jobs));
                        if !o.files {
                            // Fetched for this alone.
                            let _ = std::fs::remove_dir_all(&folder);
                        }
                        made.map(|(tiles, cells)| {
                            report["cells"] = json!(cells);
                            tiles
                        })
                    } else if o.files || public {
                        pack(from, uri, &path, o.max, o.jobs)
                    } else {
                        Err("not a public dataset's slide".into())
                    };
                    report["ms"] = json!(start.elapsed().as_millis() as u64);
                    match made {
                        Ok(p) => {
                            report["file"] = json!(path);
                            report["tiles"] = json!(p.tiles);
                            report["bytes"] = json!(p.bytes);
                            if p.damaged > 0 {
                                report["damaged"] = json!(p.damaged);
                            }
                        }
                        Err(e) => {
                            let _ = std::fs::remove_file(path.with_extension("part"));
                            report["error"] = json!(e);
                        }
                    }
                    println!("{report}");
                }
            });
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path) -> (Header, Vec<Vec<u8>>) {
        let b = std::fs::read(path).unwrap();
        assert_eq!(&b[..4], MAGIC);
        let n = u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
        let h: Header = serde_json::from_slice(&b[8..8 + n]).unwrap();
        let entries = h.tiles as usize + usize::from(h.thumbnail);
        let parts = b[8 + n..8 + n + entries * ENTRY]
            .as_chunks::<ENTRY>()
            .0
            .iter()
            .map(|e| {
                let at = u64::from_le_bytes(e[..8].try_into().unwrap()) as usize;
                let len = u32::from_le_bytes(e[8..].try_into().unwrap()) as usize;
                b[at..at + len].to_vec()
            })
            .collect();
        (h, parts)
    }

    #[test]
    fn a_pack_holds_the_tile_servers_bytes() {
        let dir = tempfile::tempdir().unwrap();
        for (uri, multi) in [
            ("patina:synthetic?size=8000x6000", false),
            ("patina:synthetic?size=4000x3000&channels=3", true),
        ] {
            let path = dir.path().join("a.pack");
            let p = pack(uri, uri, &path, Some(16), 4).unwrap();
            assert_eq!(std::fs::metadata(&path).unwrap().len(), p.bytes);
            let (h, parts) = read(&path);
            assert_eq!(h.tiles, p.tiles);
            assert!(h.levels.len() > 1, "{:?}", h.levels);
            assert_eq!(h.stats.is_some(), multi);
            assert_eq!(h.per_tile, if multi { 3 } else { 1 });
            assert_eq!(&parts.last().unwrap()[..2], [0xff, 0xd8], "a thumbnail");
            let source = crate::server::open_uri(uri).unwrap();
            for l in &h.levels {
                for (row, col) in [(0, 0), (l.rows - 1, l.cols - 1)] {
                    let c = h.per_tile - 1;
                    let at = l.first + (row * l.cols + col) * h.per_tile + c;
                    let want = pixels::read_tile(
                        &source,
                        uri,
                        TileKey::new(l.level, col, row),
                        multi.then_some(&[c as u32][..]),
                        multi,
                    )
                    .unwrap()
                    .1;
                    assert_eq!(parts[at as usize], want, "{uri} {}/{col}/{row}", l.level);
                }
            }
        }
    }

    #[test]
    fn levels_are_chosen_coarsest_first_within_the_limit() {
        let info = crate::server::open_uri("patina:synthetic?size=40000x40000")
            .unwrap()
            .info()
            .clone();
        let (_, all) = choose(&info, None).unwrap();
        assert_eq!(all.len(), info.levels.len());
        assert_eq!(all[0].level as usize, info.levels.len() - 1);
        let (_, some) = choose(&info, Some(30)).unwrap();
        assert!(some.len() < all.len());
        assert_eq!(some[..], all[..some.len()]);
        // One huge level has no zoomed-out view.
        let mut flat = info.clone();
        flat.levels.truncate(1);
        assert!(choose(&flat, Some(30)).is_err());
        assert!(choose(&flat, None).is_ok());
    }
}
