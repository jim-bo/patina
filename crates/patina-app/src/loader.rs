//! Loads tiles off the UI thread.
//!
//! Each frame the viewer hands over the tiles it is missing, most important
//! first, with [`TileLoader::set_wanted`]. That replaces the previous list, so
//! tiles that scrolled away before a worker reached them are never read.
//! The list holds the visible tiles first and the prefetch ring after them.
//! Workers read each tile and decode it, with mipmaps, so the UI thread only
//! uploads. Finished tiles come back through [`TileLoader::drain`], and the
//! workers ask egui for a repaint whenever one lands.

use std::sync::Arc;

use patina_core::{ChannelDisplay, TileKey, TileSource};

use crate::decode::{Decoded, decode};

/// A finished tile: its key, the display generation it was blended with
/// (see [`TileLoader::set_displays`]) and the pixels or an error.
pub type Loaded = (TileKey, u64, Result<Decoded, String>);

/// Channel displays tagged with a generation number that goes up on every
/// change, so the viewer can tell tiles blended with old settings apart.
type Displays = (u64, Arc<Vec<ChannelDisplay>>);

/// Read and decode one tile. For multichannel slides only the visible
/// channels are read.
pub fn load(
    source: &dyn TileSource,
    key: TileKey,
    displays: &[ChannelDisplay],
) -> Result<Decoded, String> {
    // Local sources do their blocking work inside the future; polling it
    // here keeps that work on the calling (worker) thread.
    let tile = if source.info().channels.is_rgb() {
        block_on(source.tile(key))
    } else {
        block_on(source.tile_channels(key, &visible_channels(displays)))
    }
    .map_err(|e| e.to_string())?;
    decode(tile, true, displays)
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
    use std::collections::{HashSet, VecDeque};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Condvar, Mutex, RwLock};
    use std::thread::JoinHandle;

    #[derive(Default)]
    struct Queue {
        wanted: VecDeque<TileKey>,
        in_flight: HashSet<TileKey>,
    }

    struct Shared {
        queue: Mutex<Queue>,
        displays: RwLock<Displays>,
        cv: Condvar,
        stop: AtomicBool,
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
            let mut q = self.shared.queue.lock().expect("loader lock");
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
            self.shared
                .queue
                .lock()
                .expect("loader lock")
                .wanted
                .clear();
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
    }

    fn worker(shared: &Shared, source: &dyn TileSource, tx: &Sender<Loaded>, ctx: &egui::Context) {
        loop {
            let key = {
                let mut q = shared.queue.lock().expect("loader lock");
                loop {
                    if shared.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(k) = q.wanted.pop_front() {
                        q.in_flight.insert(k);
                        break k;
                    }
                    q = shared.cv.wait(q).expect("loader lock");
                }
            };
            let (generation, displays) = shared.displays.read().expect("displays lock").clone();
            let result = load(source, key, &displays);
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
    //! Placeholder for the browser: polls each tile future once on the UI
    //! thread, which is enough for in-memory sources such as the synthetic
    //! slide. Remote sources will use `wasm_bindgen_futures::spawn_local`.
    use super::*;
    use std::cell::RefCell;

    /// Tiles read per frame.
    const PER_FRAME: usize = 4;

    pub struct TileLoader {
        source: Arc<dyn TileSource>,
        displays: RefCell<Displays>,
        ctx: egui::Context,
        wanted: RefCell<Vec<TileKey>>,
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
                wanted: RefCell::new(Vec::new()),
            }
        }

        pub fn set_wanted(&self, keys: Vec<TileKey>) {
            *self.wanted.borrow_mut() = keys;
        }

        pub fn set_displays(&self, generation: u64, displays: Vec<ChannelDisplay>) {
            *self.displays.borrow_mut() = (generation, Arc::new(displays));
            self.wanted.borrow_mut().clear();
        }

        pub fn busy(&self) -> bool {
            !self.wanted.borrow().is_empty()
        }

        pub fn drain(&self) -> Vec<Loaded> {
            let mut wanted = self.wanted.borrow_mut();
            let n = wanted.len().min(PER_FRAME);
            let mut out = Vec::new();
            let (generation, displays) = self.displays.borrow().clone();
            for key in wanted.drain(..n) {
                out.push((key, generation, load(self.source.as_ref(), key, &displays)));
            }
            if !wanted.is_empty() {
                self.ctx.request_repaint();
            }
            out
        }
    }
}

/// A one-off job off the UI thread, such as building the overview image.
pub struct Job<T> {
    #[cfg(not(target_arch = "wasm32"))]
    rx: std::sync::mpsc::Receiver<T>,
    #[cfg(target_arch = "wasm32")]
    value: Option<T>,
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

/// The browser has no threads here yet, so jobs run at once.
#[cfg(target_arch = "wasm32")]
impl<T> Job<T> {
    pub fn spawn(_ctx: &egui::Context, f: impl FnOnce() -> T) -> Self {
        Self { value: Some(f()) }
    }

    pub fn take(&mut self) -> Option<T> {
        self.value.take()
    }
}
