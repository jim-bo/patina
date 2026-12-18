//! N21: a truncated SVS said "unsupported format". It now says the file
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
