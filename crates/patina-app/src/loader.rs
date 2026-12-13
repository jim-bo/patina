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

use patina_core::{ChannelDisplay, TileKey, TileSource};

use crate::decode::{Decoded, TileImage, decode, decode_for_gpu};

/// A finished tile: its key, the display generation it was read for
/// (see [`TileLoader::set_displays`]) and the pixels or an error.
pub type Loaded = (TileKey, u64, Result<TileImage, String>);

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
) -> Result<TileImage, String> {
    let tile = match only {
        Some(channels) if !channels.is_empty() && !source.info().channels.is_rgb() => {
            block_on(source.tile_channels(key, channels)).map_err(|e| e.to_string())?
        }
        _ => read(source, key, displays)?,
    };
    decode_for_gpu(tile, displays)
}

/// Read one tile and blend it to RGBA on the CPU, without mips (for the
/// overview and other one-off images).
pub fn load_rgba(
    source: &dyn TileSource,
    key: TileKey,
    displays: &[ChannelDisplay],
) -> Result<Decoded, String> {
    decode(read(source, key, displays)?, false, displays)
}

fn read(
    source: &dyn TileSource,
    key: TileKey,
    displays: &[ChannelDisplay],
) -> Result<patina_core::Tile, String> {
    // Local sources do their blocking work inside the future; polling it
    // here keeps that work on the calling (worker) thread.
    if source.info().channels.is_rgb() {
        block_on(source.tile(key))
    } else {
        block_on(source.tile_channels(key, &visible_channels(displays)))
    }
    .map_err(|e| e.to_string())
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
        let mut f = std::pin::pin!(f);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
        }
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
    //! browser) and decoded when they arrive; in-memory sources such as
    //! the synthetic slide are read a few per frame.
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::rc::Rc;

    use patina_core::{Tile, TileData, TileFormat};

    /// Tiles read per frame from in-memory sources.
    const PER_FRAME: usize = 4;
    /// Tile requests in flight at once.
    const IN_FLIGHT: usize = 12;

    #[derive(Default)]
    struct Inner {
        wanted: Vec<TileKey>,
        in_flight: HashSet<TileKey>,
        done: Vec<Loaded>,
        read: u64,
    }

    pub struct TileLoader {
        source: Arc<dyn TileSource>,
        displays: RefCell<Displays>,
        ctx: egui::Context,
        inner: Rc<RefCell<Inner>>,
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
            }
        }

        /// Partial reads are for local sources; the browser reads whole
        /// tiles.
        pub fn set_wanted_partial(&self, keys: Vec<(TileKey, Option<Vec<u32>>)>) {
            self.set_wanted(keys.into_iter().map(|(k, _)| k).collect());
        }

        pub fn set_wanted(&self, keys: Vec<TileKey>) {
            let mut inner = self.inner.borrow_mut();
            let keys = keys
                .into_iter()
                .filter(|k| !inner.in_flight.contains(k))
                .collect();
            inner.wanted = keys;
        }

        pub fn set_displays(&self, generation: u64, displays: Vec<ChannelDisplay>) {
            *self.displays.borrow_mut() = (generation, Arc::new(displays));
            self.inner.borrow_mut().wanted.clear();
        }

        pub fn busy(&self) -> bool {
            let inner = self.inner.borrow();
            !inner.wanted.is_empty() || !inner.in_flight.is_empty() || !inner.done.is_empty()
        }

        pub fn tiles_read(&self) -> u64 {
            self.inner.borrow().read
        }

        pub fn drain(&self) -> Vec<Loaded> {
            let (generation, displays) = self.displays.borrow().clone();
            let mut out = Vec::new();
            let mut read_here = 0;
            loop {
                let key = {
                    let mut inner = self.inner.borrow_mut();
                    if inner.wanted.is_empty() || inner.in_flight.len() >= IN_FLIGHT {
                        break;
                    }
                    inner.wanted.remove(0)
                };
                match self.source.tile_url(key, &visible_channels(&displays)) {
                    Some(url) => self.fetch(key, url, generation, displays.clone()),
                    None => {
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
            let mut inner = self.inner.borrow_mut();
            out.append(&mut inner.done);
            if !inner.wanted.is_empty() {
                self.ctx.request_repaint();
            }
            out
        }

        fn fetch(
            &self,
            key: TileKey,
            url: String,
            generation: u64,
            displays: Arc<Vec<ChannelDisplay>>,
        ) {
            self.inner.borrow_mut().in_flight.insert(key);
            let bounds = self.source.info().tile_bounds(key);
            let inner = self.inner.clone();
            let ctx = self.ctx.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let r = patina_remote::http::fetch_bytes(&url).await;
                let result = r.map_err(|e| e.to_string()).and_then(|(ctype, bytes)| {
                    let (_, _, width, height) = bounds.ok_or("tile out of range")?;
                    if ctype.as_deref() == Some(patina_core::wire::CHANNELS_MIME) {
                        let tile = patina_core::wire::decode_channels(&bytes)
                            .map_err(|e| e.to_string())?;
                        return crate::decode::decode(tile, true, &displays).map(TileImage::Rgba);
                    }
                    let format = match ctype.as_deref() {
                        Some("image/png") => TileFormat::Png,
                        _ => TileFormat::Jpeg,
                    };
                    let tile = Tile {
                        width,
                        height,
                        data: TileData::Encoded { format, bytes },
                    };
                    crate::decode::decode(tile, true, &displays).map(TileImage::Rgba)
                });
                let mut inner = inner.borrow_mut();
                inner.read += 1;
                inner.in_flight.remove(&key);
                inner.done.push((key, generation, result));
                ctx.request_repaint();
            });
        }
    }
}

/// A one-off job off the UI thread, such as building the overview image.
pub struct Job<T> {
    #[cfg(not(target_arch = "wasm32"))]
    rx: std::sync::mpsc::Receiver<T>,
    #[cfg(target_arch = "wasm32")]
    work: Option<WebWork<T>>,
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
        std::thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
        Self { rx }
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
        }
    }

    pub fn take(&mut self) -> Option<T> {
        let w = self.work.as_ref()?;
        if w.ctx.cumulative_frame_nr() <= w.frame {
            w.ctx.request_repaint();
            return None;
        }
        let w = self.work.take()?;
        Some((w.f)())
    }
}
