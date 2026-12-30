//! Shared by the GPU test binaries (`ui`, `annotations`, `projects`).
//!
//! Every harness in a test binary renders on one wgpu device, made once per
//! process and never dropped. Build harnesses with
//! `.wgpu_setup(common::shared_gpu())`, not `.wgpu()`.
//!
//! Why: `.wgpu()` makes a new wgpu instance, adapter and device for each
//! harness, and libtest runs the tests of a binary on parallel threads. So a
//! binary created, used and destroyed several Vulkan (or D3D12) devices at
//! once. That crashed natively at random in CI, with no Rust panic: SIGSEGV in
//! the Linux runner's Mesa lavapipe, STATUS_ACCESS_VIOLATION on Windows. With
//! one device per process, devices are never created or destroyed while other
//! tests render. Each harness still gets its own egui renderer, so textures
//! and snapshots do not leak between tests.

use std::sync::{Once, OnceLock};

use egui_wgpu::{WgpuSetup, WgpuSetupExisting};

/// The process-wide test GPU, as a setup for `HarnessBuilder::wgpu_setup`.
pub fn shared_gpu() -> WgpuSetup {
    static GPU: OnceLock<WgpuSetupExisting> = OnceLock::new();
    let gpu = GPU.get_or_init(|| {
        // The same adapter choice and renderer options as `.wgpu()`.
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::PREDICTABLE,
        );
        WgpuSetupExisting {
            instance: rs.instance,
            adapter: rs.adapter,
            device: rs.device,
            queue: rs.queue,
        }
    });
    WgpuSetup::Existing(gpu.clone())
}

/// The bundled slides at the address of a store: `loc://demo/...` for the
/// catalog's behaviours, `loc://codes/...` for names. The stores are the whole
/// program's, so tests that run together share one set of them.
pub fn guide_slides_as_stores() {
    static STORES: Once = Once::new();
    STORES.call_once(|| {
        let slides = concat!(env!("CARGO_MANIFEST_DIR"), "/../../guides/slides");
        let slides = std::fs::canonicalize(slides).unwrap();
        let store =
            |name| format!("[[storage]]\nname = \"{name}\"\nkind = \"posix\"\nroot = {slides:?}\n");
        let text = store("demo") + &store("codes");
        patina_slide::locations::set(patina_slide::locations::parse(&text).unwrap());
    });
}
