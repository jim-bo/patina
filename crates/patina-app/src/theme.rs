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

use egui::epaint::Shadow;
use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    TextStyle, Vec2,
};

/// The design tokens.
pub mod tokens {
    use egui::Color32;

    /// Behind everything: panels, menu bar, status bar.
    pub const BG_APP: Color32 = Color32::from_rgb(0x16, 0x19, 0x1d);
    /// Raised surfaces: dialogs, menus, tooltips, toasts.
    pub const BG_RAISED: Color32 = Color32::from_rgb(0x1e, 0x22, 0x28);
    /// Sunken surfaces: text fields, histograms, table stripes.
    pub const BG_SUNKEN: Color32 = Color32::from_rgb(0x0f, 0x11, 0x14);
    /// The slide canvas around the image.
    pub const BG_CANVAS: Color32 = Color32::from_rgb(0x0b, 0x0c, 0x0e);
    /// Controls at rest, under the pointer, and pressed.
    pub const CONTROL: Color32 = Color32::from_rgb(0x26, 0x2b, 0x32);
    pub const CONTROL_HOVER: Color32 = Color32::from_rgb(0x30, 0x36, 0x3f);
    pub const CONTROL_ACTIVE: Color32 = Color32::from_rgb(0x3a, 0x41, 0x4c);
    /// Hairlines between areas.
    pub const BORDER: Color32 = Color32::from_rgb(0x2b, 0x30, 0x38);

    pub const TEXT: Color32 = Color32::from_rgb(0xe8, 0xea, 0xed);
    /// Labels and secondary text: still well above 4.5:1 on `BG_APP`.
    pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xae, 0xb4, 0xbc);
    pub const TEXT_WEAK: Color32 = Color32::from_rgb(0x80, 0x87, 0x91);

    /// The one accent: selection, the primary button, focus.
    pub const ACCENT: Color32 = Color32::from_rgb(0x4c, 0x8d, 0xff);
    pub const ACCENT_BG: Color32 = Color32::from_rgb(0x1f, 0x3b, 0x66);
    pub const WARNING: Color32 = Color32::from_rgb(0xe3, 0xa0, 0x08);
    pub const ERROR: Color32 = Color32::from_rgb(0xf8, 0x51, 0x49);

    /// Corner radii: controls, then windows and popups.
    pub const RADIUS: u8 = 5;
    pub const RADIUS_LARGE: u8 = 9;

    /// Type sizes in points.
    pub const TEXT_SIZE: f32 = 13.5;
    pub const SMALL_SIZE: f32 = 11.5;
    pub const HEADING_SIZE: f32 = 17.0;
}

use tokens::*;

/// Install the fonts and the style. Call once, at start.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style());
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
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
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "Inter".into());
    fonts.families.insert(
        FontFamily::Name(crate::icons::FAMILY.into()),
        vec!["Phosphor".into()],
    );
    ctx.set_fonts(fonts);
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
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARNING;
    v.error_fg_color = ERROR;
    v.selection.bg_fill = ACCENT_BG;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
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
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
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
    egui::Button::new(text.color(Color32::WHITE)).fill(ACCENT)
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
}
