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
        h.state().flush_gpu();
        // Tiles load on worker threads; idle gently between frames.
        let idle = h.state().is_settled() && !h.state().automation_busy();
        std::thread::sleep(std::time::Duration::from_millis(if idle { 20 } else { 4 }));
    }
}

/// Seconds between the pictures of a recording.
const FRAME: f32 = 0.08;
/// A wait for tiles or an alignment is shown for this long, then cut.
const WAIT: f32 = 1.5;

/// `patina --record-guide`: play a guided demo by itself and save it as an
/// animated GIF. The demo gets a settings folder of its own, and fails here
/// just as it does in the tests if a step does not do what it should.
pub fn record_guide(id: &str, out: &std::path::Path, size: [f32; 2]) -> Result<(), String> {
    let config = std::env::temp_dir().join(format!("patina-record-{}", std::process::id()));
    std::fs::create_dir_all(&config).map_err(|e| e.to_string())?;
    let options = StartOptions {
        config_dir: Some(config.clone()),
        panels_collapsed: true,
        ..Default::default()
    };
    let mut h: Harness<'static, ViewerApp> = Harness::builder()
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(1.0)
        .with_step_dt(FRAME)
        .wgpu()
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    h.run_steps(4);
    let start = patina_api::json!({ "guide": id, "play": true });
    h.state_mut()
        .invoke("guide.start", &start, crate::Source::Agent)?;
    // Its slides are on their way.
    while h.state().guide_step().is_none() {
        if let Some(Err(e)) = h.state().guide_finished() {
            return Err(e);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.step();
    }
    let mut gif = Gif::new(out, size)?;
    let (mut waited, mut after) = (0.0, 0);
    let end = loop {
        if let Some(events) = h.state_mut().take_input_frame() {
            h.input_mut().events.extend(events);
        }
        h.step();
        let busy = !h.state().is_settled() && !h.state().automation_busy();
        waited = if busy { waited + FRAME } else { 0.0 };
        if waited > WAIT {
            std::thread::sleep(std::time::Duration::from_millis(5));
            continue;
        }
        gif.add(&h.render()?)?;
        match h.state().guide_finished() {
            // Time to read the last step before it starts over.
            Some(Ok(())) if after < (5.0 / FRAME) as u32 => after += 1,
            Some(end) => break end,
            None => {}
        }
    };
    let _ = std::fs::remove_dir_all(config);
    end?;
    gif.finish()
}

/// Writes only what changed since the last picture, and nothing while
/// nothing changes.
struct Gif {
    out: gif::Encoder<std::io::BufWriter<std::fs::File>>,
    last: Vec<u8>,
    /// The next frame to write: how long it shows is known once it changes.
    held: Option<gif::Frame<'static>>,
}

impl Gif {
    fn new(path: &std::path::Path, [w, h]: [f32; 2]) -> Result<Self, String> {
        let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let file = std::io::BufWriter::new(file);
        let mut out =
            gif::Encoder::new(file, w as u16, h as u16, &[]).map_err(|e| e.to_string())?;
        out.set_repeat(gif::Repeat::Infinite)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            out,
            last: Vec::new(),
            held: None,
        })
    }

    fn add(&mut self, img: &image::RgbaImage) -> Result<(), String> {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let new = img.as_raw();
        // The box that changed. All of the first picture.
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        if self.last.len() == new.len() {
            let (old, now) = (self.last.as_chunks::<4>().0, new.as_chunks::<4>().0);
            for (i, (a, b)) in old.iter().zip(now).enumerate() {
                if a != b {
                    let (x, y) = (i % w, i / w);
                    (x0, y0) = (x0.min(x), y0.min(y));
                    (x1, y1) = (x1.max(x + 1), y1.max(y + 1));
                }
            }
        } else {
            (x0, y0, x1, y1) = (0, 0, w, h);
        }
        let shown = (FRAME * 100.0).round() as u16;
        if x1 == 0 {
            if let Some(f) = &mut self.held {
                f.delay += shown;
            }
            return Ok(());
        }
        let mut part = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * w + x) * 4;
                // Clear where nothing changed: it packs better, and the
                // colours go to what did.
                let same = self.last.len() == new.len() && self.last[i..i + 4] == new[i..i + 4];
                part.extend_from_slice(if same { &[0, 0, 0, 0] } else { &new[i..i + 4] });
            }
        }
        let mut frame =
            gif::Frame::from_rgba_speed((x1 - x0) as u16, (y1 - y0) as u16, &mut part, 10);
        (frame.left, frame.top, frame.delay) = (x0 as u16, y0 as u16, shown);
        frame.dispose = gif::DisposalMethod::Keep;
        self.write()?;
        self.held = Some(frame);
        self.last.clone_from(new);
        Ok(())
    }

    fn write(&mut self) -> Result<(), String> {
        match self.held.take() {
            Some(f) => self.out.write_frame(&f).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    fn finish(mut self) -> Result<(), String> {
        // The end of the file is written when the encoder is dropped.
        self.write()
    }
}
