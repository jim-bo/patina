//! Run the network a tissue classifier learns from on one image, to compare
//! with Hugging Face's transformers:
//!
//!     cargo run --release -p patina-analysis --example embed_image -- \
//!         dinov2-small.safetensors image.png out.f32
//!
//! `out.f32` holds little-endian numbers, row by row of patches.

use patina_analysis::dinov2::Dinov2;
use patina_core::pixel_classifier::{Encoder, Rgb};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [weights, image, out] = args.as_slice() else {
        return Err("usage: embed_image WEIGHTS IMAGE OUT".into());
    };
    let img = image::open(image).map_err(|e| e.to_string())?.to_rgb8();
    let img = Rgb {
        width: img.width() as usize,
        height: img.height() as usize,
        pixels: img.as_raw(),
    };
    let net = Dinov2::load("dinov2-small", std::path::Path::new(weights))?;
    let t = std::time::Instant::now();
    let r = net.embed(&img, &|_, _| true)?;
    eprintln!(
        "{} x {} patches of {} in {:.1} s",
        r.cols,
        r.rows,
        r.dim,
        t.elapsed().as_secs_f64()
    );
    let bytes: Vec<u8> = r.data.iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(out, bytes).map_err(|e| e.to_string())
}
