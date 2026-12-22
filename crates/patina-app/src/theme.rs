//! Patina's look: one set of design tokens (colours, radii, spacing, type
//! sizes) applied to egui's style in one place, in the manner of Rerun's
//! egui UI. Dark first, because slides (fluorescence above all) read best
//! on a dark surround and a light panel beside a dark canvas glares.
//!
//! Widgets should take colours from here (or from `ui.visuals()`, which
//! this sets) rather than spelling out RGB values.
//!
//! Fonts: Inter for text (SIL Open Font License) and Phosphor icons (MIT)
//! in a family of their own; [`crate::icons`] builds text that mixes them. Both are in `assets/fonts` with their licences.

use std::sync::OnceLock;

use egui::epaint::Shadow;
use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    TextStyle, Vec2,
};

/// The design tokens.
pub mod tokens {
    use egui::Color32;

    /// Behind everything: panels, menu bar, status bar.
    pub const BG_APP: Color32 = Color32::from_rgb(0x18, 0x1a, 0x1c);
    /// Raised surfaces: dialogs, menus, tooltips, toasts.
    pub const BG_RAISED: Color32 = Color32::from_rgb(0x1f, 0x22, 0x24);
    /// Sunken surfaces: text fields, histograms, table stripes.
    pub const BG_SUNKEN: Color32 = Color32::from_rgb(0x10, 0x12, 0x13);
    /// The slide canvas around the image.
    pub const BG_CANVAS: Color32 = Color32::from_rgb(0x0d, 0x0f, 0x10);
    /// Controls at rest, under the pointer, and pressed.
    pub const CONTROL: Color32 = Color32::from_rgb(0x28, 0x2b, 0x2e);
    pub const CONTROL_HOVER: Color32 = Color32::from_rgb(0x34, 0x38, 0x3c);
    pub const CONTROL_ACTIVE: Color32 = Color32::from_rgb(0x40, 0x45, 0x4a);
    /// Hairlines between areas.
    pub const BORDER: Color32 = Color32::from_rgb(0x34, 0x38, 0x3c);

    pub const TEXT: Color32 = Color32::from_rgb(0xee, 0xf0, 0xf1);
    /// Labels and secondary text: still well above 4.5:1 on `BG_APP`.
    pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xba, 0xbf, 0xc3);
    pub const TEXT_WEAK: Color32 = Color32::from_rgb(0x96, 0x9c, 0xa1);

    /// The one accent: selection, the primary button, focus.
    /// Neutral greys around it, so it is the only colour that is not the
    /// slide's.
    pub const ACCENT: Color32 = Color32::from_rgb(0x8c, 0xc9, 0xb9);
    /// The accent filled in, under white text: the main button.
    pub const ACCENT_STRONG: Color32 = Color32::from_rgb(0x2f, 0x7d, 0x6d);
    /// Behind what is selected.
    pub const ACCENT_BG: Color32 = Color32::from_rgb(0x24, 0x45, 0x3e);
    /// Text on the accent itself (the chosen task).
    pub const ON_ACCENT: Color32 = Color32::from_rgb(0x0c, 0x1a, 0x17);
    pub const WARNING: Color32 = Color32::from_rgb(0xe3, 0xa0, 0x08);
    pub const ERROR: Color32 = Color32::from_rgb(0xf8, 0x51, 0x49);
    /// Done: an answered item, a signed-off slide.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub const SUCCESS: Color32 = Color32::from_rgb(0x3f, 0xb9, 0x50);

    /// Corner radii: controls, then windows and popups.
    pub const RADIUS: u8 = 6;
    pub const RADIUS_LARGE: u8 = 10;
    /// The cards that float over the slide.
    pub const RADIUS_CARD: u8 = 12;

    /// Type sizes in points.
    pub const TEXT_SIZE: f32 = 13.5;
    pub const SMALL_SIZE: f32 = 11.5;
    pub const HEADING_SIZE: f32 = 17.0;
}

use tokens::*;

/// The accent in use: [`tokens::ACCENT`] unless the browser build took the
/// server's `[site] accent` from its page.
static SYSTEM_ACCENT: OnceLock<Color32> = OnceLock::new();

/// The accent colour: selection, the primary button, focus, links.
pub fn accent() -> Color32 {
    SYSTEM_ACCENT.get().copied().unwrap_or(ACCENT)
}

/// The accent behind selected rows: the accent a third of the way over the
/// app background.
fn accent_bg() -> Color32 {
    match SYSTEM_ACCENT.get() {
        Some(a) => BG_APP.lerp_to_gamma(*a, 0.35),
        None => ACCENT_BG,
    }
}

/// Install the fonts and the style. Call once, at start.
pub fn install(ctx: &egui::Context) {
    #[cfg(target_arch = "wasm32")]
    if let Some(a) = page_accent() {
        let _ = SYSTEM_ACCENT.set(readable_on_dark(a));
    }
    ctx.set_fonts(fonts(None));
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style());
}

/// The page's `--accent` (the server's `[site] accent`), in the browser.
#[cfg(target_arch = "wasm32")]
fn page_accent() -> Option<Color32> {
    let w = web_sys::window()?;
    let root = w.document()?.document_element()?;
    let style = w.get_computed_style(&root).ok()??;
    parse_hex(&style.get_property_value("--accent").ok()?)
}

/// `#rrggbb` or `#rgb` as a colour.
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
pub fn parse_hex(s: &str) -> Option<Color32> {
    let h = s.trim().strip_prefix('#')?;
    let byte = |i: usize, n: usize| u8::from_str_radix(h.get(i..i + n)?, 16).ok();
    match h.len() {
        6 => Some(Color32::from_rgb(byte(0, 2)?, byte(2, 2)?, byte(4, 2)?)),
        3 => {
            let d = |i| byte(i, 1).map(|v| v * 17);
            Some(Color32::from_rgb(d(0)?, d(1)?, d(2)?))
        }
        _ => None,
    }
}

/// A site accent picked for light pages can be too dark to see on the
/// viewer's dark panels: lighten it until it reads.
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
pub fn readable_on_dark(c: Color32) -> Color32 {
    let lum = |c: Color32| {
        let f = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    };
    let mut out = c;
    let mut t = 0.0;
    while lum(out) < 0.14 && t < 1.0 {
        t += 0.05;
        out = c.lerp_to_gamma(Color32::WHITE, t);
    }
    out
}

/// The Mac app's look: San Francisco, the system font, for text. The accent
/// stays Patina's own on every system, so the app and the web version look
/// alike and no bright system colour sits beside the slide. Only the
/// windowed Mac app calls it; tests, headless runs and other systems keep
/// Inter, so their snapshots do not depend on the computer.
#[cfg(target_os = "macos")]
pub fn use_system_look(ctx: &egui::Context) {
    patina_macos::use_dark_appearance();
    // SF Pro ships with macOS for use by apps on it; it may not be bundled,
    // so it is read from the system at run time.
    let sf = std::fs::read("/System/Library/Fonts/SFNS.ttf")
        .map_err(|e| log::info!("system font not available, keeping Inter: {e}"))
        .ok();
    ctx.set_fonts(fonts(sf));
    ctx.set_style_of(egui::Theme::Dark, style());
}

/// The font set: `system` (the bytes of a system text font) first if given,
/// then Inter.
fn fonts(system: Option<Vec<u8>>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    if let Some(bytes) = system {
        fonts
            .font_data
            .insert("System".into(), FontData::from_owned(bytes).into());
    }
    fonts.font_data.insert(
        "Inter".into(),
        FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.ttf")).into(),
    );
    fonts.font_data.insert(
        "Phosphor".into(),
        FontData::from_static(include_bytes!("../assets/fonts/Phosphor.ttf")).into(),
    );
    // Inter for text, then egui's fonts for anything else (arrows,
    // symbols, emoji). Phosphor gets a family of its own: it maps letters
    // to icons for ligatures, and Inter has glyphs of its own in the
    // private-use area where Phosphor's icons are, so neither can simply
    // fall back to the other. See [`crate::icons`].
    let text = fonts.families.entry(FontFamily::Proportional).or_default();
    text.insert(0, "Inter".into());
    if fonts.font_data.contains_key("System") {
        text.insert(0, "System".into());
    }
    fonts.families.insert(
        FontFamily::Name(crate::icons::FAMILY.into()),
        vec!["Phosphor".into()],
    );
    fonts
}

/// The full egui style built from the tokens.
pub fn style() -> egui::Style {
    let mut s = egui::Style {
        visuals: visuals(),
        ..Default::default()
    };
    s.text_styles = [
        (TextStyle::Small, FontId::proportional(SMALL_SIZE)),
        (TextStyle::Body, FontId::proportional(TEXT_SIZE)),
        (TextStyle::Button, FontId::proportional(TEXT_SIZE)),
        (TextStyle::Heading, FontId::proportional(HEADING_SIZE)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    let sp = &mut s.spacing;
    sp.item_spacing = Vec2::new(8.0, 6.0);
    sp.button_padding = Vec2::new(8.0, 3.0);
    sp.interact_size = Vec2::new(40.0, 22.0);
    sp.window_margin = Margin::same(14);
    sp.menu_margin = Margin::same(6);
    sp.indent = 16.0;
    sp.slider_rail_height = 4.0;
    s
}

fn visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG_APP;
    v.window_fill = BG_RAISED;
    v.extreme_bg_color = BG_SUNKEN;
    v.faint_bg_color = Color32::from_rgb(0x1b, 0x1f, 0x24);
    v.code_bg_color = BG_SUNKEN;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(RADIUS_LARGE);
    v.menu_corner_radius = CornerRadius::same(RADIUS_LARGE);
    v.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(90),
    };
    let accent = accent();
    v.hyperlink_color = accent;
    v.warn_fg_color = WARNING;
    v.error_fg_color = ERROR;
    v.selection.bg_fill = accent_bg();
    v.selection.stroke = Stroke::new(1.0, accent);
    v.weak_text_color = Some(TEXT_WEAK);
    v.striped = true;
    v.slider_trailing_fill = true;

    let r = CornerRadius::same(RADIUS);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BG_APP;
    w.noninteractive.weak_bg_fill = BG_APP;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_SECONDARY);
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = CONTROL;
    w.inactive.weak_bg_fill = CONTROL;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = CONTROL_HOVER;
    w.hovered.weak_bg_fill = CONTROL_HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x45, 0x4d, 0x59));
    w.hovered.fg_stroke = Stroke::new(1.5, TEXT);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = CONTROL_ACTIVE;
    w.active.weak_bg_fill = CONTROL_ACTIVE;
    w.active.bg_stroke = Stroke::new(1.0, accent);
    w.active.fg_stroke = Stroke::new(1.5, TEXT);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open.bg_fill = CONTROL_HOVER;
    w.open.weak_bg_fill = CONTROL_HOVER;
    w.open.bg_stroke = Stroke::new(1.0, BORDER);
    w.open.fg_stroke = Stroke::new(1.0, TEXT);
    w.open.corner_radius = r;
    v
}

/// The main action of a dialog: accent-filled, as on macOS and in
/// Rerun, so it stands out from Cancel.
pub fn primary_button(text: impl Into<egui::WidgetText>) -> egui::Button<'static> {
    let text: egui::WidgetText = text.into();
    let fill = SYSTEM_ACCENT.get().copied().unwrap_or(ACCENT_STRONG);
    egui::Button::new(text.color(Color32::WHITE)).fill(fill)
}

#[cfg(test)]
mod tests {
    use super::tokens::*;

    /// WCAG contrast ratio of two sRGB colours.
    fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
        fn lum(c: egui::Color32) -> f32 {
            let f = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.039_28 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
        }
        let (x, y) = (lum(a) + 0.05, lum(b) + 0.05);
        x.max(y) / x.min(y)
    }

    #[test]
    fn text_is_readable_on_every_surface() {
        for bg in [BG_APP, BG_RAISED, BG_SUNKEN, CONTROL] {
            assert!(contrast(TEXT, bg) >= 7.0);
            assert!(contrast(TEXT_SECONDARY, bg) >= 4.5);
            assert!(contrast(TEXT_WEAK, bg) >= 3.0);
        }
    }

    #[test]
    fn a_site_accent_is_read_and_kept_visible() {
        use super::{parse_hex, readable_on_dark};
        use egui::Color32;
        assert_eq!(
            parse_hex(" #8a4b2a"),
            Some(Color32::from_rgb(0x8a, 0x4b, 0x2a))
        );
        assert_eq!(parse_hex("#fff"), Some(Color32::WHITE));
        assert_eq!(parse_hex("red"), None);
        // A dark navy, fine on a light page, is lightened for the panels,
        // and white text on the primary button still reads.
        let a = readable_on_dark(Color32::from_rgb(0x10, 0x20, 0x40));
        assert!(contrast(a, BG_APP) >= 3.0);
        assert!(contrast(Color32::WHITE, a) >= 4.5);
        assert!(contrast(Color32::WHITE, ACCENT_STRONG) >= 4.5);
        assert!(contrast(ON_ACCENT, ACCENT) >= 7.0);
        // The default accent is left alone.
        assert_eq!(readable_on_dark(ACCENT), ACCENT);
    }
}
