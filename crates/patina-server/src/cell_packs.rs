//! The cells and gene counts of a Xenium or Visium HD run in one file, for a
//! view-only site (`docs/view-only.md`, "Xenium and Visium HD runs").
//! `patina-server pack-tiles` writes it beside the run's tile pack.
//!
//! All counts of a run are tens of megabytes, and somebody on a phone looks
//! at a few genes. So each gene's counts are a part of their own, which the
//! Worker (`deploy/cloudflare/src/cells.js`) reads with a range request and
//! passes on as it is. Nothing is worked out when somebody looks.
//!
//! The file, numbers little-endian:
//!
//! | Bytes | What |
//! | --- | --- |
//! | 4 | `PCP1` |
//! | 4 | the header's length, `n` |
//! | `n` | the header, JSON ([`Header`]) |
//! | the rest | the parts, one after another, each gzipped |
//!
//! The parts are the outlines, the measurements, the list of genes, and the
//! counts of each gene in the list's order.

use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;
use patina_core::Detections;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::packs::{Packed, pack, pack_with_mpp};

const MAGIC: &[u8; 4] = b"PCP1";

/// How finely outlines are kept: sixteenths of a pixel. A Xenium or Visium HD
/// pixel is 0.2 to 0.3 µm, so this moves nothing that can be seen, and it
/// takes a third off what a phone downloads.
const STEPS: f32 = 16.0;

/// The lengths of the parts, gzipped, in the file's order.
#[derive(Debug, Serialize, Deserialize)]
pub struct Header {
    pub uri: String,
    pub cells: usize,
    pub outlines: usize,
    pub values: usize,
    pub genes: usize,
    pub counts: Vec<usize>,
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut z = GzEncoder::new(Vec::new(), Compression::best());
    z.write_all(bytes).expect("a Vec takes any write");
    z.finish().expect("a Vec takes any write")
}

/// Pack the Xenium or Visium HD run in `folder`, as the image `uri`: its tiles
/// to `path` and its cells beside them, as `.cells`. Every level is packed,
/// because no tile server can make one later.
pub fn pack_run(
    folder: &Path,
    uri: &str,
    path: &Path,
    jobs: usize,
) -> Result<(Packed, Value), String> {
    if patina_analysis::visium_hd::is_run(folder) {
        return pack_visium_hd_run(folder, uri, path, jobs);
    }
    let mut run = patina_analysis::xenium::Folder::open(folder)?;
    let image = run.image()?;
    let image = image.to_str().ok_or("the image's name is not text")?;
    let source = crate::server::open_uri(image).map_err(|e| e.to_string())?;
    run.set_pixel(source.info().microns_per_pixel);
    drop(source);
    let cells = run.read()?;
    let without_outline = cells.without_outline;
    let mut d = Detections::new();
    cells.add_to(&mut d, &crate::db::now());
    let bytes = encode(&d, uri)?;
    let to = path.with_extension("cells");
    let part = path.with_extension("cells.part");
    std::fs::write(&part, &bytes).map_err(|e| format!("{}: {e}", part.display()))?;
    let tiles = pack(image, uri, path, None, jobs)?;
    std::fs::rename(&part, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    let genes = d.genes().map_or(0, |g| g.features().len());
    Ok((
        tiles,
        json!({
            "file": to, "bytes": bytes.len(), "cells": d.len(), "genes": genes,
            "without_outline": without_outline,
        }),
    ))
}

/// Pack a Space Ranger 4+ Visium HD run: full-size H&E tile pack + cell/gene
/// pack, preserving alignment checks, OME-XML / scalefactors pixel-size
/// priority, and uncounted outlines (`no counts`).
fn pack_visium_hd_run(
    folder: &Path,
    uri: &str,
    path: &Path,
    jobs: usize,
) -> Result<(Packed, Value), String> {
    use patina_analysis::visium_hd::{Folder, ImageLookup};

    let mut run = Folder::open(folder)?;
    let image = match run.image() {
        ImageLookup::One(p) => p,
        ImageLookup::None => {
            return Err(format!(
                "no full-size H&E image was found beside {}",
                run.dir().display()
            ));
        }
        ImageLookup::Multiple(paths) => {
            let names: Vec<String> = paths
                .iter()
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect();
            return Err(format!(
                "more than one slide image was found beside {} ({})",
                run.dir().display(),
                names.join(", ")
            ));
        }
    };
    let image = image.to_str().ok_or("the image's name is not text")?;
    let source = crate::server::open_uri(image).map_err(|e| e.to_string())?;
    let info = source.info();
    let level0 = info.levels.first().ok_or("the image has no levels")?;
    // Strict pixel-size priority: OME-XML / trusted scanner metadata first,
    // then scalefactors_json.json; never plain-TIFF XResolution alone.
    let plain_tiff = info
        .vendor
        .as_deref()
        .is_some_and(|v| v.eq_ignore_ascii_case("tiff") || v.eq_ignore_ascii_case("generic-tiff"));
    let trusted_mpp = (!plain_tiff).then_some(info.microns_per_pixel).flatten();
    run.set_image(level0.width, level0.height, trusted_mpp);
    let mpp_override = if plain_tiff || trusted_mpp.is_none() {
        Some(trusted_mpp.or_else(|| run.pixel_size_um().map(f64::from)))
    } else {
        None
    };
    drop(source);

    let cells = run.read()?;
    let without_outline = cells.without_outline;
    let uncounted_outlines = cells.uncounted_outlines;
    let mut d = Detections::new();
    cells.add_to(&mut d, &crate::db::now());
    let bytes = encode(&d, uri)?;
    let to = path.with_extension("cells");
    let part = path.with_extension("cells.part");
    std::fs::write(&part, &bytes).map_err(|e| format!("{}: {e}", part.display()))?;
    let tiles = match pack_with_mpp(image, uri, path, None, jobs, mpp_override) {
        Ok(t) => t,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    };
    std::fs::rename(&part, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    let genes = d.genes().map_or(0, |g| g.features().len());
    Ok((
        tiles,
        json!({
            "file": to, "bytes": bytes.len(), "cells": d.len(), "genes": genes,
            "without_outline": without_outline,
            "uncounted_outlines": uncounted_outlines,
        }),
    ))
}

/// The file for these cells, which have gene counts.
fn encode(d: &Detections, uri: &str) -> Result<Vec<u8>, String> {
    let genes = d.genes().ok_or("the cells have no gene counts")?;
    let whole = [
        d.encode_outlines_in_steps(STEPS),
        d.encode_values(),
        genes.encode_list(),
    ];
    let whole: Vec<Vec<u8>> = whole.par_iter().map(|b| gzip(b)).collect();
    let counts: Vec<Vec<u8>> = (0..genes.features().len())
        .into_par_iter()
        .map(|f| genes.encoded_counts(f).map(gzip))
        .collect::<Option<_>>()
        .ok_or("the counts are not all here")?;
    let header = Header {
        uri: uri.to_owned(),
        cells: d.len(),
        outlines: whole[0].len(),
        values: whole[1].len(),
        genes: whole[2].len(),
        counts: counts.iter().map(Vec::len).collect(),
    };
    let head = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&(head.len() as u32).to_le_bytes());
    out.extend_from_slice(&head);
    for part in whole.iter().chain(&counts) {
        out.extend_from_slice(part);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::sync::Arc;

    use patina_core::genes::Genes;

    use super::*;

    struct DecodedParts {
        header: Header,
        outlines: Vec<u8>,
        values: Vec<u8>,
        list: Vec<u8>,
        counts: Vec<Vec<u8>>,
    }

    fn decode_parts(path: &Path) -> DecodedParts {
        let b = std::fs::read(path).unwrap();
        assert_eq!(&b[..4], MAGIC);
        let n = u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
        let header: Header = serde_json::from_slice(&b[8..8 + n]).unwrap();
        let mut rest = &b[8 + n..];
        let mut part = |len: usize| {
            let (one, after) = rest.split_at(len);
            rest = after;
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(one)
                .read_to_end(&mut out)
                .unwrap();
            out
        };
        let outlines = part(header.outlines);
        let values = part(header.values);
        let list = part(header.genes);
        let counts: Vec<Vec<u8>> = header.counts.iter().map(|n| part(*n)).collect();
        assert!(rest.is_empty());
        DecodedParts {
            header,
            outlines,
            values,
            list,
            counts,
        }
    }

    /// As a browser reads it: the outlines, the list, and one gene.
    #[test]
    fn a_run_is_packed_so_that_each_gene_can_be_read_on_its_own() {
        let run = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../patina-analysis/tests/fixtures/xenium-run");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.pack");
        let (tiles, report) = pack_run(&run, "https://x/a.zip#{b}", &path, 2).unwrap();
        assert!(path.exists() && tiles.tiles > 0);
        assert_eq!(report["cells"], 4);
        assert_eq!(report["genes"], 3);
        let cells_path = dir.path().join("a.cells");
        let p = decode_parts(&cells_path);
        assert_eq!(
            report["bytes"],
            std::fs::metadata(&cells_path).unwrap().len()
        );
        assert_eq!(p.header.uri, "https://x/a.zip#{b}");
        assert!(!p.values.is_empty());

        let mut d = Detections::decode(&p.outlines).unwrap();
        assert_eq!(d.len(), 4);
        assert_eq!(d.centroid(1).map(f32::round), [300., 100.]);
        let list = Genes::decode_list(&p.list).unwrap();
        let epcam = list.find("EPCAM").unwrap();
        assert!(d.set_genes(Arc::new(list)));
        let name = d.show_gene_from(epcam, &p.counts[epcam]).unwrap();
        let c = d.column_index(&name).unwrap();
        let of: Vec<f32> = (0..4).map(|i| d.value(i, c)).collect();
        assert_eq!(of, [12., 0., 3., 0.]);
    }

    /// A Space Ranger 4+ Visium HD run packs its RGB H&E image and cells,
    /// keeping unmatched outlines as no counts (`NaN`) rather than zero.
    #[test]
    fn a_visium_hd_run_is_packed_keeping_uncounted_outlines_and_pixel_size() {
        let run = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../patina-analysis/tests/fixtures/visium-hd-run");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.pack");
        let uri = "https://x/v_{tissue_image.btf=tissue_image.btf,outs/segmented_outputs/cell_segmentations.geojson=segmented_outputs.tar.gz#segmented_outputs/cell_segmentations.geojson}";
        let (tiles, report) = pack_run(&run, uri, &path, 2).unwrap();
        assert!(path.exists() && tiles.tiles > 0);
        assert_eq!(report["cells"], 5);
        assert_eq!(report["genes"], 5);
        assert_eq!(report["without_outline"], 1);
        assert_eq!(report["uncounted_outlines"], 1);

        // Tile pack holds an RGB H&E image with the trusted pixel size.
        let pack_bytes = std::fs::read(&path).unwrap();
        let n = u32::from_le_bytes(pack_bytes[4..8].try_into().unwrap()) as usize;
        let pack_head: crate::packs::Header =
            serde_json::from_slice(&pack_bytes[8..8 + n]).unwrap();
        assert_eq!(pack_head.per_tile, 1);
        assert!(pack_head.stats.is_none());
        assert!(pack_head.info.channels.is_rgb());
        let mpp = pack_head.info.microns_per_pixel.expect("pixel size");
        assert!(
            mpp < 1.0 && mpp > 0.1,
            "expected trusted sub-micron pixel size from OME-XML/scalefactors, got {mpp}"
        );

        let p = decode_parts(&dir.path().join("v.cells"));
        assert_eq!(p.header.uri, uri);
        assert_eq!(p.header.cells, 5);

        let mut d = Detections::decode(&p.outlines).unwrap();
        d.attach_values(&p.values).unwrap();
        assert_eq!(d.len(), 5);
        let tc = d.column_index("Transcripts").unwrap();
        assert_eq!(d.value(0, tc), 22.0);
        assert!(
            d.value(1, tc).is_nan(),
            "unmatched Visium HD outline must stay NaN (no counts) in values"
        );
        assert_eq!(d.value(4, tc), 0.0);

        let list = Genes::decode_list(&p.list).unwrap();
        let epcam = list.find("EPCAM").unwrap();
        assert!(d.set_genes(Arc::new(list)));
        let name = d.show_gene_from(epcam, &p.counts[epcam]).unwrap();
        let c = d.column_index(&name).unwrap();
        assert_eq!(d.value(0, c), 12.0);
        assert!(
            d.value(1, c).is_nan(),
            "unmatched Visium HD outline must stay NaN (no counts) when showing a gene"
        );
        assert_eq!(d.value(2, c), 3.0);
        assert_eq!(d.value(3, c), 0.0);
        assert_eq!(d.value(4, c), 0.0);
    }
}
