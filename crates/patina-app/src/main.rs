//! `patina [SLIDE] [--demo] [--zoom F] [--screenshot OUT.png]`

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    use patina_app::{StartOptions, ViewerApp};

    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu=warn,naga=warn"),
    )
    .init();

    let mut opts = StartOptions::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--demo") => opts.demo = true,
            Some("--zoom") => {
                opts.zoom = args.next().and_then(|v| v.to_str()?.parse().ok());
            }
            Some("--screenshot") => opts.screenshot = args.next().map(Into::into),
            Some("-h" | "--help") => {
                println!("Usage: patina [SLIDE] [--demo] [--zoom FACTOR] [--screenshot OUT.png]");
                return Ok(());
            }
            _ => opts.path = Some(arg.into()),
        }
    }

    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Patina")
            .with_inner_size([1280.0, 800.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Patina",
        native,
        Box::new(move |cc| Ok(Box::new(ViewerApp::new(cc, opts)))),
    )
}

#[cfg(target_arch = "wasm32")]
fn main() {
    // The browser entry point arrives with the web build (Phase 5). The
    // library already compiles for wasm32; CI checks that.
}
