//! The channel panel for multichannel slides.
//!
//! One row per channel in the style of OMERO.iviewer: a button in the
//! channel colour that shows or hides it (right-click for colours), and the
//! numbers at the two ends of its range, in columns whose headings say what
//! each does, over a two-handle slider whose track is a gradient in the
//! channel colour.
//! Mask and label channels sit in a group of their own below the markers. Above the rows sits a histogram of the
//! selected channel (QuPath's Brightness & contrast window), below them the
//! Auto, Min/Max and Full range buttons. The panel only edits a copy of the
//! displays; the viewer applies the result through the same calls the
//! commands use.

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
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
    /// The slide's channel views that fit its channels, as one-tap buttons.
    pub views: &'a [patina_core::ChannelView],
    /// The view exactly on screen now, if any.
    pub shown_view: Option<&'a str>,
    /// Set to the view whose button was pressed.
    pub view_pick: &'a mut Option<String>,
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Draw the panel: a row with a histogram and range slider for each channel
/// that is on, and the rest as chips to switch on. Returns a range preset
/// if one of its buttons was pressed; the caller runs the matching command.
pub fn show(ui: &mut egui::Ui, p: Panel<'_>) -> Option<RangePreset> {
    let n = p.displays.len();
    if n == 0 {
        return None;
    }
    *p.selected = (*p.selected).min(n - 1);
    let mut preset = None;

    if !p.views.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.weak("Views");
            for v in p.views {
                let on = p.shown_view == Some(v.name.as_str());
                let markers: Vec<&str> = v.channels.iter().map(|c| c.marker.as_str()).collect();
                let mut tip = format!("Show {}", markers.join(", "));
                if !v.about.is_empty() {
                    tip.push_str(&format!("\n{}", v.about));
                }
                if !v.published.is_empty() && v.published != v.name {
                    tip.push_str(&format!("\nPublished as {}", v.published));
                }
                if v.source.starts_with("http") {
                    tip.push_str(&format!("\nFrom {}", v.source));
                }
                if ui
                    .selectable_label(on, &v.name)
                    .on_hover_text(tip)
                    .clicked()
                {
                    *p.view_pick = Some(v.name.clone());
                }
            }
        });
        ui.add_space(4.0);
    }

    ui.spacing_mut().item_spacing.y = 5.0;
    let on: Vec<usize> = (0..n).filter(|&i| p.displays[i].visible).collect();
    if on.is_empty() {
        ui.weak("No channel is on. Pick one below.");
    } else {
        headings(ui);
    }
    for &i in &on {
        let st = p.stats.and_then(|s| s.get(i));
        if channel_row(ui, i, &p.infos[i], &mut p.displays[i], p.pixel_type, st) {
            *p.selected = i;
        }
    }
    if p.stats_loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak("Reading channel statistics…");
        });
    }
    ui.horizontal(|ui| {
        ui.weak("Ranges");
        for pr in RangePreset::ALL {
            let tip = match pr {
                RangePreset::Auto => {
                    "Every channel: black at its background, brightest 0.1% of pixels saturated, fewer where there is little tissue"
                }
                RangePreset::MinMax => "Every channel: its smallest to largest value",
                RangePreset::Full => "Every channel: the whole pixel range",
            };
            if ui.button(pr.label()).on_hover_text(tip).clicked() {
                preset = Some(pr);
            }
        }
    });

    // The channels that are off, as chips: markers first, then masks and
    // labels (segmentation outputs and region masks).
    let off: Vec<usize> = (0..n).filter(|&i| !p.displays[i].visible).collect();
    if off.is_empty() {
        return preset;
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Add a channel").strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("Show all").small()).frame_when_inactive(false),
                )
                .on_hover_text("Turn on every channel listed")
                .clicked()
            {
                let f = p.filter.to_lowercase();
                for (d, info) in p.displays.iter_mut().zip(p.infos) {
                    if matches(info, &f) {
                        d.visible = true;
                    }
                }
            }
        });
    });
    if n > FILTER_ABOVE {
        ui.add(
            egui::TextEdit::singleline(p.filter)
                .hint_text("Filter channels")
                .desired_width(f32::INFINITY),
        )
        .accessible_name("Filter channels");
    }
    let filter = p.filter.to_lowercase();
    let (masks, markers): (Vec<usize>, Vec<usize>) = off
        .iter()
        .filter(|&&i| matches(&p.infos[i], &filter))
        .partition(|&&i| patina_core::is_mask_channel(&p.infos[i].name));
    let mut chips = |ui: &mut egui::Ui, list: &[usize]| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(5.0);
            for &i in list {
                if chip(ui, i, &p.infos[i], &p.displays[i]).clicked() {
                    p.displays[i].visible = true;
                    *p.selected = i;
                }
            }
        });
    };
    chips(ui, &markers);
    if !masks.is_empty() {
        egui::CollapsingHeader::new(format!("Masks and labels ({})", masks.len()))
            .id_salt("channel-masks")
            .default_open(markers.is_empty())
            .show(ui, |ui| chips(ui, &masks));
    }
    preset
}

/// Whether a channel fits the filter (lower case): by its name, or by its
/// published name, dye or what it shows, from its card.
fn matches(info: &ChannelInfo, filter: &str) -> bool {
    let has = |s: &str| s.to_lowercase().contains(filter);
    has(&info.name)
        || info
            .card
            .as_ref()
            .is_some_and(|k| has(&k.published) || has(&k.dye) || has(&k.shows))
}

fn channel_tip(i: usize, info: &ChannelInfo, what: &str) -> String {
    let mut tip = format!("Channel {}: {what}", i + 1);
    if i < 9 {
        tip += &format!(" (key {})", i + 1);
    }
    if let Some(k) = &info.card {
        for l in k.lines() {
            tip += &format!("\n{l}");
        }
    } else if let Some(nm) = info.emission_nm {
        tip += &format!("\nEmission {nm:.0} nm");
    }
    tip
}

/// A channel that is off: a dot of its colour and its name.
fn chip(ui: &mut egui::Ui, i: usize, info: &ChannelInfo, d: &ChannelDisplay) -> egui::Response {
    let label = info.label(i);
    // Room on the left for the dot, painted below (the font has no round
    // bullet).
    let r = ui
        .add(egui::Button::new(
            RichText::new(format!("    {label}")).color(ui.visuals().weak_text_color()),
        ))
        .on_hover_text(channel_tip(i, info, "click to show"));
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, false, &label)
    });
    ui.painter().circle_filled(
        Pos2::new(r.rect.left() + 11.0, r.rect.center().y),
        4.0,
        rgb(d.color),
    );
    r
}

/// The colours to pick from, then any other.
fn colour_menu(ui: &mut egui::Ui, d: &mut ChannelDisplay) -> bool {
    let mut touched = false;
    for (name, c) in NAMED {
        let mut job = egui::text::LayoutJob::default();
        for (text, color) in [("■ ", Some(rgb(c))), (name, None)] {
            let mut t = RichText::new(text);
            if let Some(c) = color {
                t = t.color(c);
            }
            t.append_to(
                &mut job,
                ui.style(),
                egui::FontSelection::Default,
                egui::Align::Center,
            );
        }
        if ui.button(job).clicked() {
            d.color = c;
            touched = true;
            ui.close();
        }
    }
    ui.separator();
    ui.menu_button("Custom colour", |ui| {
        let mut c = rgb(d.color);
        if egui::color_picker::color_picker_color32(ui, &mut c, egui::color_picker::Alpha::Opaque) {
            d.color = [c.r(), c.g(), c.b()];
            touched = true;
        }
    });
    touched
}

/// One channel that is on: its name and range, over a slider standing on
/// its histogram. Returns true if the row was changed, so it becomes the
/// selected channel.
fn channel_row(
    ui: &mut egui::Ui,
    index: usize,
    info: &ChannelInfo,
    d: &mut ChannelDisplay,
    pixel_type: PixelType,
    stats: Option<&ChannelStats>,
) -> bool {
    let mut touched = false;
    let black = d.min;
    let (lo, hi) = slider_bounds(d, pixel_type, stats);
    let label = info.label(index);
    ui.push_id(("channel", index), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let sw = ui
                .add_sized(
                    [16.0, 16.0],
                    egui::Button::new("").fill(rgb(d.color)).corner_radius(5.0),
                )
                .on_hover_text("Change the colour");
            let what = format!("Colour of {label}");
            sw.widget_info(|| {
                egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &what)
            });
            egui::Popup::menu(&sw).show(|ui| touched |= colour_menu(ui, d));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let float = is_float(pixel_type);
                let speed = f64::from((hi - lo) / 500.0).max(if float { 1e-4 } else { 1.0 });
                let decimals = if float { 3 } else { 0 };
                let mut field = |ui: &mut egui::Ui, v: &mut f32, width, does: &str, tip: &str| {
                    touched |= ui
                        .add_sized(
                            [width, 20.0],
                            egui::DragValue::new(v)
                                .speed(speed)
                                .max_decimals(decimals)
                                .min_decimals(decimals),
                        )
                        .on_hover_text(format!("{tip}\n{HOW}"))
                        .accessible_name(format!("{label}: {}, pixel value", does.to_lowercase()))
                        .changed();
                };
                let tip = "Pixels with this value or more have the channel's full colour";
                field(ui, &mut d.max, COLUMNS[1], FULL_COLOUR_AT, tip);
                let tip = "Pixels with this value or less are black";
                field(ui, &mut d.min, COLUMNS[0], BLACK_AT, tip);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // The name switches the channel off, as its chip
                    // switched it on.
                    let mut tip = channel_tip(index, info, "click to hide");
                    tip += "\nRight-click to change the colour";
                    if let Some(st) = stats {
                        tip += &format!(
                            "\nmin {}, max {}, mean {:.1}, sd {:.1}",
                            format_value(st.min),
                            format_value(st.max),
                            st.mean,
                            st.std_dev
                        );
                    }
                    let b = ui
                        .add(
                            egui::Button::new(RichText::new(&label).strong())
                                .frame_when_inactive(false)
                                .truncate(),
                        )
                        .on_hover_text(tip);
                    b.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::accesskit::Role::Button,
                            true,
                            true,
                            &label,
                        )
                    });
                    if b.clicked() {
                        d.visible = false;
                        touched = true;
                    }
                    b.context_menu(|ui| touched |= colour_menu(ui, d));
                });
            });
        });
        let width = ui.available_width();
        touched |= range_slider(
            ui,
            &label,
            width,
            &mut d.min,
            &mut d.max,
            (lo, hi),
            d.color,
            stats,
        )
        .changed();
    });
    // The end that was moved stops short of the other, which stays.
    if d.max <= d.min {
        let least = if is_float(pixel_type) { 1e-3 } else { 1.0 };
        if d.min == black {
            d.max = d.min + least;
        } else {
            d.min = d.max - least;
        }
    }
    touched
}

/// What the two ends of a channel's range do, in the words the browser uses
/// too (`web-shell/src/parts/Channels.svelte`).
const BLACK_AT: &str = "Black at";
const FULL_COLOUR_AT: &str = "Full colour at";

const HOW: &str = "Changes the picture only, not measurements.\nDrag, or double-click to type";

/// How wide the two columns of numbers are: room for five digits, and for
/// the heading.
const COLUMNS: [f32; 2] = [50.0, 72.0];

/// The headings over the two columns of numbers.
fn headings(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (words, width) in [(FULL_COLOUR_AT, COLUMNS[1]), (BLACK_AT, COLUMNS[0])] {
                let text = RichText::new(words).small().weak();
                ui.add_sized([width, 14.0], egui::Label::new(text).extend());
            }
        });
    });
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

/// What a press on a [`range_slider`] took hold of: where it began, and the
/// upper handle or the lower one once that is known.
#[derive(Debug, Default, Clone, Copy)]
struct Grab {
    from: f32,
    upper: Option<bool>,
}

/// A slider with handles for min and max. The channel's histogram (log
/// scale) stands on the track, and the track ramps from black to the
/// channel's colour between the handles.
#[allow(clippy::too_many_arguments)]
fn range_slider(
    ui: &mut egui::Ui,
    name: &str,
    width: f32,
    min: &mut f32,
    max: &mut f32,
    (lo, hi): (f32, f32),
    color: [u8; 3],
    stats: Option<&ChannelStats>,
) -> egui::Response {
    const HIST: f32 = 20.0;
    const HANDLE: f32 = 6.5;
    let (full, mut resp) =
        ui.allocate_exact_size(Vec2::new(width, HIST + 16.0), Sense::click_and_drag());
    // Room at the ends for half a handle.
    let rect = full.shrink2(Vec2::new(HANDLE + 0.5, 0.0));
    let to_x = |v: f32| rect.left() + ((v - lo) / (hi - lo)).clamp(0.0, 1.0) * rect.width();
    let to_v = |x: f32| lo + ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) * (hi - lo);

    // Each handle is a control of its own, so that a screen reader, a test
    // and an agent can find it by name.
    let track_y = rect.top() + HIST + 7.0;
    let handles = [(BLACK_AT, *min), (FULL_COLOUR_AT, *max)].map(|(end, v)| {
        let at = Rect::from_center_size(Pos2::new(to_x(v), track_y), Vec2::splat(2.0 * HANDLE));
        let r = ui.interact(at, resp.id.with(end), Sense::DRAG);
        r.widget_info(|| {
            egui::WidgetInfo::slider(
                true,
                f64::from(v),
                format!("{name}: {}", end.to_lowercase()),
            )
        });
        r
    });

    // Which handle moves is settled when the button goes down, and holds
    // until it is let go: the nearer one. Where the two are in one place,
    // the way the pointer goes says which.
    let held = resp.is_pointer_button_down_on()
        || handles
            .iter()
            .any(egui::Response::is_pointer_button_down_on);
    let id = resp.id.with("handle");
    if held && let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
        let grabbed: Option<Grab> = ui.data(|m| m.get_temp(id));
        let from = grabbed.map_or(p.x, |g| g.from);
        let (x0, x1) = (to_x(*min), to_x(*max));
        let upper = grabbed.and_then(|g| g.upper).or_else(|| {
            if x1 - x0 >= 1.0 {
                Some((from - x1).abs() < (from - x0).abs())
            } else if (p.x - from).abs() >= 1.0 {
                Some(p.x > from)
            } else {
                None
            }
        });
        ui.data_mut(|m| m.insert_temp(id, Grab { from, upper }));
        let before = (*min, *max);
        match upper {
            // A press alone on a handle leaves it where it is.
            _ if p.x == from && handles.iter().any(|h| h.rect.contains(p)) => {}
            Some(true) => *max = to_v(p.x).max(*min),
            Some(false) => *min = to_v(p.x).min(*max),
            None => {}
        }
        if (*min, *max) != before {
            resp.mark_changed();
        }
    } else {
        ui.data_mut(|m| m.remove_temp::<Grab>(id));
    }

    let painter = ui.painter_at(full.expand(2.0));
    let c = rgb(color);
    let track = Rect::from_min_max(
        Pos2::new(rect.left(), rect.top() + HIST + 5.0),
        Pos2::new(rect.right(), rect.top() + HIST + 9.0),
    );
    let (x0, x1) = (to_x(*min), to_x(*max));
    if let Some(st) = stats {
        let peak = st.bins.iter().copied().max().unwrap_or(0).max(1) as f32;
        let norm = (1.0 + peak).ln();
        let span = (st.hist_hi - st.hist_lo) / st.bins.len().max(1) as f32;
        for (i, &count) in st.bins.iter().enumerate() {
            if count == 0 {
                continue;
            }
            let a = to_x(st.hist_lo + i as f32 * span);
            let b = to_x(st.hist_lo + (i + 1) as f32 * span).max(a + 1.0);
            let h = (1.0 + count as f32).ln() / norm * HIST;
            // Dim outside the range on show.
            let shown = b >= x0 && a <= x1;
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(a, rect.top() + HIST - h),
                    Pos2::new(b, rect.top() + HIST),
                ),
                0.0,
                c.gamma_multiply(if shown { 0.55 } else { 0.18 }),
            );
        }
    }
    painter.rect_filled(track, 2.0, ui.visuals().widgets.inactive.bg_fill);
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
    quad(x0, x1, c.gamma_multiply(0.25), c);
    quad(x1, track.right(), c, c);
    painter.add(mesh);
    let ring = if resp.hovered() || resp.dragged() {
        c
    } else {
        ui.visuals().panel_fill
    };
    for x in [x0, x1] {
        let at = Pos2::new(x, track.center().y);
        painter.circle(at, HANDLE, Color32::WHITE, Stroke::new(2.5, ring));
    }
    resp.on_hover_text(format!(
        "{} – {}: drag a handle to set the display range",
        format_value(*min),
        format_value(*max)
    ))
}
