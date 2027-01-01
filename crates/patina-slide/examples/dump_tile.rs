//! Write one tile of a slide as raw bytes, for comparing readers.
//!
//!     cargo run -p patina-slide --example dump_tile -- SLIDE LEVEL COL ROW OUT
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let [_, path, level, col, row, out] = &a[..] else {
        eprintln!("usage: dump_tile SLIDE LEVEL COL ROW OUT");
        std::process::exit(2);
    };
    let slide = patina_slide::open(path).expect("open");
    eprintln!("{:#?}", slide.info());
    let key = patina_types::TileKey::new(
        level.parse().unwrap(),
        col.parse().unwrap(),
        row.parse().unwrap(),
    );
    let tile = pollster::block_on(slide.tile(key)).expect("tile");
    let bytes = match tile.data {
        patina_types::TileData::Rgba8(px) => px,
        patina_types::TileData::Channels { planes, .. } => planes.concat(),
        patina_types::TileData::Encoded { bytes, .. } => bytes,
    };
    eprintln!("{}x{}, {} bytes", tile.width, tile.height, bytes.len());
    std::fs::write(out, bytes).expect("write");
}
