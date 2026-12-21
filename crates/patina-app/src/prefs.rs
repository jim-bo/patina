//! Viewer preferences kept between sessions: where the overview sits and
//! whether it shows. They live in `ui.json` in the settings folder, as
//! JSON so keys this version does not know are kept. The browser build
//! keeps them in the page's local storage instead. Without either (tests,
//! headless) they last for the session only.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// A corner of the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Corner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::BottomRight,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Corner::TopLeft => "top-left",
            Corner::TopRight => "top-right",
            Corner::BottomLeft => "bottom-left",
            Corner::BottomRight => "bottom-right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Corner::TopLeft => "Top left",
            Corner::TopRight => "Top right",
            Corner::BottomLeft => "Bottom left",
            Corner::BottomRight => "Bottom right",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == s)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Prefs {
    dir: Option<PathBuf>,
    raw: Map<String, Value>,
}

impl Prefs {
    pub fn load(dir: Option<&Path>) -> Self {
        let text = match dir {
            Some(d) => std::fs::read_to_string(d.join("ui.json")).ok(),
            None => web_load(),
        };
        let raw = text
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            dir: dir.map(Path::to_path_buf),
            raw,
        }
    }

    fn save(&self) {
        let Some(dir) = &self.dir else {
            web_save(&serde_json::to_string(&self.raw).expect("json"));
            return;
        };
        let text = serde_json::to_string_pretty(&self.raw).expect("json");
        if let Err(e) =
            std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join("ui.json"), text))
        {
            log::warn!("could not save viewer preferences: {e}");
        }
    }

    pub fn overview_corner(&self) -> Corner {
        self.raw
            .get("overview_corner")
            .and_then(Value::as_str)
            .and_then(Corner::parse)
            .unwrap_or_default()
    }

    pub fn set_overview_corner(&mut self, c: Corner) {
        self.raw
            .insert("overview_corner".into(), Value::String(c.id().into()));
        self.save();
    }

    /// Whether the overview shows; on unless turned off.
    pub fn overview_visible(&self) -> bool {
        self.raw
            .get("overview_visible")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    pub fn set_overview_visible(&mut self, on: bool) {
        if self.overview_visible() != on {
            self.raw.insert("overview_visible".into(), Value::Bool(on));
            self.save();
        }
    }

    /// Whether review mode opens the next slide after a sign-off; on
    /// unless turned off.
    pub fn review_auto_advance(&self) -> bool {
        self.raw
            .get("review_auto_advance")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    pub fn set_review_auto_advance(&mut self, on: bool) {
        if self.review_auto_advance() != on {
            self.raw
                .insert("review_auto_advance".into(), Value::Bool(on));
            self.save();
        }
    }

    /// Whether the hint that points a first-time viewer at the Layers
    /// panel has been seen (shown and closed, or the panel opened).
    pub fn layers_hint_seen(&self) -> bool {
        self.raw
            .get("layers_hint_seen")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn set_layers_hint_seen(&mut self) {
        if !self.layers_hint_seen() {
            self.raw
                .insert("layers_hint_seen".into(), Value::Bool(true));
            self.save();
        }
    }
}

/// The browser build's preferences key in local storage.
#[cfg(target_arch = "wasm32")]
const WEB_KEY: &str = "patina.ui";

/// The preferences kept in the page's local storage, in the browser build.
#[cfg(target_arch = "wasm32")]
fn web_load() -> Option<String> {
    let s = web_sys::window()?.local_storage().ok()??;
    s.get_item(WEB_KEY).ok()?
}

#[cfg(target_arch = "wasm32")]
fn web_save(text: &str) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(WEB_KEY, text);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn web_load() -> Option<String> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn web_save(_: &str) {}

/// The local server: desktop only.
#[cfg(not(target_arch = "wasm32"))]
impl Prefs {
    /// Whether Patina starts the local server (`patina serve`) when none
    /// is running; on unless turned off.
    pub fn local_server_autostart(&self) -> bool {
        self.raw
            .get("local_server_autostart")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    pub fn set_local_server_autostart(&mut self, on: bool) {
        if self.local_server_autostart() != on {
            self.raw
                .insert("local_server_autostart".into(), Value::Bool(on));
            self.save();
        }
    }

    /// Whether quitting Patina stops the local server; off unless turned
    /// on, so agents keep working with no window open.
    pub fn local_server_stop_on_quit(&self) -> bool {
        self.raw
            .get("local_server_stop_on_quit")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Whether agents may drive this window through servers' relays; on
    /// unless turned off.
    pub fn relay_enabled(&self) -> bool {
        self.raw
            .get("relay_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    pub fn set_relay_enabled(&mut self, on: bool) {
        if self.relay_enabled() != on {
            self.raw.insert("relay_enabled".into(), Value::Bool(on));
            self.save();
        }
    }

    /// For one server: whether this window joins its relay (`None` when
    /// never chosen) and whether agents there may reach this computer's
    /// files.
    pub fn relay_server(&self, url: &str) -> (Option<bool>, bool) {
        let s = self.raw.get("relay_servers").and_then(|v| v.get(url));
        (
            s.and_then(|s| s.get("on")).and_then(Value::as_bool),
            s.and_then(|s| s.get("files"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        )
    }

    pub fn set_relay_server(&mut self, url: &str, on: bool, files: bool) {
        let all = self
            .raw
            .entry("relay_servers")
            .or_insert_with(|| Value::Object(Map::new()));
        if !all.is_object() {
            *all = Value::Object(Map::new());
        }
        all[url] = serde_json::json!({ "on": on, "files": files });
        self.save();
    }

    pub fn set_local_server_stop_on_quit(&mut self, on: bool) {
        if self.local_server_stop_on_quit() != on {
            self.raw
                .insert("local_server_stop_on_quit".into(), Value::Bool(on));
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_choices_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = Prefs::load(Some(dir.path()));
        assert_eq!(p.overview_corner(), Corner::TopRight);
        assert!(p.overview_visible());
        p.set_overview_corner(Corner::BottomLeft);
        p.set_overview_visible(false);
        let p = Prefs::load(Some(dir.path()));
        assert_eq!(p.overview_corner(), Corner::BottomLeft);
        assert!(!p.overview_visible());
    }
}
