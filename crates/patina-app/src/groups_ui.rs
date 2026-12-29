//! Groups of cells by neighbourhood, in the Cells card: how to make them,
//! and what each holds. Every button is a command, as an agent would send it.

use std::collections::BTreeSet;

use egui::{Color32, RichText, Sense, Vec2};
use patina_api::json;
use patina_core::Detections;
use patina_core::annotation::Annotations;
use patina_core::slide_cells::What;
use patina_core::spatial::groups::{COLORS, COLUMN, Groups, Model, Settings};

use crate::annotate::Edit;
use crate::theme::tokens;

/// Classes shown in the table; the file has them all.
const MOST: usize = 8;
/// Groups of other slides that are offered.
const KNOWN: usize = 5;

/// What the section remembers between frames, and from slide to slide.
#[derive(Default)]
pub struct GroupsUi {
    near: usize,
    groups: usize,
    within: String,
    /// The groups to find again, by their title.
    like: String,
    /// Those learned on slides seen lately, the last first.
    known: Vec<Model>,
    /// Those of the project's tables, and the slide they were read at.
    shared: Option<(String, Vec<Model>)>,
    /// When the result that the form shows was made.
    shown: Option<(String, Option<String>)>,
    /// The last cells and outlines, and what was seen of them.
    seen: Option<((u64, u64), Seen)>,
}

#[derive(Clone, Default)]
struct Seen {
    outlined: Vec<String>,
    /// How many classes of cells there are.
    classes: usize,
    /// Whether the result is still about these cells.
    current: bool,
}

impl GroupsUi {
    /// Offer the groups learned on this slide on others.
    fn learned(&mut self, m: &Model) {
        self.known.retain(|k| k.learned_on != m.learned_on);
        self.known.insert(0, m.clone());
        self.known.truncate(KNOWN);
    }

    /// Whether the project's groups have to be read, again after they
    /// changed ([`Self::reread`]).
    pub fn wants_shared(&self, slide: &str) -> bool {
        self.shared.as_ref().is_none_or(|(at, _)| at != slide)
    }

    pub fn share(&mut self, slide: &str, models: Vec<Model>) {
        self.shared = Some((slide.to_owned(), models));
    }

    pub fn reread(&mut self) {
        self.shared = None;
    }

    /// The groups offered on this slide, by title. Those in the project's
    /// tables come first: an older result on a slide can have the same title.
    fn offered(&self, slide: &str) -> Vec<(String, &Model)> {
        let mut out: Vec<(String, &Model)> = Vec::new();
        let shared = self.shared.iter().flat_map(|(_, all)| all);
        for m in shared.chain(&self.known).filter(|m| m.learned_on != slide) {
            let title = m.title();
            if out.iter().all(|(t, _)| *t != title) {
                out.push((title, m));
            }
        }
        out
    }
}

pub fn section(
    ui: &mut egui::Ui,
    d: &Detections,
    anns: &Annotations,
    slide: &str,
    may: bool,
    every: &mut Option<Option<What>>,
    st: &mut GroupsUi,
) -> Vec<Edit> {
    let mut edits = Vec::new();
    let r = d.explore.groups.as_ref();
    if d.is_empty() || (r.is_none() && !may) {
        return edits;
    }
    egui::CollapsingHeader::new("Neighbourhoods")
        .id_salt("explore-groups")
        .default_open(r.is_some())
        .show(ui, |ui| {
            let now = (d.generation(), anns.generation());
            if st.seen.as_ref().map(|s| s.0) != Some(now) {
                let all = patina_core::explore::CellSet::full(d.len());
                let classes = patina_core::explore::class_counts(d, &all).len();
                let areas = anns.all().iter().filter(|a| a.shape.is_area());
                let outlined: BTreeSet<String> = areas.filter_map(|a| a.class.clone()).collect();
                let current = r.is_none_or(|r| r.is_current(d, anns.all()));
                let outlined = outlined.into_iter().collect();
                let seen = Seen {
                    outlined,
                    classes,
                    current,
                };
                st.seen = Some((now, seen));
                match r {
                    Some(r) if r.learned_on.is_none() => st.learned(&r.model),
                    Some(_) => {}
                    // Taken away, so no longer offered elsewhere either.
                    None => st.known.retain(|k| k.learned_on != slide),
                }
                // The form starts from the result, so that what it says is
                // what is on the slide until someone changes it.
                if let Some(r) = r {
                    let made = Some((slide.to_owned(), r.created.clone()));
                    if st.shown != made {
                        st.shown = made;
                        (st.near, st.groups) = (r.settings.near, r.groups.len());
                        st.within.clone_from(&r.settings.within);
                    }
                }
            }
            let seen = st.seen.as_ref().map(|s| s.1.clone()).unwrap_or_default();
            if may {
                form(ui, slide, &seen, st, &mut edits);
            }
            let Some(r) = r else { return };
            let by = d.colored_by().is_some_and(|b| b.0.column == COLUMN);
            result(ui, r, by, seen.current, may, &mut edits);
            if every.is_some() {
                let b = ui.button("Group every slide…").on_hover_text(
                    "The other slides of the project, into these groups or into new ones learned \
                     on all of them. The share of each goes into the patient data",
                );
                if b.clicked() {
                    let s = Settings {
                        near: st.near,
                        groups: st.groups,
                        within: st.within.clone(),
                        like: Some(r.model.clone()),
                    };
                    *every = Some(Some(What::Groups(s)));
                }
            }
        });
    edits
}

fn form(ui: &mut egui::Ui, slide: &str, seen: &Seen, st: &mut GroupsUi, edits: &mut Vec<Edit>) {
    let (outlined, classes) = (&seen.outlined, seen.classes);
    let usual = Settings::default();
    if st.near == 0 {
        (st.near, st.groups) = (usual.near, usual.groups);
    }
    ui.weak("Groups cells that have the same mix of classes around them.");
    if classes < 2 {
        ui.weak(
            "The cells need classes first: use a detector that names them, or set gates and \
             phenotypes on a multiplex slide.",
        );
    }
    if !outlined.contains(&st.within) {
        st.within.clear();
    }
    let offered = st.offered(slide).into_iter();
    let (others, models): (Vec<String>, Vec<Model>) = offered.map(|(t, m)| (t, m.clone())).unzip();
    if !others.contains(&st.like) {
        st.like.clear();
    }
    egui::Grid::new("groups-form")
        .num_columns(2)
        .show(ui, |ui| {
            if !others.is_empty() {
                let own = Some("New, learned on this slide");
                let as_on = |on: &str| format!("The {on}");
                crate::spatial_ui::choose(ui, "Which groups", &mut st.like, &others, own, as_on);
            }
            if st.like.is_empty() {
                for (label, value, range, tip) in [
                    (
                        "Nearest cells",
                        &mut st.near,
                        3..=100,
                        "How many cells are a cell's neighbourhood, itself among them",
                    ),
                    (
                        "Groups",
                        &mut st.groups,
                        2..=COLORS.len(),
                        "There is no right number: try a few, and keep the one whose groups you \
                         can name",
                    ),
                ] {
                    let l = ui.label(label);
                    ui.add(egui::DragValue::new(value).range(range))
                        .labelled_by(l.id)
                        .on_hover_text(tip);
                    ui.end_row();
                }
            }
            let of = |c: &str| format!("In outlines of {c}");
            let all = Some("All cells");
            crate::spatial_ui::choose(ui, "Cells to group", &mut st.within, outlined, all, of);
        });
    if ui
        .add_enabled(classes > 1, egui::Button::new("Group cells"))
        .clicked()
    {
        let mut ask = json!({ "within": st.within });
        match others.iter().position(|t| *t == st.like) {
            Some(at) => ask["like"] = json!(models[at]),
            None => (ask["near"], ask["groups"]) = (json!(st.near), json!(st.groups)),
        }
        edits.push(("spatial.group", ask));
    }
}

fn result(
    ui: &mut egui::Ui,
    r: &Groups,
    colored: bool,
    current: bool,
    may: bool,
    edits: &mut Vec<Edit>,
) {
    ui.add_space(6.0);
    if !current {
        ui.colored_label(
            tokens::WARNING,
            "The cells or outlines have changed since they were grouped. Group them again.",
        );
    }
    let title = match &r.learned_on {
        Some(on) => format!("Groups as learned on {on}"),
        None => "Groups learned on this slide".into(),
    };
    ui.label(RichText::new(title).strong());
    let mut classes: Vec<(&String, usize)> = r.classes.iter().map(|(c, n)| (c, *n)).collect();
    classes.sort_by_key(|c| std::cmp::Reverse(c.1));
    let shown = &classes[..classes.len().min(MOST)];
    egui::ScrollArea::horizontal()
        .id_salt("groups-scroll")
        .show(ui, |ui| {
            egui::Grid::new("groups-table")
                .num_columns(2 + shown.len())
                .show(ui, |ui| {
                    ui.weak("Group");
                    ui.weak("Cells");
                    for (c, _) in shown {
                        ui.strong(*c);
                    }
                    ui.end_row();
                    for (i, g) in r.groups.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let (at, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                            let [red, green, blue] = g.color;
                            let color = Color32::from_rgb(red, green, blue);
                            ui.painter().circle_filled(at.center(), 5.0, color);
                            let n = i + 1;
                            let b = ui.small_button(n.to_string());
                            let b = b.on_hover_text(format!("{}. Select its cells", g.name));
                            if b.clicked() {
                                let query =
                                    json!({"kind": "range", "column": COLUMN, "min": n, "max": n});
                                edits.push(("selection.set", json!({ "query": query })));
                            }
                        });
                        ui.label(format!("{:.1}%", g.percent))
                            .on_hover_text(format!("{} cells", g.cells));
                        for (c, _) in shown {
                            let v = g.around.get(*c).copied().unwrap_or(0.0);
                            let tint = tokens::ACCENT.gamma_multiply(v as f32 / 100.0 * 0.7);
                            ui.label(RichText::new(format!(" {v:.0}% ")).background_color(tint));
                        }
                        ui.end_row();
                    }
                });
        });
    ui.weak("The classes of the cells around those of each group, themselves among them.");
    if classes.len() > MOST {
        ui.weak(format!(
            "These are the {MOST} most common classes; the file has them all."
        ));
    }
    if let Some([half, most]) = r.reach_um {
        ui.weak(format!(
            "The {} nearest cells lie within {half:.0} µm for half of the cells, and within \
             {most:.0} µm for 95%.",
            r.settings.near
        ));
    }
    for n in &r.notes {
        ui.weak(n);
    }
    ui.weak(match r.checked.as_str() {
        "no" => "No one has checked these cells or their classes.",
        _ => "Whether a person checked these cells and their classes is not stated.",
    });
    ui.horizontal_wrapped(|ui| {
        let b = ui.button("Export groups…");
        let b = b.on_hover_text("What each group holds and how they were made, as CSV");
        if b.clicked() {
            edits.push(("spatial.export-groups", json!({})));
        }
        let (label, by) = match colored {
            true => ("Colour cells by class", "class"),
            false => ("Colour cells by group", COLUMN),
        };
        if ui.button(label).clicked() {
            edits.push(("detections.color-by", json!({ "by": by })));
        }
        if may
            && ui
                .button("Remove groups")
                .on_hover_text("The cells stay")
                .clicked()
        {
            edits.push(("spatial.remove-groups", json!({})));
        }
    });
}
