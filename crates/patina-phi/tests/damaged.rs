//! Damaged slides. N21: a truncated SVS said "unsupported format". It now says the file
//! may be damaged or truncated. (Here because this crate writes TIFFs.)

use patina_phi::synth::{Page, Tag, write_tiff};

#[test]
fn a_cut_short_svs_says_so() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a.svs");
    let desc = "Aperio Image Library v10.0.51\r\n512x512 [0,0 512x512] (256x256) JPEG/RGB Q=30|AppMag = 20|MPP = 0.4990";
    let mut page = Page::grey(512, 512, vec![Tag::Ascii(270, desc.into())]);
    page.tile = Some(256);
    write_tiff(&p, &[page]).unwrap();
    assert!(patina_slide::open(&p).is_ok());
    let full = std::fs::read(&p).unwrap();
    for cut in [100, full.len() / 2] {
        std::fs::write(&p, &full[..cut]).unwrap();
        let e = patina_slide::open(&p).err().unwrap().to_string();
        assert!(e.contains("damaged or truncated"), "{cut}: {e}");
    }
    // Not a TIFF at all: still a format nobody reads.
    std::fs::write(&p, b"#!/bin/sh\n").unwrap();
    let e = patina_slide::open(&p).err().unwrap().to_string();
    assert!(!e.contains("truncated"), "{e}");
}

/// #588: a part of the slide that can't be read was taken for empty glass.
#[test]
fn an_unreadable_part_is_not_taken_for_glass() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a.svs");
    patina_phi::synth::tissue_slide(&p, 512, 200.0, true, 8.0).unwrap();
    let rules = patina_phi::Rules::default_rules();
    let kinds = || {
        let options = patina_phi::Options {
            rules: &rules,
            reader: None,
            overview: true,
        };
        let r = patina_phi::check_with(&p, &options);
        r.findings.into_iter().map(|f| f.kind).collect::<Vec<_>>()
    };
    let qc = || patina_phi::qc::check_path(&p, &Default::default());
    assert!(!kinds().contains(&"overview-unread".to_owned()));
    assert!(qc().is_ok());

    let whole = std::fs::read(&p).unwrap();
    let broken = |find: &[u8], put: &[u8]| {
        let mut file = whole.clone();
        let at = file.windows(find.len()).position(|w| w == find).unwrap();
        file[at..at + put.len()].copy_from_slice(put);
        std::fs::write(&p, file).unwrap();
        (kinds(), qc().unwrap_err())
    };
    // The slide opens, but its tiles don't decode: the compression tag
    // (259, one short) says JPEG and the tiles are not.
    let (found, e) = broken(
        &[3, 1, 3, 0, 1, 0, 0, 0, 1, 0],
        &[3, 1, 3, 0, 1, 0, 0, 0, 7, 0],
    );
    assert!(found.contains(&"overview-unread".to_owned()), "{found:?}");
    assert!(
        e.contains("parts of the slide's image can't be read"),
        "{e}"
    );

    // It doesn't open: the second of four tiles is past the file's end.
    let offsets: Vec<u8> = (0..4u32)
        .flat_map(|i| (8 + i * 256 * 256 * 3).to_le_bytes())
        .collect();
    let mut past = offsets.clone();
    past[4..8].copy_from_slice(&(whole.len() as u32 - 16).to_le_bytes());
    let (found, _) = broken(&offsets, &past);
    assert!(found.contains(&"overview-unread".to_owned()), "{found:?}");
}
