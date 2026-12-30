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

use std::sync::OnceLock;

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
