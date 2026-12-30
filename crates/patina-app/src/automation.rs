//! Scripted control of the real app, for end-to-end tests and inspection.
//!
//! `patina --automation script.txt` runs one command per line and quits;
//! `patina --automation-port 7878` takes the same commands over a local TCP
//! socket, one per line, and answers each with one line of JSON. Input
//! commands (`click`, `drag`, `scroll`, `key`) inject real pointer and
//! keyboard events into egui, so they exercise the same code paths as a
//! person using the app.
//!
//! ```text
//! # comments and blank lines are ignored
//! open http://127.0.0.1:7171/slides/demo   # a file path or server URL
//! demo | demo-multiplex
//! fit | zoom-native | zoom F (times the fit zoom) | zoom-by F
//! center X Y            # level-0 pixels
//! pan DX DY             # screen points
//! adjust B C G          # brightness, contrast, gamma
//! channel I on|off|toggle
//! channel-range I MIN MAX   # display range in the image's own units
//! channel-color I RRGGBB
//! range auto|min-max|full [I]   # every channel, or channel I
//! hover X Y             # move the pointer, for the pixel readout
//! pixel X Y             # JSON: raw values at level-0 pixel X Y
//! layer overview|scale-bar|slide-panel|adjust-panel on|off
//! run COMMAND-ID [JSON] # any registered command, e.g. view.zoom-in, or
//!                       # run objects.add {"rectangle": [0, 0, 500, 300], "class": "Tumor"}
//! key NAME [ctrl|shift|alt|cmd]...
//! click X Y | drag X0 Y0 X1 Y1 | scroll X Y DY
//! wait                  # until every visible tile and image has loaded
//! sleep MS
//! screenshot OUT.png    # waits first
//! capture window        # the whole window as it is now, also while something runs
//! capture [X0 Y0 X1 Y1] # the canvas (or a slide region) as base64 PNG in JSON
//! state                 # JSON: slide, viewport, level, channels, layers
//! commands              # JSON: every registered command, with descriptions
//! quit
//! ```

use egui::{Event, Key, Modifiers, PointerButton, Pos2};

/// One automation command.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    Open(String),
    Demo,
    DemoMultiplex,
    Fit,
    ZoomNative,
    Zoom(f64),
    ZoomBy(f64),
    Center(f64, f64),
    Pan(f64, f64),
    Adjust(f32, f32, f32),
    Channel(usize, Toggle),
    ChannelRange(usize, f32, f32),
    ChannelColor(usize, [u8; 3]),
    Range(patina_core::RangePreset, Option<usize>),
    Pixel(f64, f64),
    Hover(f32, f32),
    Layer(patina_api::Layer, bool),
    /// A registry command with JSON arguments (`{}` when none are given).
    Run(String, serde_json::Value),
    /// A registry command the person ran from the page's own controls (the
    /// HTML shell's buttons, `window.patina.act`): recorded as theirs, as a
    /// menu or toolbar click is, so it may do what only a person does
    /// (review an agent's finding, pause an agent).
    RunAsPerson(String, serde_json::Value),
    Key(Key, Modifiers),
    Click(f32, f32),
    Drag(f32, f32, f32, f32),
    Scroll(f32, f32, f32),
    Wait,
    Sleep(f64),
    /// Resize the window's inner area to this many points (not headless).
    Window(f32, f32),
    Screenshot(std::path::PathBuf),
    /// The canvas as a base64 PNG, optionally after fitting a slide region
    /// (`[x0, y0, x1, y1]`, level-0 pixels); the view is restored after.
    /// `max_size` caps the long edge in pixels (0 = no limit). With
    /// `window`, everything in the window as the person sees it (menus,
    /// panels and dialogs included), whether or not a slide is open.
    Capture {
        region: Option<[f64; 4]>,
        max_size: u32,
        window: bool,
    },
    /// `notes_ask` (with `question` once posted) or `notes_wait`: done when
    /// the person answers or does something, or after `timeout` seconds.
    NotesAwait {
        ask: bool,
        args: serde_json::Value,
        timeout: f64,
        since: u64,
        /// What the question's post returned.
        posted: Option<serde_json::Value>,
    },
    State,
    Commands,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    On,
    Off,
    Flip,
}

fn num<T: std::str::FromStr>(w: Option<&str>, what: &str) -> Result<T, String> {
    w.ok_or_else(|| format!("missing {what}"))?
        .parse()
        .map_err(|_| format!("{what} is not a number"))
}

/// Parse one line. `Ok(None)` for blank lines and comments.
pub fn parse(line: &str) -> Result<Option<Cmd>, String> {
    let raw_line = line;
    let line = line.split('#').next().unwrap_or("").trim();
    if line.is_empty() {
        return Ok(None);
    }
    let (verb, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let mut w = rest.split_whitespace();
    let cmd = match verb {
        "open" if !rest.is_empty() => Cmd::Open(rest.to_owned()),
        "demo" => Cmd::Demo,
        "demo-multiplex" => Cmd::DemoMultiplex,
        "fit" => Cmd::Fit,
        "zoom-native" => Cmd::ZoomNative,
        "zoom" => Cmd::Zoom(num(w.next(), "zoom factor")?),
        "zoom-by" => Cmd::ZoomBy(num(w.next(), "zoom factor")?),
        "center" => Cmd::Center(num(w.next(), "x")?, num(w.next(), "y")?),
        "pan" => Cmd::Pan(num(w.next(), "dx")?, num(w.next(), "dy")?),
        "adjust" => Cmd::Adjust(
            num(w.next(), "brightness")?,
            num(w.next(), "contrast")?,
            num(w.next(), "gamma")?,
        ),
        "channel" => {
            let i = num(w.next(), "channel index")?;
            let t = match w.next() {
                Some("on") => Toggle::On,
                Some("off") => Toggle::Off,
                Some("toggle") | None => Toggle::Flip,
                Some(o) => return Err(format!("channel state {o}: use on, off or toggle")),
            };
            Cmd::Channel(i, t)
        }
        "channel-range" => Cmd::ChannelRange(
            num(w.next(), "channel index")?,
            num(w.next(), "min")?,
            num(w.next(), "max")?,
        ),
        "channel-color" => {
            let i = num(w.next(), "channel index")?;
            // No leading #: that starts a comment.
            let hex = w.next().ok_or("missing colour")?;
            let v = u32::from_str_radix(hex, 16)
                .ok()
                .filter(|_| hex.len() == 6)
                .ok_or_else(|| format!("colour {hex}: use RRGGBB"))?;
            Cmd::ChannelColor(i, [(v >> 16) as u8, (v >> 8) as u8, v as u8])
        }
        "range" => {
            use patina_core::RangePreset;
            let p = match w.next() {
                Some("auto") => RangePreset::Auto,
                Some("min-max") => RangePreset::MinMax,
                Some("full") => RangePreset::Full,
                o => return Err(format!("range {o:?}: use auto, min-max or full")),
            };
            let ch = w
                .next()
                .map(|c| num(Some(c), "channel index"))
                .transpose()?;
            Cmd::Range(p, ch)
        }
        "pixel" => Cmd::Pixel(num(w.next(), "x")?, num(w.next(), "y")?),
        "hover" => Cmd::Hover(num(w.next(), "x")?, num(w.next(), "y")?),
        "layer" => {
            use patina_api::Layer;
            let layer = match w.next() {
                Some("overview") => Layer::Overview,
                Some("scale-bar") => Layer::ScaleBar,
                Some("slide-panel") => Layer::SlidePanel,
                Some("adjust-panel") => Layer::AdjustPanel,
                Some("detections") => Layer::Detections,
                Some("measurements") => Layer::MeasurementPanel,
                Some("gating") => Layer::GatingPanel,
                Some("lens") => Layer::Lens,
                Some("explore") => Layer::ExplorePanel,
                Some("density") => Layer::DensityMaps,
                Some("predictions") => Layer::Predictions,
                Some("notes") => Layer::Notes,
                Some("notes-panel") => Layer::NotesPanel,
                o => return Err(format!("unknown layer {o:?}")),
            };
            let on = match w.next() {
                Some("on") => true,
                Some("off") => false,
                o => return Err(format!("layer state {o:?}: use on or off")),
            };
            Cmd::Layer(layer, on)
        }
        "run" if !rest.is_empty() => {
            let (id, json) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let args = if json.trim().is_empty() {
                serde_json::json!({})
            } else {
                // Comments were cut at '#', so JSON with '#' (colours) needs
                // the raw line.
                let raw = raw_line.trim();
                let raw_json = raw
                    .split_once(char::is_whitespace)
                    .and_then(|(_, r)| r.trim().split_once(char::is_whitespace))
                    .map_or("", |(_, j)| j);
                serde_json::from_str(raw_json)
                    .or_else(|_| serde_json::from_str(json))
                    .map_err(|e| format!("arguments for {id} are not JSON: {e}"))?
            };
            Cmd::Run(id.to_owned(), args)
        }
        "key" => {
            let name = w.next().ok_or("missing key name")?;
            let key = Key::from_name(name).ok_or_else(|| format!("unknown key {name}"))?;
            let mut m = Modifiers::NONE;
            for part in w {
                m |= match part {
                    "ctrl" => Modifiers::CTRL,
                    "shift" => Modifiers::SHIFT,
                    "alt" => Modifiers::ALT,
                    "cmd" => Modifiers::COMMAND,
                    o => return Err(format!("unknown modifier {o}")),
                };
            }
            Cmd::Key(key, m)
        }
        "click" => Cmd::Click(num(w.next(), "x")?, num(w.next(), "y")?),
        "drag" => Cmd::Drag(
            num(w.next(), "x0")?,
            num(w.next(), "y0")?,
            num(w.next(), "x1")?,
            num(w.next(), "y1")?,
        ),
        "scroll" => Cmd::Scroll(
            num(w.next(), "x")?,
            num(w.next(), "y")?,
            num(w.next(), "dy")?,
        ),
        "wait" => Cmd::Wait,
        "sleep" => Cmd::Sleep(num(w.next(), "milliseconds")?),
        "window" => Cmd::Window(num(w.next(), "width")?, num(w.next(), "height")?),
        "screenshot" if !rest.is_empty() => Cmd::Screenshot(rest.into()),
        // The window as it is now, also while something runs.
        "capture" if rest == "window" => Cmd::Capture {
            region: None,
            max_size: 1568,
            window: true,
        },
        "capture" => {
            let n: Vec<f64> = w
                .map(|x| x.parse().map_err(|_| format!("{x} is not a number")))
                .collect::<Result<_, _>>()?;
            let region = match n.len() {
                0 => None,
                4 => Some([n[0], n[1], n[2], n[3]]),
                _ => return Err("capture takes no region or X0 Y0 X1 Y1".into()),
            };
            Cmd::Capture {
                region,
                max_size: 1024,
                window: false,
            }
        }
        "state" => Cmd::State,
        "commands" => Cmd::Commands,
        "quit" | "exit" => Cmd::Quit,
        _ => return Err(format!("unknown command: {line}")),
    };
    Ok(Some(cmd))
}

/// Parse a whole script, reporting the first bad line.
pub fn parse_script(text: &str) -> Result<Vec<Cmd>, String> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        match parse(line) {
            Ok(Some(c)) => out.push(c),
            Ok(None) => {}
            Err(e) => return Err(format!("line {}: {e}", n + 1)),
        }
    }
    Ok(out)
}

/// The per-frame event batches that make up an input command. One batch is
/// fed to egui each frame, so a drag spans several frames like a real one.
pub fn input_frames(cmd: &Cmd) -> Vec<Vec<Event>> {
    let press = |p: Pos2, pressed: bool| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    match *cmd {
        Cmd::Click(x, y) => {
            let p = Pos2::new(x, y);
            vec![
                vec![Event::PointerMoved(p)],
                vec![press(p, true)],
                vec![press(p, false)],
                vec![],
            ]
        }
        Cmd::Drag(x0, y0, x1, y1) => {
            let (a, b) = (Pos2::new(x0, y0), Pos2::new(x1, y1));
            let mut f = vec![vec![Event::PointerMoved(a)], vec![press(a, true)]];
            const STEPS: usize = 10;
            for i in 1..=STEPS {
                f.push(vec![Event::PointerMoved(
                    a.lerp(b, i as f32 / STEPS as f32),
                )]);
            }
            f.push(vec![press(b, false)]);
            f.push(vec![]);
            f
        }
        Cmd::Scroll(x, y, dy) => vec![
            vec![Event::PointerMoved(Pos2::new(x, y))],
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, dy),
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            }],
            vec![],
            vec![],
        ],
        Cmd::Hover(x, y) => vec![vec![Event::PointerMoved(Pos2::new(x, y))], vec![], vec![]],
        Cmd::Key(key, modifiers) => {
            let ev = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            vec![vec![ev(true)], vec![ev(false)], vec![]]
        }
        _ => Vec::new(),
    }
}

/// A line of JSON for a socket reply.
pub fn reply(result: Result<serde_json::Value, String>) -> String {
    match result {
        Ok(v) => serde_json::json!({ "ok": true, "result": v }).to_string(),
        Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_script() {
        let s = parse_script(
            "# demo\nopen http://127.0.0.1:7171/slides/demo\nzoom 4\n\nchannel 2 off\nkey O ctrl\ndrag 1 2 3 4 # pan\nchannel-range 1 100 4000.5\nchannel-color 2 FF0080\nrange auto\nrange min-max 3\npixel 10 20\nscreenshot out/a b.png\nquit\n",
        )
        .unwrap();
        assert_eq!(
            s,
            vec![
                Cmd::Open("http://127.0.0.1:7171/slides/demo".into()),
                Cmd::Zoom(4.0),
                Cmd::Channel(2, Toggle::Off),
                Cmd::Key(Key::O, Modifiers::CTRL),
                Cmd::Drag(1.0, 2.0, 3.0, 4.0),
                Cmd::ChannelRange(1, 100.0, 4000.5),
                Cmd::ChannelColor(2, [255, 0, 0x80]),
                Cmd::Range(patina_core::RangePreset::Auto, None),
                Cmd::Range(patina_core::RangePreset::MinMax, Some(3)),
                Cmd::Pixel(10.0, 20.0),
                Cmd::Screenshot("out/a b.png".into()),
                Cmd::Quit,
            ]
        );
    }

    #[test]
    fn reports_bad_lines() {
        assert_eq!(
            parse_script("fit\nzoom x").unwrap_err(),
            "line 2: zoom factor is not a number"
        );
        assert!(parse("run objects.add {not json").is_err());
        assert_eq!(
            parse(r##"run objects.add {"rectangle": [1, 2, 3, 4], "color": "#ff0000"}"##)
                .unwrap()
                .unwrap(),
            Cmd::Run(
                "objects.add".into(),
                serde_json::json!({"rectangle": [1, 2, 3, 4], "color": "#ff0000"})
            )
        );
        assert_eq!(
            parse("capture 0 0 10 10").unwrap().unwrap(),
            Cmd::Capture {
                region: Some([0.0, 0.0, 10.0, 10.0]),
                max_size: 1024,
                window: false,
            }
        );
        assert!(parse("frobnicate").is_err());
    }

    #[test]
    fn drag_spans_frames_and_releases() {
        let f = input_frames(&Cmd::Drag(0.0, 0.0, 100.0, 0.0));
        assert!(f.len() > 5);
        assert!(matches!(
            f[f.len() - 2][0],
            Event::PointerButton { pressed: false, .. }
        ));
    }
}
