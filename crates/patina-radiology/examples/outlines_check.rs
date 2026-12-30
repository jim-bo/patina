//! Whether published outlines go on the scans a list says they are of, read
//! from the Imaging Data Commons as the apps read them:
//!
//!   cut -f1,2,3 SAMPLE | cargo run --release -p patina-radiology --example outlines_check
//!
//! Each line on standard input is a scan and a file of outlines, each a source
//! such as `idc:<CRDC series UUID>`, and a label to print. The scan is tried in
//! each of IDC's buckets. Prints the label, `ok` or `bad`, then what the file
//! holds or why it can't be shown.
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    use std::io::BufRead;
    use std::sync::Mutex;

    use patina_radiology::{IdcSource, Published, SeriesSource};

    let check = |scan: &str, outlines: &str| -> Result<String, String> {
        let named = |s: &str| IdcSource::named(s).ok_or(format!("{s}: not a source"));
        let bytes = pollster::block_on(named(outlines)?.file()).map_err(|e| e.to_string())?;
        let read = Published::read(&bytes).map_err(|e| e.to_string())?;
        let uuid = scan.rsplit(':').next().unwrap_or(scan);
        let mut why = String::new();
        let mut all = Vec::new();
        for bucket in ["idc", "idc-nc", "idc-2"] {
            match pollster::block_on(named(&format!("{bucket}:{uuid}"))?.series()) {
                Ok(s) => {
                    all = s;
                    break;
                }
                Err(e) if why.is_empty() => why = format!("scan: {e}"),
                Err(_) => {}
            }
        }
        // The stack it names, or the largest, as the apps do.
        let series = all.iter().find(|s| s.series_instance_uid == read.series());
        let series = series.or(all.first()).ok_or(why)?;
        let n = series.slices.len();
        let placed = read.place_listed(series).map_err(|e| e.to_string())?;
        let on: Vec<String> = (placed.structures().iter())
            .map(|s| format!("{} {}", s.name, placed.slices(s.number).count()))
            .collect();
        let lost = placed.unplaced;
        Ok(format!("of {n} slices, {lost} off: {}", on.join(", ")))
    };
    let lines: Vec<String> = std::io::stdin()
        .lock()
        .lines()
        .map_while(Result::ok)
        .collect();
    let next = Mutex::new(lines.iter());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(l) = next.lock().ok().and_then(|mut n| n.next()) {
                    let mut f = l.split('\t');
                    let (Some(scan), Some(outlines)) = (f.next(), f.next()) else {
                        continue;
                    };
                    let label = f.next().unwrap_or("");
                    match check(scan, outlines) {
                        Ok(what) => println!("{label}\tok\t{outlines}\t{what}"),
                        Err(why) => println!("{label}\tbad\t{outlines}\t{why}"),
                    }
                }
            });
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn main() {}
