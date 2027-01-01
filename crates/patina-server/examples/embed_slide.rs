//! Describe the tissue of a slide in numbers, without a server, to compare
//! with other programs:
//!
//!     cargo run --release -p patina-server --example embed_slide -- \
//!         dinov2-small.safetensors slide.svs out.h5 [microns per pixel [tiles]]
//!
//! In place of the weights it takes a model's card, a .json file.

use std::path::Path;

use patina_analysis::ModelCard;
use patina_analysis::dinov2::Dinov2;
use patina_analysis::embed::{Params, TileEncoder, embed};
use patina_analysis::timm::{self, Timm};
use patina_core::Progress;
use serde_json::json;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [weights, slide, out, rest @ ..] = args.as_slice() else {
        return Err("usage: embed_slide WEIGHTS SLIDE OUT [MICRONS PER PIXEL [TILES]]".into());
    };
    let um = rest.first().map(|s| s.parse::<f64>()).transpose();
    let um = um.map_err(|e| e.to_string())?;
    let tiles = rest.get(1).map(|s| s.parse::<u64>()).transpose();
    let tiles = tiles.map_err(|e| e.to_string())?;
    let params = Params::from_value(&json!({ "pixel_size_um": um, "tiles": tiles }))?;
    let net: Box<dyn TileEncoder> = if weights.ends_with(".json") {
        let card = ModelCard::read(Path::new(weights))?;
        match card.kind.as_str() {
            timm::KIND => Box::new(Timm::load_card(&card)?),
            _ => Box::new(Dinov2::load_card(&card)?),
        }
    } else {
        Box::new(Dinov2::load("dinov2-small", Path::new(weights))?)
    };
    let source = patina_slide::open(slide).map_err(|e| e.to_string())?;
    let t = std::time::Instant::now();
    let r = embed(source.as_ref(), net.as_ref(), &params, &Progress::new())?;
    let s = t.elapsed().as_secs_f64();
    let n = r.coords.len();
    eprintln!("{n} tiles of {} numbers in {s:.1} s", r.dim);
    r.save(Path::new(out), "slide", "public")
}
