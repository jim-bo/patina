//! Reads a real slide when `PATINA_TEST_SLIDE` points at one. CI downloads
//! OpenSlide's public `CMU-1-Small-Region.svs` and sets the variable; locally
//! the test is skipped when the variable is unset.

use patina_types::{TileData, TileKey};

fn slide_path() -> Option<std::path::PathBuf> {
    match std::env::var_os("PATINA_TEST_SLIDE") {
        Some(p) => Some(p.into()),
        None => {
            eprintln!("PATINA_TEST_SLIDE not set; skipping real-slide test");
            None
        }
    }
}

#[test]
fn opens_slide_and_reads_tiles() {
    let Some(path) = slide_path() else { return };
    let source = patina_slide::open(&path).expect("open slide");
    let info = source.info().clone();
    eprintln!("{info:#?}");

    assert!(info.width() > 0 && info.height() > 0);
    assert_eq!(info.levels[0].downsample, 1.0);
    for pair in info.levels.windows(2) {
        assert!(pair[1].downsample > pair[0].downsample);
    }

    // First tile and the bottom-right edge tile of every level.
    for level in 0..info.levels.len() as u32 {
        let (cols, rows) = info.tile_grid(level).unwrap();
        for key in [
            TileKey::new(level, 0, 0),
            TileKey::new(level, cols - 1, rows - 1),
        ] {
            let tile = pollster::block_on(source.tile(key)).expect("read tile");
            let (_, _, w, h) = info.tile_bounds(key).unwrap();
            assert_eq!((tile.width, tile.height), (w, h), "{key:?}");
            let TileData::Rgba8(px) = &tile.data else {
                panic!("expected decoded pixels");
            };
            assert_eq!(px.len(), w as usize * h as usize * 4);
            // Not a blank tile: some pixel differs from the first.
            assert!(px.chunks(4).any(|p| p != &px[..4]), "{key:?} is uniform");
        }
    }

    // Past the grid is an error, not a panic.
    let (cols, _) = info.tile_grid(0).unwrap();
    assert!(pollster::block_on(source.tile(TileKey::new(0, cols, 0))).is_err());
}
