//! `patina --headless`: the real viewer with no window.
//!
//! The app runs inside an offscreen egui harness that renders with wgpu,
//! the same way the UI tests do, so screenshots match the desktop app.
//! Useful with `--mcp` on servers and in CI, where agents drive the viewer
//! and look at it through screenshots.

use egui_kittest::Harness;

use crate::{StartOptions, ViewerApp};

/// Run until the `quit` command (or, with `--mcp`, until the client closes
/// stdin). Returns false if a script step failed.
pub fn run_headless(options: StartOptions, size: [f32; 2]) -> Result<(), String> {
    let mut h: Harness<'static, ViewerApp> = Harness::builder()
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(1.0)
        .wgpu()
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    loop {
        // Kittest does not call `raw_input_hook`, so hand injected input to
        // the harness here; without it `key` and `click` never finished.
        if let Some(events) = h.state_mut().take_input_frame() {
            for e in events {
                h.event(e);
            }
        }
        h.step();
        if h.state().wants_render() {
            let img = h.render()?;
            let (w, hgt) = (img.width() as usize, img.height() as usize);
            let color = egui::ColorImage::from_rgba_unmultiplied([w, hgt], img.as_raw());
            h.state_mut().deliver_render(color);
            continue;
        }
        if h.state().quit_requested() {
            return Ok(());
        }
        // Tiles load on worker threads; idle gently between frames.
        let idle = h.state().is_settled() && !h.state().automation_busy();
        std::thread::sleep(std::time::Duration::from_millis(if idle { 20 } else { 4 }));
    }
}
