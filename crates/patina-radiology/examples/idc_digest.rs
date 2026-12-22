//! The desktop decoders' digest of every slice of an IDC series, one line
//! each, for e2e/radiology/idc-browser.mjs to compare the browser's with:
//!
//!   cargo run -p patina-radiology --example idc_digest -- <folder of DICOM files>
//!
//! It goes through `scan` and files on
//! disk, so listing, sorting and decoding are all checked.
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    use patina_radiology::{Values, decode_slice, scan, testing::fnv1a};
    let dir = std::env::args().nth(1).expect("a folder of DICOM files");
    let series = scan(std::path::Path::new(&dir)).expect("scan");
    let s = &series[0];
    for (i, slice) in s.slices.iter().enumerate() {
        let d = match decode_slice(s, i).expect("decode").values {
            Values::I16(v) => fnv1a(v.iter().flat_map(|x| x.to_le_bytes())),
            Values::F32(v) => fnv1a(v.iter().flat_map(|x| x.to_le_bytes())),
        };
        println!("{} {d:016x}", slice.sop_instance_uid);
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}
