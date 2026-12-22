//! The headers of one IDC series as JSON, for `IdcSource::with_index`: a
//! page that has them shows its first slice without reading every file's
//! header first.
//!
//!   cargo run -p patina-radiology --example idc_index -- <CRDC series UUID> > headers.json
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    let uuid = std::env::args().nth(1).expect("a CRDC series UUID");
    let source = patina_radiology::IdcSource::new(&uuid);
    let headers = pollster::block_on(source.headers()).expect("reading the bucket");
    println!(
        "{}",
        serde_json::to_string(&headers).expect("headers as JSON")
    );
}

#[cfg(target_arch = "wasm32")]
fn main() {}
