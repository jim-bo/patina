//! The built-in commands. They register through the same
//! [`patina_api::Registry`] as any extension, so this file doubles as an
//! example of writing one.
//!
//! Plain letters belong to the drawing tools, as in QuPath (M, R, O, L, P, V,
//! B, period), so the overview, scale bar and display reset use Shift.

use patina_api::{
    Command, DisplayAdjust, Extension, Key, Layer, Menu, Modifiers, Registry, Viewer,
};

/// Fraction of the canvas an arrow key pans.
const PAN_STEP: f64 = 0.25;
/// Zoom step for the keyboard and menus.
const ZOOM_STEP: f64 = 1.5;

pub struct Builtins;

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
            .describe("Zoom in 1.5 times about the centre of the view."),
        );
        r.add(
            Command::new("view.zoom-out", "Zoom out", Menu::View, |v| {
                v.zoom_by(1.0 / ZOOM_STEP)
            })
            .shortcut(none, Key::Minus)
            .needs_slide()
            .describe("Zoom out 1.5 times about the centre of the view."),
        );
        r.add(
            Command::new("view.fit", "Fit slide", Menu::View, |v| v.zoom_to_fit())
                .shortcut(none, Key::Num0)
                .needs_slide()
                .describe("Zoom out to show the whole slide."),
        );
        r.add(
            Command::new("view.native", "Actual pixels (1:1)", Menu::View, |v| {
                v.zoom_to_native()
            })
            .shortcut(none, Key::Num1)
            .needs_slide()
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
                Menu::Image,
                toggle(Layer::AdjustPanel),
            )
            .shortcut(none, Key::A)
            .describe("Show or hide the brightness, contrast and gamma panel."),
        );
        r.add(
            Command::new("image.reset", "Reset display", Menu::Image, |v| {
                v.set_display_adjust(DisplayAdjust::IDENTITY);
            })
            .shortcut(shift, Key::R)
            .describe("Reset brightness, contrast and gamma to unchanged."),
        );

        // Annotations, drawing tools, undo and state reads.
        crate::objects::register(r);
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
