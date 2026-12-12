//! The channel panel for multichannel slides.
//!
//! One row per channel in the style of OMERO.iviewer: a button in the
//! channel colour that shows or hides it, a colour swatch, then the min
//! field, a two-handle slider whose track is a gradient in the channel
//! colour, and the max field. Above the rows sits a histogram of the
//! selected channel (QuPath's Brightness & contrast window), below them the
//! Auto, Min/Max and Full range buttons. The panel only edits a copy of the
//! displays; the viewer applies the result through the same calls the
//! commands use.

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use patina_core::{ChannelDisplay, ChannelInfo, ChannelStats, PixelType, RangePreset};

use crate::readout::format_value;

/// Channel lists longer than this get a name filter, as in QuPath.
const FILTER_ABOVE: usize = 8;

/// Named colours offered on right-click, as in OMERO.iviewer's channel menu.
const NAMED: [(&str, [u8; 3]); 7] = [
    ("Red", [255, 0, 0]),
    ("Green", [0, 255, 0]),
    ("Blue", [0, 110, 255]),
    ("Cyan", [0, 255, 255]),
    ("Magenta", [255, 0, 255]),
    ("Yellow", [255, 255, 0]),
    ("White", [255, 255, 255]),
];

pub struct Panel<'a> {
    pub infos: &'a [ChannelInfo],
    pub pixel_type: PixelType,
    pub stats: Option<&'a [ChannelStats]>,
    /// Statistics are still being read.
    pub stats_loading: bool,
    pub displays: &'a mut Vec<ChannelDisplay>,
    pub selected: &'a mut usize,
    pub filter: &'a mut String,
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Black or white, whichever reads better on `c`.
fn text_on(c: [u8; 3]) -> Color32 {
    let l = 0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2]);
    if l > 140.0 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// Draw the panel. Returns a range preset if one of its buttons was
/// pressed; the caller runs the matching command.
pub fn show(ui: &mut egui::Ui, p: Panel<'_>) -> Option<RangePreset> {
    let n = p.displays.len();
    if n == 0 {
        return None;
    }
    *p.selected = (*p.selected).min(n - 1);
    let mut preset = None;

    ui.horizontal(|ui| {
        let all = p.displays.iter().all(|d| d.visible);
        let any = p.displays.iter().any(|d| d.visible);
        let mut on = all;
        let r = ui
            .add(egui::Checkbox::new(&mut on, "").indeterminate(any && !all))
            .on_hover_text("Show or hide every listed channel");
        if r.changed() {
            let f = p.filter.to_lowercase();
            for (d, info) in p.displays.iter_mut().zip(p.infos) {
                if info.name.to_lowercase().contains(&f) {
                    d.visible = on;
                }
            }
        }
        ui.strong("Channels");
        ui.weak(format!("{n} × {:?}", p.pixel_type));
    });
    if n > FILTER_ABOVE {
        ui.add(
            egui::TextEdit::singleline(p.filter)
                .hint_text("Filter channels")
                .desired_width(f32::INFINITY),
        );
    }

    let sel = *p.selected;
    match p.stats.and_then(|s| s.get(sel)) {
        Some(st) => histogram(ui, st, &p.displays[sel], &p.infos[sel].label(sel)),
        None if p.stats_loading => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak("Reading channel statistics…");
            });
        }
        None => {}
    }

    let filter = p.filter.to_lowercase();
    for (i, (info, d)) in p.infos.iter().zip(p.displays.iter_mut()).enumerate() {
        if !filter.is_empty() && !info.name.to_lowercase().contains(&filter) {
            continue;
        }
        let st = p.stats.and_then(|s| s.get(i));
        if channel_row(ui, i, info, d, p.pixel_type, st, i == sel) {
            *p.selected = i;
        }
    }

    ui.horizontal(|ui| {
        for pr in RangePreset::ALL {
            let tip = match pr {
                RangePreset::Auto => "Every channel: saturate 0.1% of pixels at each end",
                RangePreset::MinMax => "Every channel: its smallest to largest value",
                RangePreset::Full => "Every channel: the whole pixel range",
            };
            if ui.button(pr.label()).on_hover_text(tip).clicked() {
                preset = Some(pr);
            }
        }
    });
    preset
}

/// One channel row. Returns true if the row was interacted with, so it
/// becomes the selected channel.
fn channel_row(
    ui: &mut egui::Ui,
    index: usize,
    info: &ChannelInfo,
    d: &mut ChannelDisplay,
    pixel_type: PixelType,
    stats: Option<&ChannelStats>,
    selected: bool,
) -> bool {
    let mut touched = false;
    let right = ui.max_rect().left() + ui.available_width();
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (fill, text) = if d.visible {
            (rgb(d.color), text_on(d.color))
        } else {
            (
                ui.visuals().widgets.inactive.bg_fill,
                ui.visuals().weak_text_color(),
            )
        };
        let mut tip = format!("Channel {}: click to show or hide", index + 1);
        if index < 9 {
            tip += &format!(" (key {})", index + 1);
        }
        if let Some(nm) = info.emission_nm {
            tip += &format!("\nEmission {nm:.0} nm");
        }
        tip += "\nRight-click for colours";
        let b = ui
            .add(
                egui::Button::new(RichText::new(info.label(index)).color(text))
                    .fill(fill)
                    .min_size(Vec2::new(68.0, 0.0))
                    .truncate(),
            )
            .on_hover_text(tip);
        if b.clicked() {
            d.visible = !d.visible;
            touched = true;
        }
        b.context_menu(|ui| {
            for (name, c) in NAMED {
                let swatch = RichText::new("■ ").color(rgb(c));
                let mut job = egui::text::LayoutJob::default();
                swatch.append_to(
                    &mut job,
                    ui.style(),
                    egui::FontSelection::Default,
                    egui::Align::Center,
                );
                RichText::new(name).append_to(
                    &mut job,
                    ui.style(),
                    egui::FontSelection::Default,
                    egui::Align::Center,
                );
                if ui.button(job).clicked() {
                    d.color = c;
                    touched = true;
                    ui.close();
                }
            }
        });
        if egui::color_picker::color_edit_button_srgb(ui, &mut d.color).changed() {
            touched = true;
        }

        let (lo, hi) = slider_bounds(d, pixel_type, stats);
        let speed = f64::from((hi - lo) / 500.0).max(if is_float(pixel_type) { 1e-4 } else { 1.0 });
        let decimals = if is_float(pixel_type) { 3 } else { 0 };
        fn field(v: &mut f32, speed: f64, decimals: usize) -> egui::DragValue<'_> {
            egui::DragValue::new(v)
                .speed(speed)
                .max_decimals(decimals)
                .min_decimals(decimals)
        }
        let max_w = 52.0;
        touched |= ui
            .add_sized([max_w, 18.0], field(&mut d.min, speed, decimals))
            .on_hover_text("Display minimum: drag or double-click to type")
            .changed();
        // Size from the width the panel had before this row: asking the
        // row for its remaining width feeds back and the panel creeps wider
        // every frame.
        let w = (right - ui.cursor().left() - max_w - 2.0 * ui.spacing().item_spacing.x).max(30.0);
        touched |= range_slider(ui, w, &mut d.min, &mut d.max, lo, hi, d.color).changed();
        touched |= ui
            .add_sized([max_w, 18.0], field(&mut d.max, speed, decimals))
            .on_hover_text("Display maximum: drag or double-click to type")
            .changed();
        if d.max <= d.min {
            d.max = d.min + if is_float(pixel_type) { 1e-3 } else { 1.0 };
        }
    });
    // Mark the selected row (the one the histogram shows) with a painted
    // outline: a frame stroke would make the row wider than the panel and
    // the panel would creep wider every frame.
    if selected {
        ui.painter().rect_stroke(
            row.response.rect.expand(1.0),
            3.0,
            Stroke::new(1.0, ui.visuals().selection.stroke.color),
            StrokeKind::Inside,
        );
    }
    touched
}

fn is_float(t: PixelType) -> bool {
    matches!(t, PixelType::F32)
}

/// The values the slider spans: zero (or the data minimum) to the data
/// maximum, widened to include the current window. Using the data rather
/// than the pixel type keeps 12-bit data in a 16-bit file from being
/// squeezed into the left edge.
fn slider_bounds(d: &ChannelDisplay, t: PixelType, stats: Option<&ChannelStats>) -> (f32, f32) {
    let (lo, hi) = match stats {
        Some(s) => (s.min.min(0.0), s.max),
        None => (0.0, t.max_value() as f32),
    };
    let (lo, hi) = (lo.min(d.min), hi.max(d.max));
    if hi > lo { (lo, hi) } else { (lo, lo + 1.0) }
}

/// A slider with handles for min and max over a track that is black below
/// min, ramps to the channel colour between them, and is full colour above.
fn range_slider(
    ui: &mut egui::Ui,
    width: f32,
    min: &mut f32,
    max: &mut f32,
    lo: f32,
    hi: f32,
    color: [u8; 3],
) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::click_and_drag());
    let to_x = |v: f32| rect.left() + ((v - lo) / (hi - lo)).clamp(0.0, 1.0) * rect.width();
    let to_v = |x: f32| lo + ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) * (hi - lo);

    // Which handle a drag moves: the nearer one when it starts.
    let id = resp.id.with("handle");
    if let Some(p) = resp.interact_pointer_pos() {
        let grab_max = if resp.drag_started() || resp.clicked() {
            let g = (p.x - to_x(*max)).abs() < (p.x - to_x(*min)).abs();
            ui.data_mut(|m| m.insert_temp(id, g));
            g
        } else {
            ui.data(|m| m.get_temp(id)).unwrap_or(false)
        };
        let v = to_v(p.x);
        let before = (*min, *max);
        if grab_max {
            *max = v.max(*min);
        } else {
            *min = v.min(*max);
        }
        if (*min, *max) != before {
            resp.mark_changed();
        }
    }

    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 8.0));
    let painter = ui.painter_at(rect.expand(2.0));
    let (x0, x1) = (to_x(*min), to_x(*max));
    let c = rgb(color);
    let mut mesh = egui::Mesh::default();
    let mut quad = |a: f32, b: f32, ca: Color32, cb: Color32| {
        if b <= a {
            return;
        }
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(a, track.top()), ca);
        mesh.colored_vertex(Pos2::new(b, track.top()), cb);
        mesh.colored_vertex(Pos2::new(b, track.bottom()), cb);
        mesh.colored_vertex(Pos2::new(a, track.bottom()), ca);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    };
    quad(track.left(), x0, Color32::BLACK, Color32::BLACK);
    quad(x0, x1, Color32::BLACK, c);
    quad(x1, track.right(), c, c);
    painter.add(mesh);
    painter.rect_stroke(
        track,
        1.0,
        Stroke::new(1.0, ui.visuals().widgets.inactive.bg_stroke.color),
        StrokeKind::Outside,
    );
    let handle_color = if resp.hovered() || resp.dragged() {
        ui.visuals().widgets.hovered.fg_stroke.color
    } else {
        ui.visuals().widgets.inactive.fg_stroke.color
    };
    for x in [x0, x1] {
        let h = Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::new(5.0, 16.0));
        painter.rect_filled(h, 1.5, handle_color);
        painter.rect_stroke(h, 1.5, Stroke::new(1.0, Color32::BLACK), StrokeKind::Inside);
    }
    resp.on_hover_text(format!(
        "{} – {}: drag a handle to set the display range",
        format_value(*min),
        format_value(*max)
    ))
}

/// Histogram of one channel on a log scale, with the display range marked,
/// and its statistics underneath.
fn histogram(ui: &mut egui::Ui, st: &ChannelStats, d: &ChannelDisplay, name: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let peak = st.bins.iter().copied().max().unwrap_or(0).max(1) as f32;
    let norm = (1.0 + peak).ln();
    let bw = rect.width() / st.bins.len() as f32;
    let fill = rgb(d.color).gamma_multiply(0.85);
    for (i, &count) in st.bins.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let h = (1.0 + count as f32).ln() / norm * (rect.height() - 2.0);
        let x = rect.left() + i as f32 * bw;
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(x, rect.bottom() - h),
                Pos2::new(x + bw.max(1.0), rect.bottom()),
            ),
            0.0,
            fill,
        );
    }
    let span = st.hist_hi - st.hist_lo;
    let to_x = |v: f32| rect.left() + ((v - st.hist_lo) / span).clamp(0.0, 1.0) * rect.width();
    let line = Stroke::new(1.5, ui.visuals().strong_text_color());
    for v in [d.min, d.max] {
        let x = to_x(v);
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            line,
        );
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.strong(name);
        ui.weak(format!(
            "min {}  max {}  mean {:.1}  sd {:.1}",
            format_value(st.min),
            format_value(st.max),
            st.mean,
            st.std_dev
        ));
    });
}
