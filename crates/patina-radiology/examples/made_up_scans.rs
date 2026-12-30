//! Writes two made-up scans of one made-up patient, for browser checks: a CT
//! with outlines of two structures of one name, and a PET of another study.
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
    Ok(())
}
