//! Foundational imaging, geometry, tile-source, transform and progress types
//! shared across Patina crates.
//!
//! Kept free of domain/workflow models (`patina-core`) and heavy ML or
//! file-format dependencies so low-level crates (`patina-slide`,
//! `patina-register`) do not rebuild when project, workflow, clinical or
//! detection models change. Pure Rust, compiles for `wasm32-unknown-unknown`.

pub mod cache;
pub mod channels;
pub mod display;
pub mod error;
pub mod histogram;
pub mod image;
pub mod markers;
pub mod progress;
pub mod source;
pub mod synthetic;
pub mod time;
pub mod transform;
pub mod viewport;

pub use cache::{CacheStats, CachedSource, LruCache, Weigh};
pub use channels::{
    ChannelCard, ChannelDisplay, ChannelInfo, Channels, Evidence, PixelType, StainRecord,
    composite, hidden_channels, hidden_note, is_mask_channel,
};
pub use display::DisplayAdjust;
pub use error::{PatinaError, Result};
pub use histogram::{ChannelStats, RangePreset, channel_stats, stats_level};
pub use progress::{CANCELLED, Progress};
pub use source::{LevelInfo, SlideInfo, Tile, TileData, TileFormat, TileKey, TileSource, WithInfo};
pub use synthetic::{SYNTHETIC_URI, SyntheticCell, SyntheticSource};
pub use transform::{DisplacementField, PointPair, RegistrationStatus, Transform};
pub use viewport::{Rect, Vec2, Viewport, VisibleTile};

use std::cmp::Ordering;

/// `Send + Sync` on native targets and nothing on wasm32, where futures and
/// handles are single-threaded.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSendSync: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> MaybeSendSync for T {}

/// `Send + Sync` on native targets and nothing on wasm32, where futures and
/// handles are single-threaded.
#[cfg(target_arch = "wasm32")]
pub trait MaybeSendSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSendSync for T {}

/// Compare names so `slide-2` sorts before `slide-10`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = a.peek().copied().filter(char::is_ascii_digit) {
                    na.push(c);
                    a.next();
                }
                let mut nb = String::new();
                while let Some(c) = b.peek().copied().filter(char::is_ascii_digit) {
                    nb.push(c);
                    b.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}
