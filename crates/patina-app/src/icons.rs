//! Phosphor icons (regular weight) used in the UI. [`crate::theme`]
//! installs the font as the [`FAMILY`] family; use [`icon`] for an icon on
//! its own and [`with_label`] for an icon before text. Codepoints are from
//! `@phosphor-icons/web` 2.1.

use egui::{FontFamily, FontId, RichText, WidgetText, text::LayoutJob};

/// The font family holding the icons.
pub const FAMILY: &str = "phosphor";

pub const HAND: &str = "\u{e298}";
pub const RECTANGLE: &str = "\u{e3f0}";
pub const CIRCLE: &str = "\u{e18a}";
pub const LINE_SEGMENT: &str = "\u{e6d2}";
pub const POLYGON: &str = "\u{e6d0}";
pub const PATH: &str = "\u{e39c}";
pub const PAINT_BRUSH: &str = "\u{e6f0}";
pub const MAGIC_WAND: &str = "\u{e6b6}";
pub const MAP_PIN: &str = "\u{e316}";
pub const SELECTION: &str = "\u{e69a}";
pub const EYE: &str = "\u{e220}";
pub const PAINT_BUCKET: &str = "\u{e392}";
pub const TEXT_AA: &str = "\u{e6ee}";
pub const INFO: &str = "\u{e2ce}";
pub const WARNING: &str = "\u{e4e0}";
pub const CHECK: &str = "\u{e182}";
pub const CARET_DOUBLE_LEFT: &str = "\u{e128}";
pub const CARET_DOWN: &str = "\u{e136}";
pub const CARET_LEFT: &str = "\u{e138}";
pub const CARET_RIGHT: &str = "\u{e13a}";
pub const HOUSE: &str = "\u{e2c2}";
pub const FOLDERS: &str = "\u{e260}";
pub const MICROSCOPE: &str = "\u{ec7a}";
pub const DATABASE: &str = "\u{e1de}";
pub const LIST_CHECKS: &str = "\u{eadc}";
pub const GEAR: &str = "\u{e270}";
pub const QUESTION: &str = "\u{e3e8}";
pub const MAGNIFYING_GLASS: &str = "\u{e30c}";
pub const PLUS: &str = "\u{e3d4}";
pub const MINUS: &str = "\u{e32a}";
pub const CLOSE: &str = "\u{e4f6}";
pub const STACK: &str = "\u{e466}";
pub const PENCIL: &str = "\u{e3b4}";
pub const COLUMNS: &str = "\u{e546}";
pub const MAP: &str = "\u{e31a}";
pub const FIT: &str = "\u{e1d0}";
pub const CHECK_CIRCLE: &str = "\u{e184}";
pub const TRASH: &str = "\u{e4a6}";
pub const UNDO: &str = "\u{e08a}";
pub const REDO: &str = "\u{e08c}";
pub const LOCK: &str = "\u{e2fa}";
pub const LOCK_OPEN: &str = "\u{e306}";
pub const CELLS: &str = "\u{e192}";
pub const TABLE: &str = "\u{e476}";
pub const EYE_SLASH: &str = "\u{e224}";
pub const IMAGES: &str = "\u{e836}";

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY.into()))
}

/// An icon on its own, a little larger than body text.
pub fn icon(code: &str) -> RichText {
    RichText::new(code).font(font(16.0))
}

/// A frameless button of one icon: `name` for screen readers and tests,
/// `tip` on hover.
pub fn button(ui: &mut egui::Ui, code: &str, name: &str, tip: &str) -> egui::Response {
    let r = ui
        .add(
            egui::Button::new(icon(code))
                .frame_when_inactive(false)
                .min_size(egui::vec2(26.0, 26.0)),
        )
        .on_hover_text(tip);
    let on = r.enabled();
    r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, on, name));
    r
}

/// An icon followed by a label, in the widget's own text colour (which
/// changes when the widget is selected or hovered).
pub fn with_label(ui: &egui::Ui, code: &str, label: &str) -> WidgetText {
    let mut job = LayoutJob::default();
    let color = egui::Color32::PLACEHOLDER;
    let body = egui::TextStyle::Button.resolve(ui.style());
    job.append(
        code,
        0.0,
        egui::TextFormat::simple(font(body.size + 1.0), color),
    );
    job.append(label, 5.0, egui::TextFormat::simple(body, color));
    job.into()
}

/// A label followed by a small down caret, for buttons that open a menu.
pub fn with_caret(ui: &egui::Ui, label: &str) -> WidgetText {
    let mut job = LayoutJob::default();
    let color = egui::Color32::PLACEHOLDER;
    let body = egui::TextStyle::Button.resolve(ui.style());
    job.append(label, 0.0, egui::TextFormat::simple(body.clone(), color));
    job.append(
        CARET_DOWN,
        4.0,
        egui::TextFormat::simple(font(body.size - 2.0), color),
    );
    job.into()
}

/// A button for a menu, its label cut short where there is no room for all of
/// it, so that a long one does not make the card around it wider.
pub fn caret_button<'a>(ui: &egui::Ui, label: &str) -> egui::Button<'a> {
    use egui::AtomExt as _;
    let size = egui::TextStyle::Button.resolve(ui.style()).size;
    let caret = RichText::new(CARET_DOWN).font(font(size - 2.0));
    egui::Button::new((RichText::new(label).atom_shrink(true), caret)).truncate()
}

/// A menu label with a tick column: a check mark when `on`, the same
/// space left empty when not, so toggles line up.
pub fn ticked(ui: &egui::Ui, on: bool, label: &str) -> WidgetText {
    let mut job = LayoutJob::default();
    let body = egui::TextStyle::Button.resolve(ui.style());
    let tick = if on {
        egui::Color32::PLACEHOLDER
    } else {
        egui::Color32::TRANSPARENT
    };
    job.append(CHECK, 0.0, egui::TextFormat::simple(font(body.size), tick));
    job.append(
        label,
        6.0,
        egui::TextFormat::simple(body, egui::Color32::PLACEHOLDER),
    );
    job.into()
}
