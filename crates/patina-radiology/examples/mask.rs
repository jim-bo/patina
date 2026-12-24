//! What a published mask or RTSTRUCT holds, on the scan it was drawn on:
//!
//!   cargo run -p patina-radiology --example mask -- MASK.dcm SCAN_FOLDER [SLICE...]
//!
//! With slices (from 0) it also prints the edges on each, a line of JSON for each.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use patina_radiology::{Published, scan};
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mask, folder, rest @ ..] = args.as_slice() else {
        return Err("usage: mask MASK.dcm SCAN_FOLDER [SLICE...]".into());
    };
    let seg = Published::read(&std::fs::read(mask)?)?;
    let all = scan(std::path::Path::new(folder))?;
    let series = all
        .iter()
        .find(|s| s.series_instance_uid == seg.series())
        .ok_or("the scan it was drawn on is not in that folder")?;
    let placed = seg.place(series)?;
    for s in placed.structures() {
        eprintln!(
            "{} {:?} ({}): {} slices, most on slice {:?}",
            s.number,
            s.name,
            s.made,
            placed.slices(s.number).count(),
            placed.best_slice(s.number)
        );
    }
    eprintln!("{} on no slice", placed.unplaced);
    for k in rest {
        let k: usize = k.parse()?;
        let edges: std::collections::BTreeMap<u16, _> = placed
            .structures()
            .iter()
            .map(|s| (s.number, placed.outlines(k, s.number)))
            .collect();
        println!("{}", serde_json::to_string(&edges)?);
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {}
