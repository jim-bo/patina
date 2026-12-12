//! Loads tiles off the UI thread.
//!
//! Each frame the viewer hands over the tiles it is missing, most important
//! first, with [`TileLoader::set_wanted`]. That replaces the previous list, so
//! tiles that scrolled away before a worker reached them are never read.
//! Finished tiles come back through [`TileLoader::drain`], and the workers ask
//! egui for a repaint whenever one lands.

use std::sync::Arc;

use patina_core::{Result, Tile, TileKey, TileSource};

pub type Loaded = (TileKey, Result<Tile>);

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
    use std::sync::{Condvar, Mutex};
    use std::thread::JoinHandle;

    #[derive(Default)]
    struct Queue {
        wanted: VecDeque<TileKey>,
        in_flight: HashSet<TileKey>,
    }

    struct Shared {
        queue: Mutex<Queue>,
        cv: Condvar,
        stop: AtomicBool,
    }

    pub struct TileLoader {
        shared: Arc<Shared>,
        rx: Receiver<Loaded>,
        workers: Vec<JoinHandle<()>>,
    }

    impl TileLoader {
        pub fn new(source: Arc<dyn TileSource>, ctx: egui::Context) -> Self {
            let shared = Arc::new(Shared {
                queue: Mutex::new(Queue::default()),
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
            // Local sources do their blocking work inside the future, so
            // polling it here keeps that work on this worker thread.
            let result = pollster::block_on(source.tile(key));
            let sent = tx.send((key, result));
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
    use std::task::{Context, Poll, Waker};

    /// Tiles read per frame.
    const PER_FRAME: usize = 4;

    pub struct TileLoader {
        source: Arc<dyn TileSource>,
        ctx: egui::Context,
        wanted: RefCell<Vec<TileKey>>,
    }

    impl TileLoader {
        pub fn new(source: Arc<dyn TileSource>, ctx: egui::Context) -> Self {
            Self {
                source,
                ctx,
                wanted: RefCell::new(Vec::new()),
            }
        }

        pub fn set_wanted(&self, keys: Vec<TileKey>) {
            *self.wanted.borrow_mut() = keys;
        }

        pub fn busy(&self) -> bool {
            !self.wanted.borrow().is_empty()
        }

        pub fn drain(&self) -> Vec<Loaded> {
            let mut wanted = self.wanted.borrow_mut();
            let n = wanted.len().min(PER_FRAME);
            let mut out = Vec::new();
            for key in wanted.drain(..n) {
                let mut fut = self.source.tile(key);
                let mut cx = Context::from_waker(Waker::noop());
                if let Poll::Ready(r) = fut.as_mut().poll(&mut cx) {
                    out.push((key, r));
                }
            }
            if !wanted.is_empty() {
                self.ctx.request_repaint();
            }
            out
        }
    }
}
