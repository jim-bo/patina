//! Distances between cells, in the Cells card: what to measure, and the
//! result kept with the slide's cells. Every button is a `spatial.*`
//! command, as an agent would send it.

use std::collections::BTreeSet;

use egui::{Color32, RichText};
use patina_api::json;
use patina_core::Detections;
use patina_core::annotation::Annotations;
use patina_core::spatial::{Settings, Spatial, UNCLASSIFIED};

use crate::annotate::Edit;
use crate::spatial::{MEASURE, REMOVE};
use crate::theme::tokens;

/// Classes shown in the table of neighbours; the file has them all.
const MOST: usize = 8;

/// What the section remembers between frames.
#[derive(Default)]
pub struct SpatialUi {
    from: String,
    to: String,
    radius: f64,
    within: String,
    border: String,
    band: f64,
    /// What was last seen of the cells and outlines, the classes there are,
    /// and whether the result is still about them.
    seen: Option<((u64, u64), Seen)>,
}

#[derive(Clone, Default)]
struct Seen {
    classes: Vec<String>,
    outlined: Vec<String>,
    current: bool,
}

fn look(d: &Detections, anns: &Annotations) -> Seen {
    let all = patina_core::explore::CellSet::full(d.len());
    let mut classes: Vec<(String, usize)> = patina_core::explore::class_counts(d, &all)
        .into_iter()
        .map(|(c, n)| (if c.is_empty() { UNCLASSIFIED.into() } else { c }, n))
        .collect();
    classes.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let areas = anns.all().iter().filter(|a| a.shape.is_area());
    let outlined: BTreeSet<String> = areas.filter_map(|a| a.class.clone()).collect();
    let current = d.explore.spatial.as_ref();
    Seen {
        classes: classes.into_iter().map(|c| c.0).collect(),
        outlined: outlined.into_iter().collect(),
        current: current.is_none_or(|r| r.is_current(d, anns.all())),
    }
}

fn choose(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    options: &[String],
    none: Option<&str>,
    say: impl Fn(&str) -> String,
) {
    let l = ui.label(label);
    let now = match (value.is_empty(), none) {
        (true, Some(none)) => none.to_owned(),
        (true, None) => "Choose…".to_owned(),
        _ => say(value),
    };
    egui::ComboBox::from_id_salt(("spatial", label))
        .width(170.0)
        .selected_text(now)
        .show_ui(ui, |ui| {
            if let Some(none) = none {
                ui.selectable_value(value, String::new(), none);
            }
            for o in options {
                ui.selectable_value(value, o.clone(), say(o));
            }
        })
        .response
        .labelled_by(l.id);
    ui.end_row();
}

pub fn section(
    ui: &mut egui::Ui,
    d: &Detections,
    anns: &Annotations,
    may: bool,
    every: &mut Option<Settings>,
    st: &mut SpatialUi,
) -> Vec<Edit> {
    let mut edits = Vec::new();
    if d.is_empty() {
        return edits;
    }
    egui::CollapsingHeader::new("Distances between cells")
        .id_salt("explore-spatial")
        .default_open(d.explore.spatial.is_some())
        .show(ui, |ui| {
            let now = (d.generation(), anns.generation());
            if st.seen.as_ref().map(|s| s.0) != Some(now) {
                st.seen = Some((now, look(d, anns)));
                // What was measured last, to change one thing about it.
                if let Some(r) = &d.explore.spatial
                    && st.from.is_empty()
                    && st.to.is_empty()
                {
                    let s = r.settings.clone();
                    (st.from, st.to, st.within, st.border) = (s.from, s.to, s.within, s.border);
                    (st.radius, st.band) = (s.radius_um, s.band_um);
                }
            }
            let seen = st.seen.as_ref().map(|s| s.1.clone()).unwrap_or_default();
            if may {
                form(ui, &seen, st, &mut edits);
            }
            match &d.explore.spatial {
                Some(r) => {
                    let colored = d.colored_by().map(|b| b.0.column.as_str())
                        == r.columns.first().map(String::as_str);
                    result(ui, r, colored, seen.current, may, &mut edits);
                    // Offered by the caller, where there are other slides.
                    if every.is_some() {
                        let b = ui.button("Measure every slide like this…");
                        let b = b.on_hover_text(
                            "The other slides of the project, with the same settings, into the \
                             patient data",
                        );
                        *every = b.clicked().then(|| r.settings.clone());
                    }
                }
                None if !may => _ = ui.weak("Nothing has been measured on this slide."),
                None => {}
            }
        });
    edits
}

fn form(ui: &mut egui::Ui, seen: &Seen, st: &mut SpatialUi, edits: &mut Vec<Edit>) {
    if st.radius <= 0.0 {
        (st.radius, st.band) = (30.0, 50.0);
    }
    if seen.classes.len() < 2 {
        ui.weak(
            "The cells need classes first: use a detector that names them, or set gates and \
             phenotypes on a multiplex slide.",
        );
    }
    for (v, all) in [
        (&mut st.from, &seen.classes),
        (&mut st.to, &seen.classes),
        (&mut st.within, &seen.outlined),
        (&mut st.border, &seen.outlined),
    ] {
        if !all.contains(v) {
            v.clear();
        }
    }
    let same = |c: &str| c.to_owned();
    egui::Grid::new("spatial-form")
        .num_columns(2)
        .show(ui, |ui| {
            choose(ui, "From each", &mut st.from, &seen.classes, None, same);
            choose(ui, "To the nearest", &mut st.to, &seen.classes, None, same);
            let l = ui.label("Neighbours are within");
            ui.add(
                egui::DragValue::new(&mut st.radius)
                    .range(1.0..=500.0)
                    .suffix(" µm"),
            )
            .labelled_by(l.id)
            .on_hover_text("Between the centres of two cells");
            ui.end_row();
            let of = |c: &str| format!("In outlines of {c}");
            choose(
                ui,
                "Which cells",
                &mut st.within,
                &seen.outlined,
                Some("All cells"),
                of,
            );
            let none = "No bands";
            choose(
                ui,
                "Bands along the border of",
                &mut st.border,
                &seen.outlined,
                Some(none),
                same,
            );
            if !st.border.is_empty() {
                let l = ui.label("Each band is");
                ui.add(
                    egui::DragValue::new(&mut st.band)
                        .range(1.0..=2000.0)
                        .suffix(" µm wide"),
                )
                .labelled_by(l.id);
                ui.end_row();
            }
        });
    let ready = !st.from.is_empty() && !st.to.is_empty();
    if ui
        .add_enabled(ready, egui::Button::new("Measure distances"))
        .on_disabled_hover_text("Choose two classes of cells first. They may be the same.")
        .clicked()
    {
        edits.push((
            MEASURE,
            json!({
                "from": st.from, "to": st.to, "radius_um": st.radius,
                "within": st.within, "border": st.border, "band_um": st.band,
            }),
        ));
    }
}

/// Blue where a pair is rarer than chance, red where it is more common.
fn tint(ratio: f64) -> Color32 {
    let far = (ratio.max(1e-3).log2() / 3.0).clamp(-1.0, 1.0) as f32;
    let to = if far < 0.0 {
        Color32::from_rgb(60, 120, 220)
    } else {
        Color32::from_rgb(210, 80, 60)
    };
    to.gamma_multiply(far.abs() * 0.7)
}

/// How many times chance, in as many digits as mean something.
pub fn times(ratio: Option<f64>) -> String {
    match ratio {
        None => "–".into(),
        Some(r) if r >= 10.0 => format!("{r:.0}×"),
        Some(r) => format!("{r:.1}×").replace("0.0×", "<0.1×"),
    }
}

fn result(
    ui: &mut egui::Ui,
    r: &Spatial,
    colored: bool,
    current: bool,
    may: bool,
    edits: &mut Vec<Edit>,
) {
    let s = &r.settings;
    ui.add_space(6.0);
    if !current {
        ui.colored_label(
            tokens::WARNING,
            "The cells or outlines have changed since this was measured. Measure again.",
        );
    }
    if let Some(p) = &r.pair {
        ui.label(RichText::new(format!("{} to the nearest {}", s.from, s.to)).strong());
        let [a, b, c] = p.quartiles;
        ui.label(format!(
            "Median {b:.1} µm; half of them between {a:.1} and {c:.1} µm"
        ));
        ui.label(format!(
            "{:.0}% have one within {} µm; {:.1} each on average",
            p.percent_within, s.radius_um, p.mean_count
        ));
        ui.weak(format!(
            "Cells: {} {}, {} {}",
            p.from_cells, s.from, p.to_cells, s.to
        ));
        ui.add_space(6.0);
    }
    if r.classes.len() > 1 {
        neighbours(ui, r);
    }
    if !r.bands.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Along the border of {}", s.border)).strong());
        let shown = bands_of(r);
        egui::ScrollArea::horizontal()
            .id_salt("spatial-bands-scroll")
            .show(ui, |ui| {
                egui::Grid::new("spatial-bands")
                    .num_columns(2 + shown.len())
                    .striped(true)
                    .show(ui, |ui| {
                        ui.weak(match r.bands.iter().all(|b| b.area_mm2.is_some()) {
                            true => "Cells per mm²",
                            false => "Cells per mm², or a count",
                        });
                        for c in &shown {
                            ui.strong(c);
                        }
                        ui.weak("Area");
                        ui.end_row();
                        for b in &r.bands {
                            ui.label(b.name());
                            for c in &shown {
                                let n = b.count(c);
                                match b.density(c) {
                                    Some(v) => ui.label(format!("{v:.0}")),
                                    None => ui.weak(format!("{n} cells")),
                                }
                                .on_hover_text(match b.area_mm2 {
                                    Some(a) => format!("{n} cells in {a:.3} mm²"),
                                    None => format!("{n} cells; the area is not known"),
                                });
                            }
                            ui.weak(match b.area_mm2 {
                                Some(a) => format!("{a:.2} mm²"),
                                None => "not known".into(),
                            });
                            ui.end_row();
                        }
                    });
            });
        if let Some(text) = r.inside_text(&shown) {
            ui.label(text);
        }
    }
    for n in &r.notes {
        ui.weak(n);
    }
    ui.weak(match r.checked.as_str() {
        "no" => "No one has checked these cells or their classes.",
        _ => "Whether a person checked these cells and their classes is not stated.",
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Export…")
            .on_hover_text("The numbers and how they were measured, as CSV")
            .clicked()
        {
            edits.push(("spatial.export", json!({})));
        }
        if let Some(c) = r.columns.first()
            && ui
                .button(if colored {
                    "Colour cells by class"
                } else {
                    "Colour cells by distance"
                })
                .on_hover_text(c)
                .clicked()
        {
            let by = if colored { "class" } else { c };
            edits.push(("detections.color-by", json!({"by": by})));
        }
        if may
            && ui
                .button("Remove result")
                .on_hover_text("The cells stay")
                .clicked()
        {
            edits.push((REMOVE, json!({})));
        }
    });
}

/// The classes to show bands of: those measured, else the most common.
fn bands_of(r: &Spatial) -> Vec<String> {
    let s = &r.settings;
    let mut out: Vec<String> = vec![s.from.clone(), s.to.clone()];
    out.retain(|c| !c.is_empty());
    out.dedup();
    if out.is_empty() {
        out = common(r).into_iter().take(3).collect();
    }
    out
}

fn common(r: &Spatial) -> Vec<String> {
    let mut all: Vec<(&String, &usize)> = r.classes.iter().collect();
    all.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    all.into_iter().map(|c| c.0.clone()).collect()
}

fn neighbours(ui: &mut egui::Ui, r: &Spatial) {
    ui.label(RichText::new("Neighbours, against chance").strong())
        .on_hover_text(
            "How often two classes lie within the distance above of each other, compared with \
             the same cells having their classes dealt out at random. 1× is chance.",
        );
    let all = common(r);
    let shown = &all[..all.len().min(MOST)];
    egui::ScrollArea::horizontal()
        .id_salt("spatial-neighbours")
        .show(ui, |ui| {
            egui::Grid::new("spatial-neighbours").show(ui, |ui| {
                ui.label("");
                for c in shown {
                    ui.strong(c);
                }
                ui.end_row();
                for a in shown {
                    ui.strong(a);
                    for b in shown {
                        let c = r.contact(a, b);
                        let ratio = c.and_then(|c| c.ratio);
                        let fill = ratio.map_or(Color32::TRANSPARENT, tint);
                        egui::Frame::new()
                            .fill(fill)
                            .inner_margin(4)
                            .show(ui, |ui| ui.label(times(ratio)))
                            .response
                            .on_hover_text(c.map_or(String::new(), |c| {
                                format!(
                                    "{a} beside {b}: {} pairs, {:.0} by chance",
                                    c.pairs, c.expected
                                )
                            }));
                    }
                    ui.end_row();
                }
            });
        });
    ui.weak("1× is chance: the same cells with their classes dealt out at random.");
    if all.len() > MOST {
        ui.weak(format!(
            "The {MOST} most common classes. Export has them all."
        ));
    }
}
