//! Writes two made-up scans of one made-up patient, for browser checks: a CT
//! with outlines of two structures of one name, and a PET of another study.
//! And one body scanned on two dates, to look for a finding on the later CT.
//!
//!     cargo run -p patina-radiology --example made_up_scans -- FOLDER

use patina_radiology::testing::{Phantom, write_named_mask, write_phantom};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args().nth(1).ok_or("give a folder")?;
    let dir = std::path::Path::new(&folder);
    let ct = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(&dir.join("ct"), &ct)?;
    let twins = ["Trachea and bronchus"; 2];
    write_named_mask(&dir.join("ct/outlines.dcm"), &ct, "MANUAL", twins)?;
    let pet = Phantom {
        study_uid: "1.2.826.0.1.3680043.10.1235".into(),
        series_uid: "1.2.826.0.1.3680043.10.1235.1".into(),
        modality: "PT".into(),
        pet_slope: Some(0.4),
        units: Some("BQML".into()),
        ..ct
    };
    write_phantom(&dir.join("pet"), &pet)?;
    // 40 slices of 4 mm, and 74 days later 80 of 2 mm.
    for (name, slices, size, mm, uid, date) in [
        (
            "first",
            40,
            64,
            4.0,
            "1.2.826.0.1.3680043.10.1236",
            "20261221",
        ),
        (
            "later",
            80,
            128,
            2.0,
            "1.2.826.0.1.3680043.10.1237",
            "20270305",
        ),
    ] {
        let scan = Phantom {
            slices,
            size,
            spacing_mm: mm,
            thickness_mm: mm,
            pixel_mm: Some(mm),
            study_uid: uid.into(),
            series_uid: format!("{uid}.1"),
            frame_of_reference: format!("{uid}.5"),
            study_date: date.into(),
            ..Phantom::default()
        };
        write_phantom(&dir.join(name), &scan)?;
    }
    Ok(())
}
