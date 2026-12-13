//! Write a large synthetic multiplex OME-Zarr (NGFF 0.5, Zarr v3, uint16,
//! zstd) for the multiplex performance gate: 50 channels over 100 GB.
//!
//!     cargo run --release -p patina-slide --example make_big_zarr -- OUT.ome.zarr \
//!         [--channels 50] [--width 40000] [--height 30000] [--chunk 1024]
//!
//! The defaults give 40,000 x 30,000 pixels x 50 channels x 2 bytes = 120 GB
//! of samples at full resolution (about 160 GB with the pyramid). Cells sit
//! on a jittered 24-pixel grid; channel 0 is a nuclear stain and each marker
//! is on in about a quarter of the cells, with a little noise, so chunks
//! compress roughly as real data does rather than to nothing. Every chunk is
//! written: nothing relies on fill values. Chunks are 1024 pixels by
//! default, as bioformats2raw writes them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MARKERS: &[&str] = &[
    "DAPI",
    "CD3",
    "CD8",
    "CD4",
    "FOXP3",
    "CD20",
    "CD68",
    "CD163",
    "PanCK",
    "Ki67",
    "PD1",
    "PDL1",
    "CD45",
    "CD11c",
    "HLA-DR",
    "CD31",
    "SMA",
    "Vimentin",
    "E-cadherin",
    "CD56",
    "GranzymeB",
    "CD45RO",
    "CD57",
    "CD15",
    "CD14",
    "CD11b",
    "LAG3",
    "TIM3",
    "ICOS",
    "CD138",
    "IgD",
    "CD21",
    "Collagen",
    "Podoplanin",
    "CD34",
    "CD44",
    "Beta-catenin",
    "Keratin5",
    "Keratin8",
    "p53",
    "MPO",
    "CD1c",
    "CD7",
    "CD2",
    "CD5",
    "CD38",
    "Histone H3",
    "aSMA",
    "Desmin",
    "Ki67b",
];

fn hash(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

const CELL: u64 = 24;

/// The 50 channel samples at slide pixel (x, y) into `out`.
fn pixel(x: u64, y: u64, out: &mut [u16]) {
    let (cx, cy) = (x / CELL, y / CELL);
    let h = hash(cx.wrapping_mul(0x9e37_79b9) ^ cy.wrapping_mul(0x85eb_ca6b));
    // Centre jittered within the cell; radius 6 to 9 for the nucleus.
    let mx = (cx * CELL + 8 + (h & 7)) as i64;
    let my = (cy * CELL + 8 + ((h >> 3) & 7)) as i64;
    let r = 6 + ((h >> 6) & 3) as i64;
    let (dx, dy) = (x as i64 - mx, y as i64 - my);
    let d2 = dx * dx + dy * dy;
    let nucleus = d2 <= r * r;
    let cell = d2 <= (r + 4) * (r + 4);
    let n = hash(x ^ (y << 32));
    for (c, v) in out.iter_mut().enumerate() {
        let noise = ((n >> ((c * 7) % 56)) & 0x7) as u16;
        let base = 300 + noise;
        *v = if c == 0 {
            if nucleus { 9000 + noise * 64 } else { base }
        } else {
            let on = (hash(h ^ c as u64) & 3) == 0;
            if on && cell && !nucleus {
                4000 + (c as u16 * 97) % 3000 + noise * 32
            } else {
                base
            }
        };
    }
}

fn write_json(path: &Path, v: &serde_json::Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec_pretty(v).unwrap()).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out: Option<PathBuf> = None;
    let (mut channels, mut width, mut height, mut chunk) = (50usize, 40_000u64, 30_000u64, 1024u64);
    let mut i = 0;
    while i < args.len() {
        let v = || {
            args.get(i + 1)
                .expect("missing value")
                .parse::<u64>()
                .expect("number")
        };
        match args[i].as_str() {
            "--channels" => channels = v() as usize,
            "--width" => width = v(),
            "--height" => height = v(),
            "--chunk" => chunk = v(),
            a if out.is_none() && !a.starts_with("--") => {
                out = Some(PathBuf::from(a));
                i += 1;
                continue;
            }
            a => panic!("unknown argument {a}"),
        }
        i += 2;
    }
    let out = out.expect(
        "usage: make_big_zarr OUT.ome.zarr [--channels N] [--width W] [--height H] [--chunk C]",
    );
    assert!(!out.exists(), "{} exists; remove it first", out.display());

    // Levels down to one chunk.
    let mut levels = vec![(width, height)];
    while levels.last().unwrap().0.max(levels.last().unwrap().1) > chunk {
        let (w, h) = *levels.last().unwrap();
        levels.push((w.div_ceil(2), h.div_ceil(2)));
    }
    let mpp = 0.325;
    let names: Vec<String> = (0..channels)
        .map(|c| {
            MARKERS
                .get(c)
                .map_or_else(|| format!("Marker {c}"), |s| (*s).to_owned())
        })
        .collect();
    write_json(
        &out.join("zarr.json"),
        &serde_json::json!({"zarr_format": 3, "node_type": "group", "attributes": {"ome": {
            "version": "0.5",
            "multiscales": [{
                "name": "synthetic multiplex",
                "axes": [
                    {"name": "c", "type": "channel"},
                    {"name": "y", "type": "space", "unit": "micrometer"},
                    {"name": "x", "type": "space", "unit": "micrometer"}
                ],
                "datasets": levels.iter().enumerate().map(|(l, _)| serde_json::json!({
                    "path": l.to_string(),
                    "coordinateTransformations": [{"type": "scale",
                        "scale": [1.0, mpp * f64::from(1u32 << l), mpp * f64::from(1u32 << l)]}]
                })).collect::<Vec<_>>()
            }],
            "omero": {"channels": names.iter().map(|n| serde_json::json!({
                "label": n, "color": "FFFFFF", "active": true,
                "window": {"min": 0, "max": 65535, "start": 0, "end": 12000}
            })).collect::<Vec<_>>()}
        }}}),
    );
    let total: u64 = levels
        .iter()
        .map(|(w, h)| w * h * channels as u64 * 2)
        .sum();
    eprintln!(
        "{}: {channels} channels, {width} x {height}, {} levels, {:.1} GB of samples ({:.1} GB at full resolution)",
        out.display(),
        levels.len(),
        total as f64 / 1e9,
        (width * height * channels as u64 * 2) as f64 / 1e9
    );
    let written = AtomicU64::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let t0 = std::time::Instant::now();
    for (l, &(w, h)) in levels.iter().enumerate() {
        let arr = out.join(l.to_string());
        write_json(
            &arr.join("zarr.json"),
            &serde_json::json!({
                "zarr_format": 3, "node_type": "array",
                "shape": [channels, h, w], "data_type": "uint16",
                "chunk_grid": {"name": "regular", "configuration": {"chunk_shape": [1, chunk, chunk]}},
                "chunk_key_encoding": {"name": "default", "configuration": {"separator": "/"}},
                "fill_value": 0,
                "codecs": [{"name": "bytes", "configuration": {"endian": "little"}},
                           {"name": "zstd", "configuration": {"level": 1, "checksum": false}}],
                "dimension_names": ["c", "y", "x"]
            }),
        );
        let (cols, rows) = (w.div_ceil(chunk), h.div_ceil(chunk));
        let next = AtomicU64::new(0);
        let d = 1u64 << l;
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    let n = (chunk * chunk) as usize;
                    let mut planes = vec![vec![0u16; n]; channels];
                    let mut px = vec![0u16; channels];
                    let mut raw = Vec::with_capacity(n * 2);
                    loop {
                        let k = next.fetch_add(1, Ordering::Relaxed);
                        if k >= cols * rows {
                            break;
                        }
                        let (cy, cx) = (k / cols, k % cols);
                        for j in 0..chunk {
                            for i in 0..chunk {
                                let (x, y) = (cx * chunk + i, cy * chunk + j);
                                let at = (j * chunk + i) as usize;
                                if x >= w || y >= h {
                                    planes.iter_mut().for_each(|p| p[at] = 0);
                                    continue;
                                }
                                pixel(x * d + d / 2, y * d + d / 2, &mut px);
                                for (p, v) in planes.iter_mut().zip(&px) {
                                    p[at] = *v;
                                }
                            }
                        }
                        for (c, p) in planes.iter().enumerate() {
                            raw.clear();
                            raw.extend(p.iter().flat_map(|v| v.to_le_bytes()));
                            let z = zstd::bulk::compress(&raw, 1).expect("zstd");
                            let path = arr.join(format!("c/{c}/{cy}/{cx}"));
                            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                            std::fs::File::create(&path)
                                .and_then(|mut f| f.write_all(&z))
                                .expect("write chunk");
                            written.fetch_add(z.len() as u64, Ordering::Relaxed);
                        }
                        if k.is_multiple_of(64) {
                            eprint!(
                                "\rlevel {l}: chunk {k}/{} ({:.1} GB on disk, {:.0} s)   ",
                                cols * rows,
                                written.load(Ordering::Relaxed) as f64 / 1e9,
                                t0.elapsed().as_secs_f64()
                            );
                        }
                    }
                });
            }
        });
    }
    eprintln!(
        "\ndone: {:.1} GB on disk in {:.0} s",
        written.load(Ordering::Relaxed) as f64 / 1e9,
        t0.elapsed().as_secs_f64()
    );
}
