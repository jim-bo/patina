//! Draw one picture of a saved alignment (see `patina_register::picture`).
//!
//! ```sh
//! cargo run --release -p patina-register --example picture -- \
//!     fixed.ome.tif moving.ome.tif transform.json out.ppm
//! ```

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [fixed, moving, transform, out] = args.as_slice() else {
        eprintln!("usage: picture FIXED MOVING TRANSFORM.json OUT.ppm");
        std::process::exit(2);
    };
    let fixed = patina_slide::open(fixed)?;
    let moving = patina_slide::open(moving)?;
    let transform = serde_json::from_str(&std::fs::read_to_string(transform)?)?;
    let p = patina_register::picture::picture(fixed, moving, &transform)?;
    let mut data = format!("P6\n{} {}\n255\n", p.width, p.height).into_bytes();
    data.extend(&p.rgb);
    std::fs::write(out, data)?;
    println!("{} of {} places matched", p.matched, p.sampled);
    for q in &p.places {
        println!("{:?} {:?}", q.at, q.check.map(|c| c.error));
    }
    Ok(())
}
