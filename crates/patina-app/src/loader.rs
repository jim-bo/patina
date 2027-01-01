//! Loads tiles off the UI thread.
//!
//! Each frame the viewer hands over the tiles it is missing, most important
//! first, with [`TileLoader::set_wanted`]. That replaces the previous list, so
//! tiles that scrolled away before a worker reached them are never read.
//! The list holds the visible tiles first and the prefetch ring after them.
//! Workers read each tile and decode it, with mipmaps, so the UI thread only
//! uploads. Finished tiles come back through [`TileLoader::drain`], and the
//! workers ask egui for a repaint whenever one lands.
//!
//! Multichannel tiles come back as channel planes for the GPU to blend
//! ([`TileImage::Channels`]), so only a change to the set of visible
//! channels needs new reads; colours, ranges and gamma do not.

use std::sync::Arc;

use patina_core::{ChannelDisplay, PatinaError, TileKey, TileSource};

use crate::decode::{TileImage, decode_for_gpu};

/// A finished tile: its key, the display generation it was read for
/// (see [`TileLoader::set_displays`]) and the pixels or an error.
pub type Loaded = (TileKey, u64, Result<TileImage, TileError>);

/// What kept a tile from being shown, as far as the error's type tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileFault {
    /// Reading it failed: a damaged file, or a store out of reach.
    Read,
    /// It was read, but its picture could not be decoded.
    Decode,
    Unsupported,
    Missing,
    SignedOut,
    Refused,
}

/// A tile that could not be shown: the kind of fault, which decides what the
/// person is told ([`TileError::advice`]), and the technical words.
#[derive(Debug, Clone)]
pub struct TileError {
    pub fault: TileFault,
    pub detail: String,
}

impl TileError {
    /// What is wrong and what to do, in plain words. `remote` slides come
    /// from a server or a store, not a file on this computer.
    pub fn advice(&self, remote: bool) -> &'static str {
        match (self.fault, remote) {
            (TileFault::Read | TileFault::Decode, false) => {
                "The file may be damaged or incomplete, or its drive disconnected. Check the drive, or copy the file again from its source and reopen it."
            }
            (TileFault::Read, true) => {
                "It did not arrive from where the slide is stored. Check your connection; Patina keeps trying. If this stays, the stored file may be damaged."
            }
            (TileFault::Decode, true) => {
                "What arrived could not be read. Reopen the slide. If this stays, the stored file may be damaged: ask whoever looks after it to replace it."
            }
            (TileFault::Unsupported, _) => {
                "It is stored in a way Patina can't read. Export the slide as OME-TIFF from the software that made it, and open that copy."
            }
            (TileFault::Missing, _) => {
                "It is no longer where the slide was opened from. The file may have been moved or deleted: find it and open it again."
            }
            (TileFault::SignedOut, _) => {
                "You are no longer signed in to its server. Sign in again, then reopen the slide."
            }
            (TileFault::Refused, _) => {
                "Its server does not let you see it. Ask the slide's owner for access."
            }
        }
    }
}

impl std::fmt::Display for TileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl From<PatinaError> for TileError {
    fn from(e: PatinaError) -> Self {
        let fault = match &e {
            PatinaError::Unsupported(_) => TileFault::Unsupported,
            PatinaError::NotFound(_) => TileFault::Missing,
            PatinaError::Unauthorized(_) => TileFault::SignedOut,
            PatinaError::Forbidden(_) => TileFault::Refused,
            _ => TileFault::Read,
        };
        Self {
            fault,
            detail: e.to_string(),
        }
    }
}

impl From<TileError> for String {
    fn from(e: TileError) -> Self {
        e.detail
    }
}

/// The decoders' errors are words only.
fn undecodable(detail: String) -> TileError {
    TileError {
        fault: TileFault::Decode,
        detail,
    }
}

/// Tiles that could not be read, and when to try each again: 2 s after the
/// first failure, then twice as long each time, up to a minute. A server
/// that was away for a while then fills in the picture by itself. A tile
/// that is due but not read again, as when the view has moved away from it,
/// is forgotten, so its error does not stay on screen.
#[derive(Debug, Default)]
pub struct FailedTiles {
    /// Failures in a row, and when to try again.
    tiles: std::collections::HashMap<TileKey, (u32, f64)>,
    now: f64,
}

impl FailedTiles {
    const FIRST_WAIT: f64 = 2.0;
    const LONGEST_WAIT: f64 = 60.0;
    /// How long after its next try is due a tile is forgotten.
    const FORGET: f64 = 10.0;

    /// Set the time, in seconds. Call it every frame.
    pub fn tick(&mut self, now: f64) {
        self.now = now;
        self.tiles.retain(|_, (_, at)| *at + Self::FORGET > now);
    }

    pub fn failed(&mut self, key: TileKey) {
        let (n, at) = self.tiles.entry(key).or_insert((0, 0.0));
        *at = self.now + (Self::FIRST_WAIT * f64::from(1 << (*n).min(10))).min(Self::LONGEST_WAIT);
        *n += 1;
    }

    pub fn loaded(&mut self, key: &TileKey) {
        self.tiles.remove(key);
    }

    /// True while a failed tile waits for its next try.
    pub fn waiting(&self, key: &TileKey) -> bool {
        self.tiles.get(key).is_some_and(|(_, at)| *at > self.now)
    }

    /// How long until the next tile is due or forgotten, in seconds.
    pub fn next_change(&self) -> Option<f64> {
        self.tiles
            .values()
            .map(|(_, at)| at - self.now)
            .map(|d| if d > 0.0 { d } else { d + Self::FORGET })
            .min_by(f64::total_cmp)
    }

    pub fn clear(&mut self) {
        self.tiles.clear();
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }
}

/// Channel displays tagged with a generation number that goes up on every
/// change, so the viewer can tell tiles blended with old settings apart.
type Displays = (u64, Arc<Vec<ChannelDisplay>>);

/// Read and decode one tile for the GPU renderer. For multichannel slides
/// only the visible channels are read (or only `only`, the ones the GPU
/// tile lacks), and they stay as planes.
pub fn load(
    source: &dyn TileSource,
    key: TileKey,
    displays: &[ChannelDisplay],
    only: Option<&[u32]>,
) -> Result<TileImage, TileError> {
    let tile = match only {
        Some(channels) if !channels.is_empty() && !source.info().channels.is_rgb() => {
            block_on(source.tile_channels(key, channels))?
        }
        _ => read(source, key, displays)?,
    };
    decode_for_gpu(tile, displays).map_err(undecodable)
}

fn read(
    source: &dyn TileSource,
    key: TileKey,
    displays: &[ChannelDisplay],
) -> Result<patina_core::Tile, TileError> {
    // Local sources do their blocking work inside the future; polling it
    // here keeps that work on the calling (worker) thread.
    block_on(read_async(source, key, displays))
}

/// [`read`] as a future, for work that runs as a task of the page.
pub async fn read_async(
    source: &dyn TileSource,
    key: TileKey,
    displays: &[ChannelDisplay],
) -> Result<patina_core::Tile, TileError> {
    if source.info().channels.is_rgb() {
        source.tile(key).await
    } else {
        source.tile_channels(key, &visible_channels(displays)).await
    }
    .map_err(TileError::from)
}

pub fn visible_channels(displays: &[ChannelDisplay]) -> Vec<u32> {
    displays
        .iter()
        .enumerate()
        .filter(|(_, d)| d.visible)
        .map(|(i, _)| i as u32)
        .collect()
}

/// Poll a future to completion on this thread.
pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    #[cfg(not(target_arch = "wasm32"))]
    {
        pollster::block_on(f)
    }
    #[cfg(target_arch = "wasm32")]
    {
        // Only in-memory sources exist in the browser so far; they finish in
        // one poll. Remote sources will use `wasm_bindgen_futures`.
        // Store calls inside make synchronous requests here: a `fetch`
        // could never finish while this waits.
        patina_remote::http::blocking(|| {
            let mut f = std::pin::pin!(f);
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            loop {
                if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                    return v;
                }
            }
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::TileLoader;
#[cfg(target_arch = "wasm32")]
pub use web::TileLoader;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Condvar, Mutex, RwLock};
    use std::thread::JoinHandle;

    #[derive(Default)]
    struct Queue {
        wanted: VecDeque<TileKey>,
        /// Tiles to read only some channels of (see `set_wanted_partial`).
        partial: HashMap<TileKey, Vec<u32>>,
        in_flight: HashSet<TileKey>,
    }

    struct Shared {
        queue: Mutex<Queue>,
        displays: RwLock<Displays>,
        cv: Condvar,
        stop: AtomicBool,
        /// Tiles read from the source so far.
        read: AtomicU64,
    }

    pub struct TileLoader {
        shared: Arc<Shared>,
        rx: Receiver<Loaded>,
        workers: Vec<JoinHandle<()>>,
    }

    impl TileLoader {
        /// `displays` blends multichannel tiles; empty for RGB slides.
        pub fn new(
            source: Arc<dyn TileSource>,
            displays: Vec<ChannelDisplay>,
            ctx: egui::Context,
        ) -> Self {
            let shared = Arc::new(Shared {
                queue: Mutex::new(Queue::default()),
                displays: RwLock::new((0, Arc::new(displays))),
                cv: Condvar::new(),
                stop: AtomicBool::new(false),
                read: AtomicU64::new(0),
            });
            let (tx, rx) = channel();
            let n = std::thread::available_parallelism()
                .map_or(4, |n| n.get())
                .clamp(2, 8);
            let workers = (0..n)
                .map(|i| {
                    let shared = shared.clone();
                    let source = source.clone();
                    let tx = tx.clone();
                    let ctx = ctx.clone();
                    std::thread::Builder::new()
                        .name(format!("patina-tile-{i}"))
                        .spawn(move || worker(&shared, source.as_ref(), &tx, &ctx))
                        .expect("spawn tile worker")
                })
                .collect();
            Self {
                shared,
                rx,
                workers,
            }
        }

        /// Replace the list of tiles to load, most important first. Tiles
        /// already being read are skipped.
        pub fn set_wanted(&self, keys: Vec<TileKey>) {
            self.set_wanted_partial(keys.into_iter().map(|k| (k, None)).collect());
        }

        /// The same, where a tile can name the only channels to read: the
        /// visible channels its GPU tile lacks. The renderer merges them
        /// with the planes it has.
        pub fn set_wanted_partial(&self, keys: Vec<(TileKey, Option<Vec<u32>>)>) {
            let mut q = self.shared.queue.lock().expect("loader lock");
            q.partial = keys
                .iter()
                .filter_map(|(k, c)| c.clone().map(|c| (*k, c)))
                .collect();
            let keys: Vec<TileKey> = keys.into_iter().map(|(k, _)| k).collect();
            q.wanted = keys
                .into_iter()
                .filter(|k| !q.in_flight.contains(k))
                .collect();
            if !q.wanted.is_empty() {
                self.shared.cv.notify_all();
            }
        }

        /// Add tiles after those already wanted, for a second view of the
        /// slide (a lens over another pane) in the same frame.
        pub fn also_want(&self, keys: Vec<(TileKey, Option<Vec<u32>>)>) {
            let mut q = self.shared.queue.lock().expect("loader lock");
            for (k, channels) in keys {
                if q.in_flight.contains(&k) || q.wanted.contains(&k) {
                    continue;
                }
                if let Some(c) = channels {
                    q.partial.insert(k, c);
                }
                q.wanted.push_back(k);
            }
            if !q.wanted.is_empty() {
                self.shared.cv.notify_all();
            }
        }

        /// Blend tiles read from now on with `displays`, tagged with
        /// `generation`. Queued tiles are dropped; the viewer asks again.
        pub fn set_displays(&self, generation: u64, displays: Vec<ChannelDisplay>) {
            *self.shared.displays.write().expect("displays lock") =
                (generation, Arc::new(displays));
            let mut q = self.shared.queue.lock().expect("loader lock");
            q.wanted.clear();
            q.partial.clear();
        }

        /// True while any tile is queued or being read.
        pub fn busy(&self) -> bool {
            let q = self.shared.queue.lock().expect("loader lock");
            !q.wanted.is_empty() || !q.in_flight.is_empty()
        }

        /// Tiles finished since the last call.
        pub fn drain(&self) -> Vec<Loaded> {
            self.rx.try_iter().collect()
        }

        /// Tiles read from the source since the loader was made.
        pub fn tiles_read(&self) -> u64 {
            self.shared.read.load(Ordering::Relaxed)
        }
    }

    fn worker(shared: &Shared, source: &dyn TileSource, tx: &Sender<Loaded>, ctx: &egui::Context) {
        loop {
            let (key, only) = {
                let mut q = shared.queue.lock().expect("loader lock");
                loop {
                    if shared.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(k) = q.wanted.pop_front() {
                        q.in_flight.insert(k);
                        let only = q.partial.remove(&k);
                        break (k, only);
                    }
                    q = shared.cv.wait(q).expect("loader lock");
                }
            };
            let (generation, displays) = shared.displays.read().expect("displays lock").clone();
            let result = load(source, key, &displays, only.as_deref());
            shared.read.fetch_add(1, Ordering::Relaxed);
            let sent = tx.send((key, generation, result));
            shared
                .queue
                .lock()
                .expect("loader lock")
                .in_flight
                .remove(&key);
            if sent.is_err() {
                return;
            }
            ctx.request_repaint();
        }
    }

    impl Drop for TileLoader {
        fn drop(&mut self) {
            self.shared.stop.store(true, Ordering::Relaxed);
            self.shared.cv.notify_all();
            for w in self.workers.drain(..) {
                let _ = w.join();
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    //! The browser has no worker threads here. Tiles of a server slide are
    //! fetched with the page's `fetch` (several at once, cached by the
    //! browser); in-memory sources such as the synthetic slide are read a
    //! few per frame.
    //!
    //! Multichannel tiles are fetched one channel per request as view tiles
    //! (`enc=view`: an 8-bit JPEG per channel, a tenth of the raw planes or
    //! less), so each channel is cached on its own and showing another
    //! channel fetches only that one. They stay channel planes for the GPU
    //! to blend, so colours and ranges never refetch.
    //!
    //! Fetched bytes are decoded in [`TileLoader::drain`] within a time
    //! budget per frame, so a screenful arriving at once does not freeze
    //! the page.
    use super::*;
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};
    use std::rc::Rc;

    use patina_core::{PixelType, Tile, TileData, TileFormat};

    /// Tiles read per frame from in-memory sources.
    const PER_FRAME: usize = 4;
    /// Tiles in flight at once (a multichannel tile is one request per
    /// channel).
    const IN_FLIGHT: usize = 16;
    /// Tiles in flight at once including those asked for before the last
    /// change of visible channels, which no longer count as in flight.
    const OUTSTANDING: usize = 3 * IN_FLIGHT;
    /// Decoding time per frame, in ms; at least one tile is decoded. When
    /// frames are slow anyway (a busy machine), up to half the time between
    /// frames, so tiles keep up.
    const DECODE_BUDGET_MS: f64 = 8.0;
    /// Tiles decoded off the main thread handed to the GPU per frame.
    const UPLOADS_PER_FRAME: usize = 6;
    const DECODE_BUDGET_MAX_MS: f64 = 50.0;

    /// One fetched response: its content type and body.
    type Part = (Option<String>, Vec<u8>);
    type Fetched = Result<Part, TileError>;
    /// Channel planes gathered from a tile's parts: width, height, pixel
    /// type, channel numbers and planes.
    type Planes = (u32, u32, PixelType, Vec<u32>, Vec<Vec<u8>>);

    /// The bytes of one fetched tile, one entry per request, waiting to be
    /// decoded.
    struct Arrived {
        key: TileKey,
        generation: u64,
        displays: Arc<Vec<ChannelDisplay>>,
        parts: Result<Vec<Part>, TileError>,
    }

    #[derive(Default)]
    struct Inner {
        wanted: Vec<TileKey>,
        /// Tiles to fetch only some channels of (see `set_wanted_partial`).
        partial: HashMap<TileKey, Vec<u32>>,
        /// Tiles being fetched for the visible channels, and which fetch.
        in_flight: HashMap<TileKey, u64>,
        /// Fetches started so far, and how many are still running.
        fetches: u64,
        outstanding: usize,
        arrived: VecDeque<Arrived>,
        done: Vec<Loaded>,
        read: u64,
    }

    pub struct TileLoader {
        source: Arc<dyn TileSource>,
        displays: RefCell<Displays>,
        ctx: egui::Context,
        inner: Rc<RefCell<Inner>>,
        /// When the last drain ran (ms), for the decode budget.
        last_drain: std::cell::Cell<f64>,
    }

    impl TileLoader {
        pub fn new(
            source: Arc<dyn TileSource>,
            displays: Vec<ChannelDisplay>,
            ctx: egui::Context,
        ) -> Self {
            Self {
                source,
                displays: RefCell::new((0, Arc::new(displays))),
                ctx,
                inner: Rc::default(),
                last_drain: std::cell::Cell::new(0.0),
            }
        }

        pub fn set_wanted_partial(&self, keys: Vec<(TileKey, Option<Vec<u32>>)>) {
            let mut inner = self.inner.borrow_mut();
            inner.partial.clear();
            let mut wanted = Vec::with_capacity(keys.len());
            for (k, only) in keys {
                if inner.in_flight.contains_key(&k) {
                    continue;
                }
                if let Some(cs) = only {
                    inner.partial.insert(k, cs);
                }
                wanted.push(k);
            }
            inner.wanted = wanted;
        }

        pub fn set_wanted(&self, keys: Vec<TileKey>) {
            self.set_wanted_partial(keys.into_iter().map(|k| (k, None)).collect());
        }

        /// Add tiles after those already wanted, for a second view of the
        /// slide (a lens over another pane) in the same frame.
        pub fn also_want(&self, keys: Vec<(TileKey, Option<Vec<u32>>)>) {
            let mut inner = self.inner.borrow_mut();
            for (k, channels) in keys {
                if inner.in_flight.contains_key(&k) || inner.wanted.contains(&k) {
                    continue;
                }
                if let Some(c) = channels {
                    inner.partial.insert(k, c);
                }
                inner.wanted.push(k);
            }
        }

        pub fn set_displays(&self, generation: u64, displays: Vec<ChannelDisplay>) {
            let mut inner = self.inner.borrow_mut();
            // Other channels on: fetch those now, rather than after what is
            // in flight for the last ones. That still lands, and the
            // renderer keeps it.
            if visible_channels(&self.displays.borrow().1) != visible_channels(&displays) {
                inner.in_flight.clear();
            }
            inner.wanted.clear();
            *self.displays.borrow_mut() = (generation, Arc::new(displays));
        }

        pub fn busy(&self) -> bool {
            let inner = self.inner.borrow();
            !inner.wanted.is_empty()
                || !inner.in_flight.is_empty()
                || !inner.done.is_empty()
                || !inner.arrived.is_empty()
        }

        pub fn tiles_read(&self) -> u64 {
            self.inner.borrow().read
        }

        pub fn drain(&self) -> Vec<Loaded> {
            let (generation, displays) = self.displays.borrow().clone();
            let multi = !self.source.info().channels.is_rgb();
            let mut out = Vec::new();
            let mut read_here = 0;
            loop {
                let (key, only) = {
                    let mut inner = self.inner.borrow_mut();
                    if inner.wanted.is_empty()
                        || inner.in_flight.len() >= IN_FLIGHT
                        || inner.outstanding >= OUTSTANDING
                    {
                        break;
                    }
                    let key = inner.wanted.remove(0);
                    let only = inner.partial.remove(&key);
                    (key, only)
                };
                let channels = only.unwrap_or_else(|| visible_channels(&displays));
                // One request per channel for multichannel slides.
                let urls: Option<Vec<String>> = if multi {
                    channels
                        .iter()
                        .map(|c| {
                            self.source.tile_url(key, &[*c]).map(|u| {
                                format!("{u}{}enc=view", if u.contains('?') { '&' } else { '?' })
                            })
                        })
                        .collect()
                } else {
                    self.source.tile_url(key, &[]).map(|u| vec![u])
                };
                match urls {
                    Some(urls) if !urls.is_empty() => {
                        self.fetch(key, urls, generation, displays.clone())
                    }
                    _ => {
                        if read_here >= PER_FRAME {
                            self.inner.borrow_mut().wanted.insert(0, key);
                            break;
                        }
                        read_here += 1;
                        self.inner.borrow_mut().read += 1;
                        out.push((
                            key,
                            generation,
                            load(self.source.as_ref(), key, &displays, None),
                        ));
                    }
                }
            }
            // Decode what has arrived, within the frame's budget.
            let now = || js_sys::Date::now();
            let start = now();
            let gap = start - self.last_drain.replace(start);
            let budget = (gap * 0.5).clamp(DECODE_BUDGET_MS, DECODE_BUDGET_MAX_MS);
            let mut decoded = 0;
            loop {
                if decoded > 0 && now() - start > budget {
                    break;
                }
                let Some(a) = self.inner.borrow_mut().arrived.pop_front() else {
                    break;
                };
                let result = a.parts.and_then(|parts| {
                    decode_parts(self.source.as_ref(), a.key, parts, &a.displays)
                        .map_err(undecodable)
                });
                out.push((a.key, a.generation, result));
                decoded += 1;
            }
            let mut inner = self.inner.borrow_mut();
            // Tiles decoded in the worker: a few a frame, so their uploads
            // to the GPU don't stall the frame either.
            let take = inner
                .done
                .len()
                .min(UPLOADS_PER_FRAME.saturating_sub(decoded));
            out.extend(inner.done.drain(..take));
            if !inner.wanted.is_empty() || !inner.arrived.is_empty() || !inner.done.is_empty() {
                self.ctx.request_repaint();
            }
            out
        }

        /// Fetch a tile's requests at once; the tile arrives when all have.
        fn fetch(
            &self,
            key: TileKey,
            urls: Vec<String>,
            generation: u64,
            displays: Arc<Vec<ChannelDisplay>>,
        ) {
            let id = {
                let mut inner = self.inner.borrow_mut();
                inner.fetches += 1;
                inner.outstanding += 1;
                let id = inner.fetches;
                inner.in_flight.insert(key, id);
                id
            };
            let size = self
                .source
                .info()
                .tile_bounds(key)
                .map(|(_, _, w, h)| (w, h));
            let n = urls.len();
            let parts: Rc<RefCell<Vec<Option<Fetched>>>> = Rc::new(RefCell::new(vec![None; n]));
            for (i, url) in urls.into_iter().enumerate() {
                let parts = parts.clone();
                let inner = self.inner.clone();
                let ctx = self.ctx.clone();
                let displays = displays.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let r = patina_remote::http::fetch_bytes(&url)
                        .await
                        .map_err(TileError::from);
                    let all = {
                        let mut p = parts.borrow_mut();
                        p[i] = Some(r);
                        if p.iter().any(Option::is_none) {
                            return;
                        }
                        p.drain(..)
                            .map(Option::unwrap)
                            .collect::<Result<Vec<_>, _>>()
                    };
                    // The browser decodes the images in a worker where it
                    // can; the tile then only waits for its turn to upload.
                    let decoded = match &all {
                        Ok(parts) if off_thread_decoder().is_some() => {
                            Some(decode_parts_off_thread(size, parts.clone(), &displays).await)
                        }
                        _ => None,
                    };
                    let mut inner = inner.borrow_mut();
                    inner.read += 1;
                    inner.outstanding -= 1;
                    if inner.in_flight.get(&key) == Some(&id) {
                        inner.in_flight.remove(&key);
                    }
                    match decoded {
                        Some(Ok(Some(tile))) => inner.done.push((key, generation, Ok(tile))),
                        // Not something the worker decodes, or it failed:
                        // decode here, as without a worker.
                        Some(Ok(None) | Err(_)) | None => inner.arrived.push_back(Arrived {
                            key,
                            generation,
                            displays,
                            parts: all,
                        }),
                    }
                    ctx.request_repaint();
                });
            }
        }
    }

    /// One tile from its fetched parts: an RGB image, or channel planes
    /// from view tiles or raw planes, one or more channels per part.
    fn decode_parts(
        source: &dyn TileSource,
        key: TileKey,
        parts: Vec<Part>,
        displays: &[ChannelDisplay],
    ) -> Result<TileImage, String> {
        let (_, _, width, height) = source.info().tile_bounds(key).ok_or("tile out of range")?;
        let mut merged: Option<Planes> = None;
        for (ctype, bytes) in parts {
            let tile = match ctype.as_deref() {
                Some(patina_core::wire::VIEW_MIME) => patina_core::wire::ViewTile::decode(&bytes)
                    .and_then(|v| v.to_tile(grey_jpeg))
                    .map_err(|e| e.to_string())?,
                Some(patina_core::wire::CHANNELS_MIME) => {
                    patina_core::wire::decode_channels(&bytes).map_err(|e| e.to_string())?
                }
                other => {
                    let format = match other {
                        Some("image/png") => TileFormat::Png,
                        _ => TileFormat::Jpeg,
                    };
                    let tile = Tile {
                        width,
                        height,
                        data: TileData::Encoded { format, bytes },
                    };
                    return crate::decode::decode(tile, true, displays).map(TileImage::Rgba);
                }
            };
            let (w, h) = (tile.width, tile.height);
            let TileData::Channels {
                pixel_type,
                channels,
                planes,
            } = tile.data
            else {
                return Err("expected channel planes".into());
            };
            match &mut merged {
                None => merged = Some((w, h, pixel_type, channels, planes)),
                Some((mw, mh, mt, mc, mp)) => {
                    if (*mw, *mh, *mt) != (w, h, pixel_type) {
                        return Err("channel tiles of different sizes".into());
                    }
                    mc.extend(channels);
                    mp.extend(planes);
                }
            }
        }
        let (w, h, pixel_type, channels, planes) = merged.ok_or("empty tile")?;
        let tile = Tile {
            width: w,
            height: h,
            data: TileData::Channels {
                pixel_type,
                channels,
                planes,
            },
        };
        decode_for_gpu(tile, displays)
    }

    /// The page's off-thread image decoder (`window.patinaDecodeImage`,
    /// web/patina.js), if it has one.
    fn off_thread_decoder() -> Option<js_sys::Function> {
        use wasm_bindgen::JsCast;
        let window = web_sys::window()?;
        js_sys::Reflect::get(&window, &"patinaDecodeImage".into())
            .ok()?
            .dyn_into::<js_sys::Function>()
            .ok()
    }

    /// An image decoded by the page's worker: width, height and its planes
    /// (one grey plane, or RGBA with every half-size mip).
    async fn decode_off_thread(
        bytes: &[u8],
        grey: bool,
    ) -> Result<(u32, u32, Vec<Vec<u8>>), String> {
        use wasm_bindgen::JsCast;
        let f = off_thread_decoder().ok_or("no decoder")?;
        let arr = js_sys::Uint8Array::from(bytes);
        let promise: js_sys::Promise = f
            .call2(&wasm_bindgen::JsValue::NULL, &arr, &grey.into())
            .map_err(|e| format!("{e:?}"))?
            .dyn_into()
            .map_err(|e| format!("{e:?}"))?;
        let v = wasm_bindgen_futures::JsFuture::from(promise)
            .await
            .map_err(|e| format!("decode: {e:?}"))?;
        let get = |k: &str| js_sys::Reflect::get(&v, &k.into()).map_err(|e| format!("{e:?}"));
        let w = get("width")?.as_f64().ok_or("no width")? as u32;
        let h = get("height")?.as_f64().ok_or("no height")? as u32;
        let mips = js_sys::Array::from(&get("mips")?)
            .iter()
            .map(|m| js_sys::Uint8Array::new(&m).to_vec())
            .collect();
        Ok((w, h, mips))
    }

    /// [`decode_parts`] with the images decoded in the page's worker: view
    /// tiles' channel JPEGs and RGB JPEG or PNG tiles. `Ok(None)` for parts
    /// it leaves to [`decode_parts`] (raw planes).
    async fn decode_parts_off_thread(
        size: Option<(u32, u32)>,
        parts: Vec<Part>,
        displays: &[ChannelDisplay],
    ) -> Result<Option<TileImage>, String> {
        size.ok_or("tile out of range")?;
        let mut merged: Option<Planes> = None;
        for (ctype, bytes) in parts {
            let tile = match ctype.as_deref() {
                Some(patina_core::wire::VIEW_MIME) => {
                    let v =
                        patina_core::wire::ViewTile::decode(&bytes).map_err(|e| e.to_string())?;
                    let mut planes = Vec::with_capacity(v.channels.len());
                    for ch in &v.channels {
                        let (_, _, mut m) = decode_off_thread(&ch.jpeg, true).await?;
                        planes.push(m.pop().unwrap_or_default());
                    }
                    let planes = std::cell::RefCell::new(planes.into_iter());
                    v.to_tile(|_| {
                        planes.borrow_mut().next().ok_or_else(|| {
                            patina_core::PatinaError::Backend("missing plane".into())
                        })
                    })
                    .map_err(|e| e.to_string())?
                }
                Some(patina_core::wire::CHANNELS_MIME) => return Ok(None),
                _ => {
                    let (w, h, mips) = decode_off_thread(&bytes, false).await?;
                    if mips
                        .first()
                        .is_none_or(|m| m.len() != w as usize * h as usize * 4)
                    {
                        return Err(format!("tile buffer does not match {w}x{h}"));
                    }
                    return Ok(Some(TileImage::Rgba(crate::decode::Decoded {
                        width: w,
                        height: h,
                        mips,
                    })));
                }
            };
            let (w, h) = (tile.width, tile.height);
            let TileData::Channels {
                pixel_type,
                channels,
                planes,
            } = tile.data
            else {
                return Err("expected channel planes".into());
            };
            match &mut merged {
                None => merged = Some((w, h, pixel_type, channels, planes)),
                Some((mw, mh, mt, mc, mp)) => {
                    if (*mw, *mh, *mt) != (w, h, pixel_type) {
                        return Err("channel tiles of different sizes".into());
                    }
                    mc.extend(channels);
                    mp.extend(planes);
                }
            }
        }
        let (w, h, pixel_type, channels, planes) = merged.ok_or("empty tile")?;
        let tile = Tile {
            width: w,
            height: h,
            data: TileData::Channels {
                pixel_type,
                channels,
                planes,
            },
        };
        decode_for_gpu(tile, displays).map(Some)
    }

    /// A greyscale JPEG's bytes.
    fn grey_jpeg(bytes: &[u8]) -> patina_core::Result<Vec<u8>> {
        image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
            .map(|i| i.into_luma8().into_raw())
            .map_err(|e| patina_core::PatinaError::Backend(e.to_string()))
    }
}

/// A one-off job off the UI thread, such as building the overview image.
pub struct Job<T> {
    #[cfg(not(target_arch = "wasm32"))]
    rx: std::sync::mpsc::Receiver<T>,
    #[cfg(target_arch = "wasm32")]
    work: Option<WebWork<T>>,
    /// Where an async job (`spawn_async`) leaves its result.
    #[cfg(target_arch = "wasm32")]
    done: Option<std::rc::Rc<std::cell::RefCell<Option<T>>>>,
}

#[cfg(target_arch = "wasm32")]
struct WebWork<T> {
    ctx: egui::Context,
    /// The frame it was asked for in; it runs from the next one on.
    frame: u64,
    f: Box<dyn FnOnce() -> T>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + 'static> Job<T> {
    pub fn spawn(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        crate::awake::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
        Self { rx }
    }

    /// A job made of store calls: on a thread here, and in the browser
    /// without holding up the page at all (its calls are `fetch`es).
    /// `make` builds the work's future where it runs.
    pub fn spawn_async<F: std::future::Future<Output = T>>(
        ctx: &egui::Context,
        make: impl FnOnce() -> F + Send + 'static,
    ) -> Self {
        Self::spawn(ctx, move || block_on(make()))
    }

    /// The result, once, when it is ready.
    pub fn take(&mut self) -> Option<T> {
        self.rx.try_recv().ok()
    }
}

/// The browser has no threads here yet, so a job runs on the UI thread,
/// but not before the frame that started it has been drawn, so the page
/// can say what it is waiting for instead of freezing on the old picture.
#[cfg(target_arch = "wasm32")]
impl<T> Job<T> {
    pub fn spawn(ctx: &egui::Context, f: impl FnOnce() -> T + 'static) -> Self {
        ctx.request_repaint();
        Self {
            work: Some(WebWork {
                ctx: ctx.clone(),
                frame: ctx.cumulative_frame_nr(),
                f: Box::new(f),
            }),
            done: None,
        }
    }

    /// A job made of store calls, run as a task of the page: its calls are
    /// `fetch`es, so the page keeps drawing while they are out.
    pub fn spawn_async<F: std::future::Future<Output = T> + 'static>(
        ctx: &egui::Context,
        make: impl FnOnce() -> F + 'static,
    ) -> Self
    where
        T: 'static,
    {
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (out, ctx) = (slot.clone(), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let v = make().await;
            *out.borrow_mut() = Some(v);
            ctx.request_repaint();
        });
        Self {
            work: None,
            done: Some(slot),
        }
    }

    pub fn take(&mut self) -> Option<T> {
        if let Some(d) = &self.done {
            return d.borrow_mut().take();
        }
        let w = self.work.as_ref()?;
        if w.ctx.cumulative_frame_nr() <= w.frame {
            w.ctx.request_repaint();
            return None;
        }
        let w = self.work.take()?;
        Some((w.f)())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_tiles_are_tried_again_after_longer_and_longer_waits() {
        let k = TileKey {
            level: 0,
            col: 1,
            row: 2,
        };
        let mut f = FailedTiles::default();
        let mut now = 100.0;
        let mut waits = Vec::new();
        for _ in 0..7 {
            f.tick(now);
            f.failed(k);
            assert!(f.waiting(&k));
            let d = f.next_change().unwrap();
            waits.push(d);
            now += d;
            f.tick(now);
            assert!(!f.waiting(&k), "due now");
            assert_eq!(f.next_change(), Some(FailedTiles::FORGET));
        }
        assert_eq!(waits, [2.0, 4.0, 8.0, 16.0, 32.0, 60.0, 60.0]);
        assert_eq!(f.len(), 1);
        f.loaded(&k);
        assert!(f.is_empty());
        f.failed(k);
        assert_eq!(f.next_change(), Some(2.0), "starts over after a success");
    }

    #[test]
    fn a_failed_tile_nobody_asks_for_again_is_forgotten() {
        let mut f = FailedTiles::default();
        f.tick(100.0);
        f.failed(TileKey {
            level: 1,
            col: 0,
            row: 3,
        });
        let mut now = 100.0;
        for _ in 0..2 {
            assert_eq!(f.len(), 1);
            now += f.next_change().unwrap();
            f.tick(now);
        }
        assert_eq!(now, 112.0);
        assert!(f.is_empty());
        assert_eq!(f.next_change(), None, "nothing to wake up for");
    }
}
