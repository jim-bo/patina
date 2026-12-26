//! Describe tiles with a pathology network, to compare with PyTorch:
//!
//!     cargo run --release -p patina-analysis --example embed_tiles -- \
//!         weights.bin 512 tiles.rgb out.f32
//!
//! `tiles.rgb` holds tiles of 512 x 512 pixels, one after another, a byte for
//! each of red, green and blue. `out.f32` gets the numbers of each.

use patina_analysis::embed::TileEncoder;
use patina_analysis::timm::Timm;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [weights, side, tiles, out] = args.as_slice() else {
        return Err("usage: embed_tiles WEIGHTS SIDE TILES OUT".into());
    };
    let side: usize = side.parse().map_err(|_| "SIDE is a number of pixels")?;
    let net = Timm::load("network", std::path::Path::new(weights), side)?;
    let bytes = std::fs::read(tiles).map_err(|e| format!("{tiles}: {e}"))?;
    let pixels: Vec<f32> = bytes.iter().map(|b| f32::from(*b)).collect();
    let n = pixels.len() / (side * side * 3);
    let t = std::time::Instant::now();
    let found = net.encode(&pixels, n)?;
    let s = t.elapsed().as_secs_f64();
    eprintln!("{n} tiles of {} numbers in {s:.1} s", net.dim());
    let bytes: Vec<u8> = found.iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(out, bytes).map_err(|e| format!("{out}: {e}"))
}
