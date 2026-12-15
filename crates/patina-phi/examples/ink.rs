//! `cargo run -p patina-phi --example ink -- OVERVIEW.png [OUT.png]`: the
//! boxes the overview ink pass finds on a saved overview (from `patina phi
//! images`), printed in its pixels and, with OUT.png, drawn on a copy.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(input) = args.first() else {
        eprintln!("usage: ink OVERVIEW.png [OUT.png]");
        std::process::exit(2);
    };
    let mut img = match image::open(input) {
        Ok(i) => i.to_rgb8(),
        Err(e) => {
            eprintln!("{input}: {e}");
            std::process::exit(1);
        }
    };
    let rgb = patina_phi::images::Rgb {
        width: img.width(),
        height: img.height(),
        pixels: img.as_raw().clone(),
    };
    let boxes = patina_phi::images::ink_regions(&rgb);
    eprintln!("{} ink boxes", boxes.len());
    for b in &boxes {
        println!("{b:?}");
    }
    let Some(out) = args.get(1) else { return };
    let (w, h) = (img.width(), img.height());
    let red = image::Rgb([255, 0, 0]);
    for b in &boxes {
        let [l, t, r, btm] = b.map(|v| v as u32);
        let (r, btm) = (r.min(w).max(l + 1) - 1, btm.min(h).max(t + 1) - 1);
        for x in l..=r {
            img.put_pixel(x, t, red);
            img.put_pixel(x, btm, red);
        }
        for y in t..=btm {
            img.put_pixel(l, y, red);
            img.put_pixel(r, y, red);
        }
    }
    if let Err(e) = img.save(out) {
        eprintln!("{out}: {e}");
        std::process::exit(1);
    }
}
