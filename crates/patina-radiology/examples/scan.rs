//! `cargo run -p patina-radiology --example scan -- <file or folder>`:
//! list the series found, decode every slice of the first and time it.

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: scan <file or folder>");
    let series =
        patina_radiology::scan(std::path::Path::new(&path)).unwrap_or_else(|e| panic!("{e}"));
    for s in &series {
        println!(
            "{} | {}x{} px {:?} mm, spacing {:?} mm, skipped {}, window {:?}",
            s.label(),
            s.cols,
            s.rows,
            s.pixel_spacing,
            s.slice_spacing,
            s.skipped,
            s.default_window()
        );
    }
    let s = &series[0];
    let t = std::time::Instant::now();
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for k in 0..s.slices.len() {
        let p = patina_radiology::decode_slice(s, k).unwrap_or_else(|e| panic!("slice {k}: {e}"));
        let (a, b) = p.percentiles(0.0, 1.0);
        lo = lo.min(a);
        hi = hi.max(b);
    }
    println!(
        "decoded {} slices in {:.0} ms; values {lo} to {hi}; z {:.1} to {:.1}",
        s.slices.len(),
        t.elapsed().as_secs_f64() * 1000.0,
        s.slices[0].location,
        s.slices.last().unwrap().location
    );
}
