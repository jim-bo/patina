//! `cargo run -p patina-phi --example ink -- OVERVIEW.png UM_PER_PX [OUT.png]`:
//! the marks the overview ink pass finds on a saved overview (from `patina
//! phi images`) whose pixels are UM_PER_PX micrometres, printed with their
//! class and size and, with OUT.png, drawn on a copy (specks yellow, pen
//! marks red, possible writing green).
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(input), Some(um)) = (
        args.first(),
        args.get(1).and_then(|u| u.parse::<f64>().ok()),
    ) else {
        eprintln!("usage: ink OVERVIEW.png UM_PER_PX [OUT.png]");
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
    let marks = patina_phi::ink::ink_marks(&rgb, um);
    eprintln!("{} marks", marks.len());
    for m in &marks {
        println!(
            "{} {:.1} x {:.1} mm{} at {:?}",
            m.class.as_str(),
            m.size_mm[0],
            m.size_mm[1],
            if m.ring { " (ring)" } else { "" },
            m.bbox
        );
    }
    let Some(out) = args.get(2) else { return };
    let (w, h) = (img.width(), img.height());
    for m in &marks {
        let colour = image::Rgb(match m.class {
            patina_phi::ink::InkClass::Speck => [230, 200, 0],
            patina_phi::ink::InkClass::PenMark => [255, 0, 0],
            patina_phi::ink::InkClass::Writing => [0, 200, 0],
        });
        let [l, t, r, btm] = m.bbox.map(|v| v as u32);
        let (r, btm) = (r.min(w).max(l + 1) - 1, btm.min(h).max(t + 1) - 1);
        for x in l..=r {
            img.put_pixel(x, t, colour);
            img.put_pixel(x, btm, colour);
        }
        for y in t..=btm {
            img.put_pixel(l, y, colour);
            img.put_pixel(r, y, colour);
        }
    }
    if let Err(e) = img.save(out) {
        eprintln!("{out}: {e}");
        std::process::exit(1);
    }
}
