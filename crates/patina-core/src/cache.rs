//! A byte-budgeted LRU tile cache and a [`TileSource`] wrapper that uses it.
//!
//! Tiles are cached as the source returns them. Remote sources return encoded
//! JPEG or PNG bytes, so the cache holds the small form and the viewer decodes
//! on a worker thread. That keeps a few thousand tiles in a modest budget and
//! makes prefetching cheap.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::{ChannelStats, PatinaError, Result, SlideInfo, Tile, TileData, TileKey, TileSource};

/// Something with a size in bytes, for the cache budget.
pub trait Weigh {
    fn weight(&self) -> usize;
}

impl Weigh for Tile {
    fn weight(&self) -> usize {
        let payload = match &self.data {
            TileData::Rgba8(px) => px.len(),
            TileData::Encoded { bytes, .. } => bytes.len(),
            TileData::Channels { planes, .. } => planes.iter().map(Vec::len).sum(),
        };
        payload + std::mem::size_of::<Tile>()
    }
}

/// A least-recently-used map that evicts once the total weight of its values
/// passes a byte budget. Lookups and inserts are O(log n).
pub struct LruCache<K, V> {
    budget: usize,
    used: usize,
    tick: u64,
    entries: HashMap<K, (V, u64)>,
    order: BTreeMap<u64, K>,
    hits: u64,
    misses: u64,
}

impl<K: Eq + Hash + Clone, V: Weigh> LruCache<K, V> {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            budget: budget_bytes,
            used: 0,
            tick: 0,
            entries: HashMap::new(),
            order: BTreeMap::new(),
            hits: 0,
            misses: 0,
        }
    }

    fn touch(&mut self, key: &K) -> Option<&V> {
        self.tick += 1;
        let tick = self.tick;
        let (_, t) = self.entries.get_mut(key)?;
        self.order.remove(t);
        *t = tick;
        self.order.insert(tick, key.clone());
        self.entries.get(key).map(|(v, _)| v)
    }

    /// Look up a value and mark it as most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        if self.entries.contains_key(key) {
            self.hits += 1;
            self.touch(key)
        } else {
            self.misses += 1;
            None
        }
    }

    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Insert a value, then evict the least recently used entries until the
    /// cache fits its budget. A value larger than the whole budget is not
    /// stored.
    pub fn insert(&mut self, key: K, value: V) {
        self.remove(&key);
        let w = value.weight();
        if w > self.budget {
            return;
        }
        self.tick += 1;
        self.used += w;
        self.order.insert(self.tick, key.clone());
        self.entries.insert(key, (value, self.tick));
        self.fit();
    }

    /// Change the budget, and evict what no longer fits.
    pub fn set_budget(&mut self, budget_bytes: usize) {
        self.budget = budget_bytes;
        self.fit();
    }

    fn fit(&mut self) {
        while self.used > self.budget {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            if let Some((v, _)) = self.entries.remove(&oldest) {
                self.used -= v.weight();
            }
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let (v, t) = self.entries.remove(key)?;
        self.order.remove(&t);
        self.used -= v.weight();
        Some(v)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total weight of the cached values, in bytes.
    pub fn used_bytes(&self) -> usize {
        self.used
    }

    pub fn budget_bytes(&self) -> usize {
        self.budget
    }

    /// `(hits, misses)` since the cache was made.
    pub fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }
}

/// Cache statistics for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheStats {
    pub tiles: usize,
    pub used_bytes: usize,
    pub budget_bytes: usize,
    pub hits: u64,
    pub misses: u64,
}

/// Wraps any [`TileSource`] with an [`LruCache`] of its tiles.
///
/// Two callers asking for the same missing tile at once may both read it;
/// that is rare and harmless, and avoids holding the lock across a read.
pub struct CachedSource<S> {
    inner: S,
    cache: Mutex<LruCache<TileKey, Tile>>,
    /// Tiles read for some channels only, by tile and channel list. A
    /// remote multiplex tile has every channel at 2 bytes a pixel, so
    /// asking the source for the few on show saves most of the transfer.
    subsets: Mutex<LruCache<(TileKey, Vec<u32>), Tile>>,
}

impl<S: TileSource> CachedSource<S> {
    pub fn new(inner: S, budget_bytes: usize) -> Self {
        Self {
            inner,
            cache: Mutex::new(LruCache::new(budget_bytes)),
            subsets: Mutex::new(LruCache::new(budget_bytes / 4)),
        }
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }

    pub fn stats(&self) -> CacheStats {
        let c = self.cache.lock().expect("tile cache lock");
        let (hits, misses) = c.stats();
        CacheStats {
            tiles: c.len(),
            used_bytes: c.used_bytes(),
            budget_bytes: c.budget_bytes(),
            hits,
            misses,
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<S: TileSource> TileSource for CachedSource<S> {
    fn info(&self) -> &SlideInfo {
        self.inner.info()
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        if let Some(t) = self.cache.lock().expect("tile cache lock").get(&key) {
            return Ok(t.clone());
        }
        let tile = self.inner.tile(key).await?;
        self.cache
            .lock()
            .expect("tile cache lock")
            .insert(key, tile.clone());
        Ok(tile)
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        // A whole tile already here has every channel.
        let whole = self
            .cache
            .lock()
            .expect("tile cache lock")
            .get(&key)
            .cloned();
        if let Some(t) = whole {
            return keep_channels(t, channels);
        }
        let k = (key, channels.to_vec());
        if let Some(t) = self.subsets.lock().expect("tile cache lock").get(&k) {
            return Ok(t.clone());
        }
        let tile = self.inner.tile_channels(key, channels).await?;
        self.subsets
            .lock()
            .expect("tile cache lock")
            .insert(k, tile.clone());
        Ok(tile)
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        self.inner.associated(name).await
    }

    fn cache_stats(&self) -> Option<CacheStats> {
        Some(self.stats())
    }

    fn tile_url(&self, key: TileKey, channels: &[u32]) -> Option<String> {
        self.inner.tile_url(key, channels)
    }

    async fn precomputed_stats(&self) -> Option<Vec<ChannelStats>> {
        self.inner.precomputed_stats().await
    }
}

/// `tile` with only `channels`, in that order; RGB tiles come back whole.
fn keep_channels(mut tile: Tile, channels: &[u32]) -> Result<Tile> {
    if let TileData::Channels {
        channels: have,
        planes,
        ..
    } = &mut tile.data
    {
        let mut kept = Vec::with_capacity(channels.len());
        for want in channels {
            let i = have
                .iter()
                .position(|c| c == want)
                .ok_or_else(|| PatinaError::NotFound(format!("channel {want}")))?;
            kept.push(planes[i].clone());
        }
        *have = channels.to_vec();
        *planes = kept;
    }
    Ok(tile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntheticSource, TileFormat};

    struct Bytes(usize);
    impl Weigh for Bytes {
        fn weight(&self) -> usize {
            self.0
        }
    }

    #[test]
    fn evicts_least_recently_used_over_budget() {
        let mut c = LruCache::new(100);
        c.insert(1, Bytes(40));
        c.insert(2, Bytes(40));
        // Touch 1 so 2 becomes the oldest.
        assert!(c.get(&1).is_some());
        c.insert(3, Bytes(40));
        assert!(c.contains(&1) && !c.contains(&2) && c.contains(&3));
        assert_eq!(c.used_bytes(), 80);
    }

    #[test]
    fn replacing_a_key_updates_weight_and_oversized_values_are_skipped() {
        let mut c = LruCache::new(100);
        c.insert("a", Bytes(60));
        c.insert("a", Bytes(10));
        assert_eq!((c.len(), c.used_bytes()), (1, 10));
        c.insert("big", Bytes(500));
        assert!(!c.contains(&"big"));
        assert_eq!(c.used_bytes(), 10);
    }

    #[test]
    fn encoded_tiles_weigh_their_bytes() {
        let t = Tile {
            width: 512,
            height: 512,
            data: TileData::Encoded {
                format: TileFormat::Jpeg,
                bytes: vec![0; 30_000],
            },
        };
        assert!(t.weight() >= 30_000 && t.weight() < 31_000);
    }

    /// Counts whole-tile and some-channel reads of a source.
    struct Counting {
        inner: SyntheticSource,
        whole: std::sync::atomic::AtomicU32,
        some: std::sync::atomic::AtomicU32,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl TileSource for Counting {
        fn info(&self) -> &SlideInfo {
            self.inner.info()
        }
        async fn tile(&self, key: TileKey) -> Result<Tile> {
            self.whole
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.inner.tile(key).await
        }
        async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
            self.some.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.inner.tile_channels(key, channels).await
        }
        async fn associated(&self, name: &str) -> Result<Tile> {
            self.inner.associated(name).await
        }
    }

    #[test]
    fn some_channels_are_asked_of_the_source_and_cached() {
        use std::sync::atomic::Ordering::Relaxed;
        let s = CachedSource::new(
            Counting {
                inner: SyntheticSource::demo_multiplex(),
                whole: 0.into(),
                some: 0.into(),
            },
            64 << 20,
        );
        let k = TileKey::new(s.info().coarsest_level(), 0, 0);
        let a = pollster::block_on(s.tile_channels(k, &[0, 2])).unwrap();
        let b = pollster::block_on(s.tile_channels(k, &[0, 2])).unwrap();
        assert_eq!(a, b);
        let TileData::Channels {
            channels, planes, ..
        } = &a.data
        else {
            panic!("a channel tile")
        };
        assert_eq!((channels.as_slice(), planes.len()), (&[0, 2][..], 2));
        // Asked of the source once, and never as a whole tile.
        assert_eq!(
            (s.inner().whole.load(Relaxed), s.inner().some.load(Relaxed)),
            (0, 1)
        );
        // A whole tile read since serves any channels from the cache.
        let whole = pollster::block_on(s.tile(k)).unwrap();
        let c = pollster::block_on(s.tile_channels(k, &[1])).unwrap();
        assert_eq!(s.inner().some.load(Relaxed), 1);
        let (TileData::Channels { planes: all, .. }, TileData::Channels { planes: one, .. }) =
            (&whole.data, &c.data)
        else {
            panic!("channel tiles")
        };
        assert_eq!(one[0], all[1]);
    }

    #[test]
    fn cached_source_serves_repeat_reads_from_cache() {
        let s = CachedSource::new(SyntheticSource::new(2048, 2048, 256), 64 << 20);
        let k = TileKey::new(0, 1, 1);
        let a = pollster::block_on(s.tile(k)).unwrap();
        let b = pollster::block_on(s.tile(k)).unwrap();
        assert_eq!(a, b);
        let st = s.stats();
        assert_eq!((st.tiles, st.hits, st.misses), (1, 1, 1));
    }
}
