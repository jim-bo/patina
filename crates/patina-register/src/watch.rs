//! A slide that can no longer be read once the work on it is cancelled, so
//! that a registration stops wherever it is.

use async_trait::async_trait;
use patina_types::progress::{CANCELLED, Progress};
use patina_types::{ChannelStats, PatinaError, SlideInfo, Tile, TileKey, TileSource};

pub(crate) struct Watched<'a> {
    pub source: &'a dyn TileSource,
    pub progress: &'a Progress,
}

/// An error once the work is cancelled.
pub(crate) fn go_on(progress: &Progress) -> Result<(), PatinaError> {
    if progress.cancelled() {
        Err(PatinaError::Backend(CANCELLED.into()))
    } else {
        Ok(())
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl TileSource for Watched<'_> {
    fn info(&self) -> &SlideInfo {
        self.source.info()
    }

    async fn tile(&self, key: TileKey) -> Result<Tile, PatinaError> {
        go_on(self.progress)?;
        self.source.tile(key).await
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile, PatinaError> {
        go_on(self.progress)?;
        self.source.tile_channels(key, channels).await
    }

    async fn associated(&self, name: &str) -> Result<Tile, PatinaError> {
        self.source.associated(name).await
    }

    async fn precomputed_stats(&self) -> Option<Vec<ChannelStats>> {
        self.source.precomputed_stats().await
    }
}
