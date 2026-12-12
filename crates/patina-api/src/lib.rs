//! The extension surface of Patina.
//!
//! Patina has no runtime plugin system. To add a feature you write a normal
//! Rust crate against this one, implement [`Extension`], and list it in
//! `patina-app` behind a Cargo feature. The app's own built-in commands
//! register through the same [`Registry`], so they double as examples.
//!
//! This crate is kept small on purpose; changes here are deliberate. Phase 1
//! has commands only. Tools, panels and importers join in later phases.
//!
//! The registry is also how agents and scripts drive the app: every action
//! should be a command here, never UI-only, so the `--automation` protocol
//! and the planned MCP server (`patina --mcp`) can list and run it. Give
//! each command a [`Command::describe`] sentence; it becomes the tool
//! description agents read.
//!
//! ```
//! use patina_api::{Command, Extension, Menu, Registry, Viewer};
//!
//! struct ZoomTwice;
//!
//! impl Extension for ZoomTwice {
//!     fn name(&self) -> &'static str {
//!         "zoom-twice"
//!     }
//!     fn register(&self, registry: &mut Registry) {
//!         registry.add(
//!             Command::new("example.zoom-4x", "Zoom in 4×", Menu::View, |v: &mut dyn Viewer| {
//!                 v.zoom_by(4.0)
//!             })
//!             .needs_slide(),
//!         );
//!     }
//! }
//!
//! let mut registry = Registry::default();
//! ZoomTwice.register(&mut registry);
//! assert!(registry.get("example.zoom-4x").is_some());
//! ```

use std::fmt;

pub use egui::{Key, KeyboardShortcut, Modifiers};
pub use patina_core::{
    ChannelDisplay, ChannelStats, DisplayAdjust, PixelType, RangePreset, SlideInfo, Viewport,
};

/// Optional parts of the viewer that commands can show or hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    /// The thumbnail map in the corner of the canvas.
    Overview,
    /// The scale bar in the corner of the canvas.
    ScaleBar,
    /// The side panel with slide details, label and macro images.
    SlidePanel,
    /// The side panel with channel display ranges, brightness, contrast and
    /// gamma.
    AdjustPanel,
}

/// The viewer as commands see it.
///
/// The app implements this; commands get `&mut dyn Viewer` and never touch
/// egui state directly, so they are easy to test with a mock.
pub trait Viewer {
    fn has_slide(&self) -> bool;
    fn slide_info(&self) -> Option<&SlideInfo>;
    fn viewport(&self) -> Option<Viewport>;
    fn set_viewport(&mut self, viewport: Viewport);

    /// Zoom about the centre of the canvas.
    fn zoom_by(&mut self, factor: f64);
    /// Show the whole slide.
    fn zoom_to_fit(&mut self);
    /// One level-0 slide pixel per physical screen pixel.
    fn zoom_to_native(&mut self);
    /// Pan by a fraction of the canvas size; `(0.5, 0.0)` moves half a
    /// screen to the right.
    fn pan_by_fraction(&mut self, fx: f64, fy: f64);

    fn display_adjust(&self) -> DisplayAdjust;
    fn set_display_adjust(&mut self, adjust: DisplayAdjust);

    fn layer_visible(&self, layer: Layer) -> bool;
    fn set_layer_visible(&mut self, layer: Layer, visible: bool);

    /// Open the generated demo slide.
    fn open_demo(&mut self);
    /// Open the generated multiplex demo slide (6 channels, 16-bit).
    fn open_demo_multiplex(&mut self);
    /// Ask the app to show its open-file dialog.
    fn request_open_file(&mut self);
    /// Ask the app to show its open-URL dialog.
    fn request_open_url(&mut self);
    /// Show a short message in the status bar.
    fn notify(&mut self, message: String);

    /// How each channel of a multichannel slide is shown, in channel order.
    /// Empty for RGB slides and when no slide is open.
    fn channel_displays(&self) -> Vec<ChannelDisplay>;
    /// Replace the channel displays. Must have one entry per channel;
    /// returns an error otherwise or when no multichannel slide is open.
    fn set_channel_displays(&mut self, displays: Vec<ChannelDisplay>) -> Result<(), String>;
    /// Intensity statistics per channel, once they have been read from a
    /// low-resolution level. `None` while loading and for RGB slides.
    fn channel_stats(&self) -> Option<Vec<ChannelStats>>;
    /// Set the display range of one channel, or every channel for `None`,
    /// from a preset. Auto and Min/Max read statistics first if needed.
    fn apply_range_preset(
        &mut self,
        preset: RangePreset,
        channel: Option<usize>,
    ) -> Result<(), String>;
    /// Raw values at level-0 pixel (`x`, `y`), one per channel (R, G, B for
    /// RGB slides), read from the full-resolution level.
    fn pixel_values(&self, x: f64, y: f64) -> Result<Vec<f32>, String>;
}

/// Top-level menus a command can appear in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Menu {
    File,
    View,
    Image,
}

impl Menu {
    pub const ALL: [Menu; 3] = [Menu::File, Menu::View, Menu::Image];

    pub fn title(self) -> &'static str {
        match self {
            Menu::File => "File",
            Menu::View => "View",
            Menu::Image => "Image",
        }
    }
}

type Action = Box<dyn Fn(&mut dyn Viewer) + Send + Sync>;

/// An action with a menu entry and an optional keyboard shortcut.
pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    /// One sentence on what the command does, for agents and tooltips.
    pub description: &'static str,
    pub menu: Menu,
    /// Keyboard shortcuts; the first is shown in menus.
    pub shortcuts: Vec<KeyboardShortcut>,
    /// Disabled while no slide is open.
    pub needs_slide: bool,
    /// Left out of menus (still reachable by shortcut).
    pub hidden: bool,
    action: Action,
}

impl Command {
    /// `id` should be namespaced, such as `view.zoom-in` or
    /// `my-extension.do-thing`.
    pub fn new(
        id: &'static str,
        label: &'static str,
        menu: Menu,
        action: impl Fn(&mut dyn Viewer) + Send + Sync + 'static,
    ) -> Self {
        Self {
            id,
            label,
            description: "",
            menu,
            shortcuts: Vec::new(),
            needs_slide: false,
            hidden: false,
            action: Box::new(action),
        }
    }

    /// Add a keyboard shortcut. Call again for alternatives.
    pub fn shortcut(mut self, modifiers: Modifiers, key: Key) -> Self {
        self.shortcuts.push(KeyboardShortcut::new(modifiers, key));
        self
    }

    /// Set the description agents and tooltips show.
    pub fn describe(mut self, description: &'static str) -> Self {
        self.description = description;
        self
    }

    pub fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }

    pub fn needs_slide(mut self) -> Self {
        self.needs_slide = true;
        self
    }

    pub fn enabled(&self, viewer: &dyn Viewer) -> bool {
        !self.needs_slide || viewer.has_slide()
    }

    /// Run the command if it is enabled. Returns whether it ran.
    pub fn run(&self, viewer: &mut dyn Viewer) -> bool {
        if !self.enabled(viewer) {
            return false;
        }
        (self.action)(viewer);
        true
    }
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Command")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("menu", &self.menu)
            .field("shortcuts", &self.shortcuts)
            .finish_non_exhaustive()
    }
}

/// Everything extensions have registered.
#[derive(Default, Debug)]
pub struct Registry {
    commands: Vec<Command>,
    extensions: Vec<&'static str>,
}

impl Registry {
    /// Register every extension in `extensions`, in order.
    pub fn with(extensions: &[&dyn Extension]) -> Self {
        let mut r = Self::default();
        for e in extensions {
            r.extensions.push(e.name());
            e.register(&mut r);
        }
        r
    }

    /// Add a command. A later command with the same id replaces the earlier
    /// one, so an extension can override a built-in.
    pub fn add(&mut self, command: Command) {
        if let Some(existing) = self.commands.iter_mut().find(|c| c.id == command.id) {
            *existing = command;
        } else {
            self.commands.push(command);
        }
    }

    pub fn get(&self, id: &str) -> Option<&Command> {
        self.commands.iter().find(|c| c.id == id)
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    /// Visible commands in `menu`, in registration order.
    pub fn in_menu(&self, menu: Menu) -> impl Iterator<Item = &Command> {
        self.commands
            .iter()
            .filter(move |c| c.menu == menu && !c.hidden)
    }

    /// Names of the extensions registered with [`Registry::with`].
    pub fn extensions(&self) -> &[&'static str] {
        &self.extensions
    }

    /// Run the command with this id. Returns whether it ran.
    pub fn run(&self, id: &str, viewer: &mut dyn Viewer) -> bool {
        self.get(id).is_some_and(|c| c.run(viewer))
    }
}

/// A compile-time extension: one function that adds to the registry.
pub trait Extension {
    fn name(&self) -> &'static str;
    fn register(&self, registry: &mut Registry);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Mock {
        slide: bool,
        zoomed: f64,
    }

    impl Viewer for Mock {
        fn has_slide(&self) -> bool {
            self.slide
        }
        fn slide_info(&self) -> Option<&SlideInfo> {
            None
        }
        fn viewport(&self) -> Option<Viewport> {
            None
        }
        fn set_viewport(&mut self, _: Viewport) {}
        fn zoom_by(&mut self, f: f64) {
            self.zoomed = f;
        }
        fn zoom_to_fit(&mut self) {}
        fn zoom_to_native(&mut self) {}
        fn pan_by_fraction(&mut self, _: f64, _: f64) {}
        fn display_adjust(&self) -> DisplayAdjust {
            DisplayAdjust::IDENTITY
        }
        fn set_display_adjust(&mut self, _: DisplayAdjust) {}
        fn layer_visible(&self, _: Layer) -> bool {
            true
        }
        fn set_layer_visible(&mut self, _: Layer, _: bool) {}
        fn open_demo(&mut self) {}
        fn open_demo_multiplex(&mut self) {}
        fn request_open_file(&mut self) {}
        fn request_open_url(&mut self) {}
        fn notify(&mut self, _: String) {}
        fn channel_displays(&self) -> Vec<ChannelDisplay> {
            Vec::new()
        }
        fn set_channel_displays(&mut self, _: Vec<ChannelDisplay>) -> Result<(), String> {
            Err("no channels".into())
        }
        fn channel_stats(&self) -> Option<Vec<ChannelStats>> {
            None
        }
        fn apply_range_preset(&mut self, _: RangePreset, _: Option<usize>) -> Result<(), String> {
            Err("no channels".into())
        }
        fn pixel_values(&self, _: f64, _: f64) -> Result<Vec<f32>, String> {
            Err("no slide".into())
        }
    }

    #[test]
    fn disabled_commands_do_not_run_and_later_ids_override() {
        let mut r = Registry::default();
        r.add(Command::new("z", "Zoom", Menu::View, |v| v.zoom_by(2.0)).needs_slide());
        let mut m = Mock::default();
        assert!(!r.run("z", &mut m));
        m.slide = true;
        assert!(r.run("z", &mut m));
        assert_eq!(m.zoomed, 2.0);

        r.add(Command::new("z", "Zoom more", Menu::View, |v| {
            v.zoom_by(3.0)
        }));
        assert_eq!(r.commands().len(), 1);
        r.run("z", &mut m);
        assert_eq!(m.zoomed, 3.0);
    }
}
