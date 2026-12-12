//! The server and the HTTP client agree: tiles read remotely decode to the
//! same size as the local source's.

use std::sync::Arc;

use patina_core::{SyntheticSource, TileData, TileKey, TileSource};

#[test]
fn remote_tiles_match_local() {
    let local = Arc::new(SyntheticSource::new(3000, 2000, 512));
    let mut slides = patina_server::Slides::default();
    slides.add("demo", local.clone());

    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    rt.spawn(async move {
        axum::serve(listener, patina_server::router(slides))
            .await
            .unwrap();
    });

    // A bare server URL opens the first slide.
    let remote = patina_remote::open(&format!("http://{addr}")).unwrap();
    assert_eq!(remote.info(), local.info());

    let key = TileKey::new(0, 5, 3);
    let t = pollster::block_on(remote.tile(key)).unwrap();
    let (_, _, w, h) = local.info().tile_bounds(key).unwrap();
    assert_eq!((t.width, t.height), (w, h));
    let TileData::Encoded { bytes, .. } = &t.data else {
        panic!("remote tiles should stay encoded");
    };
    let img = image::load_from_memory(bytes).unwrap();
    assert_eq!((img.width(), img.height()), (w, h));

    // Second read comes from the client's cache.
    pollster::block_on(remote.tile(key)).unwrap();
    let st = remote.cache_stats().unwrap();
    assert_eq!((st.hits, st.misses), (1, 1));

    assert!(pollster::block_on(remote.tile(TileKey::new(0, 99, 0))).is_err());
}
