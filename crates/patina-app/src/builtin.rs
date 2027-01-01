//! The built-in commands. They register through the same
//! [`patina_api::Registry`] as any extension, so this file doubles as an
//! example of writing one.
//!
//! Plain letters belong to the drawing tools, as in QuPath (M, R, O, L, P, V,
//! B, period), so the overview, scale bar and display reset use Shift.

use patina_api::{
    Command, DisplayAdjust, Extension, Key, Layer, Menu, Modifiers, RangePreset, Registry, Viewer,
};

/// Fraction of the canvas an arrow key pans.
const PAN_STEP: f64 = 0.25;
/// Zoom step for the keyboard and menus.
const ZOOM_STEP: f64 = 1.5;

pub struct Builtins;

/// Keys 1 to 9 toggle channels 1 to 9, as in QuPath.
const CHANNEL_KEYS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

const CHANNEL_IDS: [&str; 9] = [
    "image.channel-1",
    "image.channel-2",
    "image.channel-3",
    "image.channel-4",
    "image.channel-5",
    "image.channel-6",
    "image.channel-7",
    "image.channel-8",
    "image.channel-9",
];

const CHANNEL_LABELS: [&str; 9] = [
    "Toggle channel 1",
    "Toggle channel 2",
    "Toggle channel 3",
    "Toggle channel 4",
    "Toggle channel 5",
    "Toggle channel 6",
    "Toggle channel 7",
    "Toggle channel 8",
    "Toggle channel 9",
];

const CHANNEL_DESCS: [&str; 9] = [
    "Show or hide channel 1 of a multichannel slide.",
    "Show or hide channel 2 of a multichannel slide.",
    "Show or hide channel 3 of a multichannel slide.",
    "Show or hide channel 4 of a multichannel slide.",
    "Show or hide channel 5 of a multichannel slide.",
    "Show or hide channel 6 of a multichannel slide.",
    "Show or hide channel 7 of a multichannel slide.",
    "Show or hide channel 8 of a multichannel slide.",
    "Show or hide channel 9 of a multichannel slide.",
];

/// Change every channel display with `f`, then report a failure (such as
/// no multichannel slide) in the status bar.
fn edit_channels(v: &mut dyn Viewer, f: impl Fn(usize, &mut patina_api::ChannelDisplay)) {
    let mut d = v.channel_displays();
    if d.is_empty() {
        v.notify("This slide has no separate channels".into());
        return;
    }
    for (i, c) in d.iter_mut().enumerate() {
        f(i, c);
    }
    if let Err(e) = v.set_channel_displays(d) {
        v.notify_error(e);
    }
}

fn preset(p: RangePreset) -> impl Fn(&mut dyn Viewer) + Send + Sync {
    move |v: &mut dyn Viewer| {
        if let Err(e) = v.apply_range_preset(p, None) {
            v.notify_error(e);
        }
    }
}

fn toggle(layer: Layer) -> impl Fn(&mut dyn Viewer) + Send + Sync {
    move |v: &mut dyn Viewer| {
        let on = v.layer_visible(layer);
        v.set_layer_visible(layer, !on);
    }
}

impl Extension for Builtins {
    fn name(&self) -> &'static str {
        "builtin"
    }

    fn register(&self, r: &mut Registry) {
        let none = Modifiers::NONE;
        let cmd = Modifiers::COMMAND;
        let shift = Modifiers::SHIFT;

        // File
        r.add(
            Command::new("file.open", "Open slide…", Menu::File, |v| {
                v.request_open_file()
            })
            .shortcut(cmd, Key::O)
            .describe("Show the file dialog and open a slide file."),
        );
        r.add(
            Command::new(
                "file.open-folder",
                "Open folder (OME-Zarr or DICOM)…",
                Menu::File,
                |v| v.request_open_folder(),
            )
            // Shift+Cmd+O is Open project, as in QuPath.
            .shortcut(cmd | Modifiers::ALT, Key::O)
            .describe(
                "Show a folder dialog and open an OME-Zarr (.zarr) folder, or a folder of CT, MRI or PET DICOM files in the slice viewer.",
            ),
        );
        r.add(
            Command::new("file.open-url", "Open from server…", Menu::File, |v| {
                v.request_open_url()
            })
            .shortcut(cmd, Key::L)
            .describe("Ask for a Patina server or slide URL and open it."),
        );
        r.add(
            Command::new("file.demo", "Open demo slide", Menu::File, |v| {
                v.open_demo()
            })
            .describe("Open the generated H&E-like demo slide."),
        );
        r.add(
            Command::new(
                "file.demo-multiplex",
                "Open multiplex demo slide",
                Menu::File,
                |v| v.open_demo_multiplex(),
            )
            .describe("Open the generated 6-channel, 16-bit multiplex demo slide."),
        );

        // View
        r.add(
            Command::new("view.zoom-in", "Zoom in", Menu::View, |v| {
                v.zoom_by(ZOOM_STEP)
            })
            .shortcut(none, Key::Plus)
            .shortcut(none, Key::Equals)
            .needs_slide()
            .on_pane()
            .describe("Zoom in 1.5 times about the centre of the view."),
        );
        r.add(
            Command::new("view.zoom-out", "Zoom out", Menu::View, |v| {
                v.zoom_by(1.0 / ZOOM_STEP)
            })
            .shortcut(none, Key::Minus)
            .needs_slide()
            .on_pane()
            .describe("Zoom out 1.5 times about the centre of the view."),
        );
        r.add(
            Command::new("view.fit", "Fit slide", Menu::View, |v| v.zoom_to_fit())
                .shortcut(none, Key::Num0)
                .needs_slide()
                .on_pane()
                .describe("Zoom out to show the whole slide."),
        );
        r.add(
            // 1 to 9 toggle channels, so 1:1 is Cmd/Ctrl+0, as in Preview.
            Command::new("view.native", "Actual pixels (1:1)", Menu::View, |v| {
                v.zoom_to_native()
            })
            .shortcut(cmd, Key::Num0)
            .needs_slide()
            .on_pane()
            .describe("Zoom to one slide pixel per screen pixel."),
        );
        for (id, label, key, dx, dy) in [
            ("view.pan-left", "Pan left", Key::ArrowLeft, -PAN_STEP, 0.0),
            (
                "view.pan-right",
                "Pan right",
                Key::ArrowRight,
                PAN_STEP,
                0.0,
            ),
            ("view.pan-up", "Pan up", Key::ArrowUp, 0.0, -PAN_STEP),
            ("view.pan-down", "Pan down", Key::ArrowDown, 0.0, PAN_STEP),
        ] {
            r.add(
                Command::new(id, label, Menu::View, move |v| v.pan_by_fraction(dx, dy))
                    .shortcut(none, key)
                    .needs_slide()
                    .on_pane()
                    .hidden()
                    .describe("Pan a quarter of the view."),
            );
        }
        r.add(
            Command::new(
                "view.overview",
                "Overview map",
                Menu::View,
                toggle(Layer::Overview),
            )
            .shortcut(shift, Key::O)
            .describe("Show or hide the overview map."),
        );
        r.add(
            Command::new(
                "view.scale-bar",
                "Scale bar",
                Menu::View,
                toggle(Layer::ScaleBar),
            )
            .shortcut(shift, Key::B)
            .describe("Show or hide the scale bar."),
        );
        r.add(
            Command::new(
                "view.slide-panel",
                "Slide details",
                Menu::View,
                toggle(Layer::SlidePanel),
            )
            .shortcut(none, Key::I)
            .describe("Show or hide the slide details panel."),
        );

        // Image
        r.add(
            Command::new(
                "image.adjust-panel",
                "Brightness and contrast",
                Menu::View,
                toggle(Layer::AdjustPanel),
            )
            .shortcut(none, Key::A)
            .describe("Show or hide the brightness, contrast and gamma panel."),
        );
        r.add(
            Command::new("image.reset", "Reset display", Menu::View, |v| {
                v.set_display_adjust(DisplayAdjust::IDENTITY);
            })
            .shortcut(shift, Key::R)
            .on_pane()
            .describe("Reset brightness, contrast and gamma to unchanged."),
        );
        r.add(
            Command::with_args(
                "image.adjust",
                "Set brightness and contrast",
                Menu::View,
                serde_json::json!({"type": "object", "properties": {
                    "brightness": {"type": "number", "description": "-1 to 1; 0 leaves it unchanged."},
                    "contrast": {"type": "number", "description": "0 to 4; 1 leaves it unchanged."},
                    "gamma": {"type": "number", "description": "0.1 to 5; 1 leaves it unchanged."}
                }}),
                |v, args| {
                    let mut a = v.display_adjust();
                    if let Some(x) = args["brightness"].as_f64() {
                        a.brightness = x as f32;
                    }
                    if let Some(x) = args["contrast"].as_f64() {
                        a.contrast = x as f32;
                    }
                    if let Some(x) = args["gamma"].as_f64() {
                        a.gamma = x as f32;
                    }
                    v.set_display_adjust(a);
                    let a = v.display_adjust();
                    Ok(serde_json::json!({
                        "brightness": a.brightness, "contrast": a.contrast, "gamma": a.gamma
                    }))
                },
            )
            .hidden()
            .needs_slide()
            .on_pane()
            .describe(
                "Set the display's brightness, contrast and gamma (only the ones given). \
                 Changes the picture only; measurements use the raw pixels.",
            ),
        );

        // Channels of multichannel (fluorescence, multiplex) slides.
        r.add(
            Command::new(
                "image.auto-range",
                "Auto range",
                Menu::View,
                preset(RangePreset::Auto),
            )
            .needs_slide()
            .on_pane()
            .describe("Set every channel's display range: black at its background level, the brightest 0.1% of pixels saturated, or fewer where tissue is a small part of the slide."),
        );
        r.add(
            Command::new(
                "image.min-max-range",
                "Min/Max range",
                Menu::View,
                preset(RangePreset::MinMax),
            )
            .needs_slide()
            .on_pane()
            .describe("Set every channel's display range to its smallest and largest value."),
        );
        r.add(
            Command::new(
                "image.full-range",
                "Full range",
                Menu::View,
                preset(RangePreset::Full),
            )
            .needs_slide()
            .on_pane()
            .describe(
                "Set every channel's display range to the whole pixel type, such as 0 to 65535.",
            ),
        );
        r.add(
            Command::new("image.reset-channels", "Reset channels", Menu::View, |v| {
                let Some(info) = v.slide_info() else { return };
                let fresh = patina_api::ChannelDisplay::defaults(&info.channels);
                if fresh.is_empty() {
                    v.notify("This slide has no separate channels".into());
                    return;
                }
                if let Err(e) = v
                    .set_channel_displays(fresh)
                    .and_then(|()| v.apply_range_preset(RangePreset::Auto, None))
                {
                    v.notify_error(e);
                }
            })
            .needs_slide()
            .on_pane()
            .describe("Put every channel back to its default colour, visibility and Auto range."),
        );
        r.add(
            Command::new(
                "image.show-all-channels",
                "Show all channels",
                Menu::View,
                |v| edit_channels(v, |_, c| c.visible = true),
            )
            .needs_slide()
            .on_pane()
            .describe("Show every channel of a multichannel slide."),
        );
        r.add(
            Command::new(
                "image.hide-all-channels",
                "Hide all channels",
                Menu::View,
                |v| edit_channels(v, |_, c| c.visible = false),
            )
            .needs_slide()
            .on_pane()
            .describe("Hide every channel of a multichannel slide."),
        );
        for (n, (((id, label), key), desc)) in CHANNEL_IDS
            .into_iter()
            .zip(CHANNEL_LABELS)
            .zip(CHANNEL_KEYS)
            .zip(CHANNEL_DESCS)
            .enumerate()
        {
            r.add(
                Command::new(id, label, Menu::View, move |v| {
                    if v.channel_displays().len() <= n {
                        v.notify(format!("This slide has no channel {}", n + 1));
                        return;
                    }
                    edit_channels(v, |i, c| {
                        if i == n {
                            c.visible = !c.visible;
                        }
                    });
                })
                .shortcut(none, key)
                .needs_slide()
                .on_pane()
                .on_pane()
                .hidden()
                .describe(desc),
            );
        }

        // Annotations, drawing tools, undo and state reads.
        crate::objects::register(r);
        crate::channel_views::register(r);
        crate::clean_names::register(r);
    }
}

/// Which layers commands toggle; used to show check marks in menus.
pub fn toggled_layer(id: &str) -> Option<Layer> {
    match id {
        "view.overview" => Some(Layer::Overview),
        "view.scale-bar" => Some(Layer::ScaleBar),
        "view.slide-panel" => Some(Layer::SlidePanel),
        "image.adjust-panel" => Some(Layer::AdjustPanel),
        other => crate::objects::toggled_layer(other),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    #[test]
    fn no_two_commands_share_a_shortcut() {
        let r = crate::extensions::registry();
        let mut seen: HashMap<String, &str> = HashMap::new();
        for c in r.commands() {
            for sc in &c.shortcuts {
                let key = format!("{:?}+{:?}", sc.modifiers, sc.logical_key);
                if let Some(other) = seen.insert(key.clone(), c.id) {
                    panic!("{key} is on both {other} and {}", c.id);
                }
            }
        }
    }
}
