//! The cells and gene counts of a Xenium run in one file, for a view-only
//! site (`docs/view-only.md`, "Xenium runs"). `patina-server pack-tiles`
//! writes it beside the run's tile pack.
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

use crate::packs::{Packed, pack};

const MAGIC: &[u8; 4] = b"PCP1";

/// How finely outlines are kept: sixteenths of a pixel. A Xenium pixel is
/// 0.2 µm, so this moves nothing that can be seen, and it takes a third off
/// what a phone downloads.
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

/// Pack the Xenium run in `folder`, as the image `uri`: its tiles to `path`
/// and its cells beside them, as `.cells`. Every level is packed, because no
/// tile server can make one later.
pub fn pack_run(
    folder: &Path,
    uri: &str,
    path: &Path,
    jobs: usize,
) -> Result<(Packed, Value), String> {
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
        let b = std::fs::read(dir.path().join("a.cells")).unwrap();
        assert_eq!(report["bytes"], b.len());
        assert_eq!(&b[..4], MAGIC);
        let n = u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
        let h: Header = serde_json::from_slice(&b[8..8 + n]).unwrap();
        assert_eq!(h.uri, "https://x/a.zip#{b}");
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
        let (outlines, values, list) = (part(h.outlines), part(h.values), part(h.genes));
        let counts: Vec<Vec<u8>> = h.counts.iter().map(|n| part(*n)).collect();
        assert!(rest.is_empty());
        assert!(!values.is_empty());

        let mut d = Detections::decode(&outlines).unwrap();
        assert_eq!(d.len(), 4);
        assert_eq!(d.centroid(1).map(f32::round), [300., 100.]);
        let list = Genes::decode_list(&list).unwrap();
        let epcam = list.find("EPCAM").unwrap();
        assert!(d.set_genes(Arc::new(list)));
        let name = d.show_gene_from(epcam, &counts[epcam]).unwrap();
        let c = d.column_index(&name).unwrap();
        let of: Vec<f32> = (0..4).map(|i| d.value(i, c)).collect();
        assert_eq!(of, [12., 0., 3., 0.]);
    }
}
