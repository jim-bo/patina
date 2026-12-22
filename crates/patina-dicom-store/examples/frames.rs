//! Read every frame of each file given, as stored and decoded, and render
//! the first: `cargo run -p patina-dicom-store --example frames -- FILE...`.

fn main() {
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("read");
        let i = match patina_dicom_store::identify(&bytes) {
            Ok(i) => i,
            Err(e) => {
                println!("{path}: {e}");
                continue;
            }
        };
        let n = i.frames.unwrap_or(1).max(1) as u32;
        let all: Vec<u32> = (1..=n).collect();
        let stored = patina_dicom_store::frames(&bytes, &all, true);
        let decoded = patina_dicom_store::frames(&bytes, &all, false);
        let jpeg = patina_dicom_store::rendered(&bytes, 1, false);
        // PATINA_DUMP=dir: write decoded frame 1, for comparing elsewhere.
        if let (Ok(dir), Ok(d)) = (std::env::var("PATINA_DUMP"), &decoded) {
            let name = path.rsplit('/').next().unwrap_or("frame");
            std::fs::write(format!("{dir}/{name}.raw"), &d.frames[0]).expect("write");
        }
        let size = |r: &Result<patina_dicom_store::Frames, _>| match r {
            Ok(f) => format!(
                "{} frames, {} bytes, {}",
                f.frames.len(),
                f.frames.iter().map(Vec::len).sum::<usize>(),
                f.transfer_syntax
            ),
            Err(e) => format!("error: {e}"),
        };
        println!(
            "{}\n  {}\n  stored:  {}\n  decoded: {}\n  jpeg:    {}",
            path.rsplit('/').next().unwrap_or(&path),
            i.transfer_syntax_uid,
            size(&stored),
            size(&decoded),
            match &jpeg {
                Ok(j) => format!("{} bytes", j.len()),
                Err(e) => format!("error: {e}"),
            }
        );
    }
}
