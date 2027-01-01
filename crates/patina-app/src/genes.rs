//! Gene counts of cells: listing the genes, colouring the cells by one of
//! them or by any other measurement, and opening the folder of a Xenium run
//! with the cells its software found.
//!
//! The counts are kept by [`patina_core::genes`], and Xenium's files are
//! read by `patina_analysis::xenium`.

use std::sync::Arc;

use egui::{Rect, Sense, Vec2};
use patina_api::{Command, CommandResult, Extension, Layer, Menu, Registry, Viewer, json};
use patina_core::gene_sets::{self, Offer};
use patina_core::genes::{ColorBy, Genes, MOST_TOGETHER, is_counts};
use serde_json::Value;

use crate::annotate::Edit;
use crate::explore_ui::{color_bar, fmt_num, ramp};

/// How many genes and measurements the menu shows at a time.
const LISTED: usize = 12;

/// What the layer list shows of how the cells are coloured.
#[derive(Default)]
pub struct Coloring {
    pub by: Option<ColorBy>,
    pub genes: Option<Arc<Genes>>,
    /// The dataset in the catalog that the run is from, and its name there.
    pub run: Option<(String, String)>,
    /// The measurements there are.
    pub columns: Vec<String>,
    /// The spatial run (Xenium or Visium HD) that the image is of, while its
    /// cells are not on it.
    pub offer: Option<RunOffer>,
    /// Brightfield RGB slide (such as H&E): 0-count cells are drawn as outline
    /// without fill so tissue shows through.
    pub brightfield: bool,
}

/// An offer card to attach cells and gene counts from a spatial run beside
/// the open slide.
#[derive(Debug, Clone)]
pub struct RunOffer {
    pub title: &'static str,
    pub note: &'static str,
    pub action: &'static str,
    pub command: &'static str,
    pub args: Value,
}

/// The colours of genes shown as points, bright on a dark image and apart for
/// people who are colour-blind; the shapes of [`mark`] help too.
pub const POINT_COLORS: [[u8; 3]; 8] = [
    [255, 176, 0],
    [86, 214, 255],
    [255, 105, 180],
    [120, 255, 120],
    [255, 255, 110],
    [170, 140, 255],
    [255, 110, 70],
    [255, 255, 255],
];

/// The colours of genes shown at once in the cells. The pictures on the
/// site's front page (deploy/cloudflare/public/index.html) use them too.
pub const GENE_COLORS: [[u8; 3]; MOST_TOGETHER] = [
    [255, 95, 162],
    [255, 210, 63],
    [58, 166, 255],
    [66, 230, 149],
    [255, 140, 43],
];
/// The colour of a cell with none of the genes shown.
const NONE_OF_THEM: [f32; 3] = [34.0, 38.0, 62.0];
/// How strongly cells are filled when several genes are shown: their
/// colours would not read true with the image showing through.
pub const TOGETHER_FILL: f32 = 0.88;

/// The colour of a cell, or of a place, that holds this much of each gene (0
/// to 1, with the gene's colour), and how strong it is. The gene it has most
/// of decides; near equals mix.
pub fn together(places: impl Iterator<Item = (f32, usize)>) -> ([u8; 3], f32) {
    let (mut sum, mut all, mut most) = ([0.0f32; 3], 0.0f32, 0.0f32);
    for (t, color) in places {
        // Little of a gene is faint, so a stray transcript is not taken for
        // a cell that has the gene.
        let a = t * t * (3.0 - 2.0 * t);
        let weight = a.powi(3);
        most = most.max(a);
        all += weight;
        for (s, c) in sum.iter_mut().zip(GENE_COLORS[color % GENE_COLORS.len()]) {
            *s += weight * f32::from(c);
        }
    }
    let rgb = [0, 1, 2].map(|k| {
        let of_genes = if all > 0.0 { sum[k] / all } else { 0.0 };
        (NONE_OF_THEM[k] * (1.0 - most) + of_genes * most).round() as u8
    });
    (rgb, most)
}

/// A gene shown as points, in the layer list.
pub struct PointRow {
    pub gene: String,
    pub look: usize,
    pub on: bool,
    /// None while they are being read.
    pub count: Option<usize>,
    pub in_cells: usize,
    pub left_out: usize,
}

/// What the layer list shows of single transcripts, on the image of a
/// Xenium run.
pub struct PointCard {
    pub rows: Vec<PointRow>,
}

/// Add a mark `r` from the middle to the edge: a disc, a square, a triangle
/// or a diamond, by its look.
pub fn mark(mesh: &mut egui::Mesh, at: egui::Pos2, r: f32, look: usize, color: egui::Color32) {
    const DISC: [[f32; 2]; 6] = [
        [1.0, 0.0],
        [0.5, 0.87],
        [-0.5, 0.87],
        [-1.0, 0.0],
        [-0.5, -0.87],
        [0.5, -0.87],
    ];
    const SQUARE: [[f32; 2]; 4] = [[-0.85, -0.85], [0.85, -0.85], [0.85, 0.85], [-0.85, 0.85]];
    const TRIANGLE: [[f32; 2]; 3] = [[0.0, -1.15], [1.05, 0.75], [-1.05, 0.75]];
    const DIAMOND: [[f32; 2]; 4] = [[0.0, -1.2], [1.2, 0.0], [0.0, 1.2], [-1.2, 0.0]];
    let corners: &[[f32; 2]] = match look % 4 {
        0 => &DISC,
        1 => &SQUARE,
        2 => &TRIANGLE,
        _ => &DIAMOND,
    };
    let base = mesh.vertices.len() as u32;
    for [x, y] in corners {
        mesh.colored_vertex(at + Vec2::new(x * r, y * r), color);
    }
    for k in 2..corners.len() as u32 {
        mesh.add_triangle(base, base + k - 1, base + k);
    }
}

/// The rows of the transcripts card: a line for each gene shown, and the
/// menu to add one.
pub fn point_rows(ui: &mut egui::Ui, card: &PointCard, genes: &Genes, run: &mut Vec<Edit>) {
    let names = |without: &str| -> Vec<&str> {
        let rows = card.rows.iter().map(|r| r.gene.as_str());
        rows.filter(|g| *g != without).collect()
    };
    for r in &card.rows {
        ui.horizontal(|ui| {
            if crate::annotate::eye(ui, r.on, &format!("transcripts of {}", r.gene)) {
                let hidden = card.rows.iter().filter(|o| o.on == (o.gene == r.gene));
                let hidden: Vec<&str> = hidden.map(|o| o.gene.as_str()).collect();
                run.push(("genes.transcripts", json!({ "hidden": hidden })));
            }
            let (at, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
            let [red, green, blue] = POINT_COLORS[r.look % POINT_COLORS.len()];
            let mut mesh = egui::Mesh::default();
            let color = egui::Color32::from_rgb(red, green, blue);
            mark(&mut mesh, at.center(), 5.0, r.look, color);
            ui.painter().add(mesh);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tip = format!("Remove the transcripts of {}", r.gene);
                let x = ui.add(egui::Button::new(crate::icons::icon(crate::icons::CLOSE).size(12.0)).frame(false));
                if x.on_hover_text(&tip).accessible_name(tip).clicked() {
                    run.push(("genes.transcripts", json!({ "genes": names(&r.gene) })));
                }
                let thousands = crate::annotate::thousands;
                match r.count {
                    None => {
                        ui.weak("reading…");
                    }
                    Some(n) => {
                        let share = 100.0 * r.in_cells as f64 / n.max(1) as f64;
                        ui.weak(thousands(n)).on_hover_text(format!(
                            "{share:.0}% of them are in a cell. {} more of low quality are not shown.",
                            thousands(r.left_out)
                        ));
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(&r.gene).truncate());
                });
            });
        });
    }
    if card.rows.len() >= POINT_COLORS.len() {
        ui.weak(format!("{} genes at most", POINT_COLORS.len()));
        return;
    }
    let config = egui::containers::menu::MenuConfig::new()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    egui::containers::menu::MenuButton::new("Add a gene…")
        .config(config)
        .ui(ui, |ui| {
            ui.set_min_width(200.0);
            let id = egui::Id::unique("transcripts-of");
            let hint = "Find a gene";
            let (mut find, field) = find_field(ui, id, hint);
            let part = find.trim().to_lowercase();
            let shown = names("");
            let found = genes.search(&part, false, LISTED + shown.len());
            let new = |f: &&usize| !shown.contains(&genes.features()[**f].name.as_str());
            let found: Vec<usize> = found.iter().filter(new).take(LISTED).copied().collect();
            if found.is_empty() {
                ui.weak("No other gene of this panel has that in its name");
            }
            let mut chosen = None;
            for &f in &found {
                let one = &genes.features()[f];
                let r = ui.selectable_label(false, &one.name);
                if r.on_hover_text(&one.id).clicked() {
                    chosen = Some(f);
                }
            }
            if entered(ui, &field) && !part.is_empty() {
                chosen = found.first().copied();
            }
            if let Some(f) = chosen {
                let mut all = shown;
                all.push(&genes.features()[f].name);
                run.push(("genes.transcripts", json!({ "genes": all })));
                find.clear();
                ui.close();
            }
            ui.data_mut(|d| d.insert_temp(id, find));
        });
}

/// The search field at the top of a menu, with what was typed there before.
fn find_field(ui: &mut egui::Ui, id: egui::Id, hint: &str) -> (String, egui::Response) {
    let mut find: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let field = ui
        .add(
            egui::TextEdit::singleline(&mut find)
                .hint_text(hint)
                .desired_width(200.0),
        )
        .accessible_name(hint);
    if ui.memory(|m| m.focused().is_none()) {
        field.request_focus();
    }
    (find, field)
}

/// Enter was pressed in the field.
fn entered(ui: &egui::Ui, field: &egui::Response) -> bool {
    field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// "EPCAM" for "Gene: EPCAM"; other measurements as they are.
fn short(column: &str) -> &str {
    column.strip_prefix("Gene: ").unwrap_or(column)
}

/// The ends of the scale, as text. Cells over the top have the brightest
/// colour too, so the top says "or more".
fn ends(min: f32, max: f32) -> [String; 2] {
    let text = |v: f32| {
        if v.fract() == 0.0 {
            format!("{v:.0}")
        } else {
            fmt_num(f64::from(v))
        }
    };
    [text(min), format!("{} or more", text(max))]
}

/// 0.11, 0.8, 2.4: what a number below 10 says in two digits.
fn two_digits(v: f32) -> String {
    let v: f32 = format!("{v:.1e}").parse().unwrap_or(v);
    v.to_string()
}

/// "Gene: EPCAM (transcripts per cell)"; from afar, that they are averages.
fn title(by: &ColorBy, afar: bool) -> String {
    let unit = match (is_counts(&by.column), afar) {
        (true, true) => " (average transcripts per cell)",
        (true, false) => " (transcripts per cell)",
        _ => "",
    };
    format!("{}{unit}", by.column)
}

/// The key to the colours, over the image at its bottom left; `up` moves it
/// over a density map legend, and `status_up` clears the bottom-left status
/// pill ("Saving…", "Saved", etc.). From afar the colours are averages, with
/// their own bright end: `afar`.
pub fn legend(
    painter: &egui::Painter,
    by: &ColorBy,
    afar: &[f32],
    canvas: Rect,
    up: bool,
    status_up: bool,
) {
    let mut y = if up { -154.0 } else { -102.0 };
    if status_up {
        y -= 38.0;
    }
    let o = canvas.left_bottom() + Vec2::new(12.0, y);
    if !by.with.is_empty() {
        return legend_together(painter, by, afar, o + Vec2::new(0.0, 46.0));
    }
    if !by.groups.is_empty() {
        let rows = by.groups.iter().enumerate();
        let rows = rows.map(|(g, (name, c))| (format!("{}  {name}", g + 1), *c));
        return key(
            painter,
            "Neighbourhood group: around its cells",
            rows,
            o + Vec2::new(0.0, 46.0),
        );
    }
    let afar = afar.first().copied();
    let [min, max] = match afar {
        Some(top) => ["0".to_owned(), or_more(top)],
        None => ends(by.min, by.max),
    };
    color_bar(painter, o, &title(by, afar.is_some()), [&min, &max]);
}

/// Each gene's colour and the count that has it in full, above `bottom`.
fn legend_together(painter: &egui::Painter, by: &ColorBy, afar: &[f32], bottom: egui::Pos2) {
    let what = if afar.is_empty() {
        "Transcripts per cell for full colour"
    } else {
        "Average per cell for full colour"
    };
    let rows = by.together().enumerate().map(|(k, (column, max, color))| {
        let top = full(afar.get(k).copied().unwrap_or(max));
        let color = GENE_COLORS[color % GENE_COLORS.len()];
        (format!("{}  {top}", short(column)), color)
    });
    key(painter, what, rows, bottom);
}

/// A list of colours and what they stand for, above `bottom`.
fn key(
    painter: &egui::Painter,
    what: &str,
    rows: impl Iterator<Item = (String, [u8; 3])>,
    bottom: egui::Pos2,
) {
    use crate::theme::tokens;
    let font = egui::FontId::proportional(11.0);
    let text = |t: String, c| painter.layout_no_wrap(t, font.clone(), c);
    let title = text(what.to_owned(), tokens::TEXT_SECONDARY);
    let rows: Vec<_> = rows.map(|(t, c)| (text(t, tokens::TEXT), c)).collect();
    let width = rows
        .iter()
        .map(|r| r.0.size().x + 14.0)
        .fold(title.size().x, f32::max);
    let size = Vec2::new(width + 16.0, 26.0 + 15.0 * rows.len() as f32);
    let o = bottom - Vec2::new(0.0, size.y);
    let bg = Rect::from_min_size(o, size);
    painter.rect_filled(bg, 4.0, tokens::BG_RAISED.gamma_multiply(0.9));
    painter.galley(o + Vec2::new(8.0, 5.0), title, tokens::TEXT_SECONDARY);
    for (k, (row, [r, g, b])) in rows.into_iter().enumerate() {
        let at = o + Vec2::new(8.0, 21.0 + 15.0 * k as f32);
        let color = egui::Color32::from_rgb(r, g, b);
        painter.circle_filled(at + Vec2::new(4.0, 6.5), 4.0, color);
        painter.galley(at + Vec2::new(14.0, 0.0), row, tokens::TEXT);
    }
}

/// The count or average that has a gene's full colour.
fn full(v: f32) -> String {
    if v.fract() == 0.0 || v >= 10.0 {
        format!("{v:.0}")
    } else {
        two_digits(v)
    }
}

/// The bright end of an average's scale: "0.53 or more".
fn or_more(top: f32) -> String {
    if top < 10.0 {
        // Two digits are plenty for an average.
        format!("{} or more", two_digits(top))
    } else {
        ends(0.0, top.round())[1].clone()
    }
}

/// The row of a detection card that says what the colours mean, with the
/// menu to choose something else.
pub fn color_row(ui: &mut egui::Ui, c: &Coloring, run: &mut Vec<Edit>) {
    if c.genes.is_none() && c.columns.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Colour by").small().weak());
        let now = c.by.as_ref().map_or("Class", |b| short(&b.column));
        let label = crate::icons::with_caret(ui, now);
        let config = egui::containers::menu::MenuConfig::new()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        egui::containers::menu::MenuButton::new(label)
            .config(config)
            .ui(ui, |ui| menu(ui, c, run))
            .0
            .accessible_name(format!("Colour by {now}"))
            .on_hover_text("What the colours of the cells show");
    });
    if let Some(g) = &c.genes {
        sets_row(ui, c, g, run);
    }
    let Some(by) = &c.by else { return };
    if !by.with.is_empty() {
        return gene_rows(ui, by, c.brightfield, run);
    }
    if !by.groups.is_empty() {
        for (g, (name, [r, g2, b])) in by.groups.iter().enumerate() {
            ui.horizontal(|ui| {
                let (at, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                let color = egui::Color32::from_rgb(*r, *g2, *b);
                ui.painter().circle_filled(at.center(), 5.0, color);
                ui.add(egui::Label::new(format!("{}  {name}", g + 1)).truncate());
            });
        }
        let what = "What is most common around the cells of each group. Grey: in none.";
        ui.label(egui::RichText::new(what).small().weak());
        return;
    }
    let width = ui.available_width().min(180.0);
    let (bar, _) = ui.allocate_exact_size(Vec2::new(width, 8.0), Sense::hover());
    ui.painter().add(ramp(bar));
    let [min, max] = ends(by.min, by.max);
    ui.allocate_ui(Vec2::new(width, 14.0), |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(min).small().weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(max).small().weak());
            });
        });
    });
    let whole_transcriptome = c
        .genes
        .as_ref()
        .is_some_and(|g| g.features().iter().filter(|f| f.is_gene()).count() >= 5_000);
    let what = match (is_counts(&by.column), c.brightfield, whole_transcriptome) {
        (true, true, true) => {
            "Transcripts per cell; from afar, their average. Most genes are zero in most cells. Outline only: 0. Grey: not counted."
        }
        (true, true, false) => {
            "Transcripts per cell; from afar, their average. Outline only: 0. Grey: not counted."
        }
        (true, false, true) => {
            "Transcripts per cell; from afar, their average. Most genes are zero in most cells. Grey: not counted."
        }
        (true, false, false) => {
            "Transcripts per cell; from afar, their average. Grey: not counted."
        }
        (false, _, _) => "Grey: no value.",
    };
    ui.label(egui::RichText::new(what).small().weak());
}

/// A line for each gene shown at once: its colour, the count that has it in
/// full, and a button to take it away.
fn gene_rows(ui: &mut egui::Ui, by: &ColorBy, brightfield: bool, run: &mut Vec<Edit>) {
    for (column, max, color) in by.together() {
        ui.horizontal(|ui| {
            let (at, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
            let [r, g, b] = GENE_COLORS[color % GENE_COLORS.len()];
            let color = egui::Color32::from_rgb(r, g, b);
            ui.painter().circle_filled(at.center(), 5.0, color);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tip = format!("Take away {}", short(column));
                let x = crate::icons::icon(crate::icons::CLOSE).size(12.0);
                let x = ui.add(egui::Button::new(x).frame(false));
                if x.on_hover_text(&tip).accessible_name(tip).clicked() {
                    let left = by.together().map(|g| g.0).filter(|c| *c != column);
                    run.push(show_together(left));
                }
                ui.weak(format!("full at {}", full(max)));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(short(column)).truncate());
                });
            });
        });
    }
    let what = if brightfield {
        "Transcripts per cell for the full colour. A cell with several genes mixes their colours. Outline only: 0. Grey: not counted."
    } else {
        "Transcripts per cell for the full colour. A cell with several genes mixes their colours. Grey: not counted."
    };
    ui.label(egui::RichText::new(what).small().weak());
}

/// The button that lists the gene sets for this run, and what the one that is
/// shown stands for.
fn sets_row(ui: &mut egui::Ui, c: &Coloring, genes: &Genes, run: &mut Vec<Edit>) {
    let of = c.run.as_ref().map(|(d, s)| (d.as_str(), s.as_str()));
    let columns = c.by.iter().flat_map(ColorBy::together).map(|g| g.0);
    let shown = gene_sets::shown(genes, of, columns);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Gene sets").small().weak());
        let now = shown.as_ref().map_or("Choose…", |o| o.set.name.as_str());
        let label = crate::icons::with_caret(ui, now);
        let config = egui::containers::menu::MenuConfig::new()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        egui::containers::menu::MenuButton::new(label)
            .config(config)
            .ui(ui, |ui| sets_menu(ui, genes, of, shown.as_ref(), run))
            .0
            .accessible_name(format!("Gene sets: {now}"))
            .on_hover_text("Genes to see together, from published studies");
    });
    let Some(o) = shown else { return };
    ui.label(egui::RichText::new(format!("{}.", o.set.about)).small());
    let found = format!("{}.", o.found(genes));
    ui.label(egui::RichText::new(found).small().weak());
    if let Some(lacks) = o.lacks() {
        ui.label(egui::RichText::new(format!("{lacks}.")).small().weak());
    }
    ui.hyperlink_to(egui::RichText::new(o.source()).small(), &o.study.url)
        .on_hover_text("Open the paper that the set is from");
}

fn sets_menu(
    ui: &mut egui::Ui,
    genes: &Genes,
    of: Option<(&str, &str)>,
    shown: Option<&Offer>,
    run: &mut Vec<Edit>,
) {
    ui.set_min_width(260.0);
    let id = egui::Id::unique("gene-sets");
    let hint = "Find a set by gene, name or cancer";
    let (mut find, field) = find_field(ui, id, hint);
    let offers = gene_sets::offers(genes, of, &find);
    if offers.is_empty() {
        ui.weak(if find.trim().is_empty() {
            "No set has enough genes on this panel"
        } else {
            "No set with that has enough genes on this panel"
        });
    }
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .max_height(360.0)
        .show(ui, |ui| {
            let mut above = String::new();
            for o in &offers {
                let heading = o.heading();
                if heading != above {
                    ui.label(egui::RichText::new(&heading).small().weak());
                    above = heading;
                }
                let on = shown.is_some_and(|s| std::ptr::eq(s.set, o.set));
                let r = ui.selectable_label(on, &o.set.name);
                let names: Vec<&str> = o.genes.iter().map(|g| short(&g.0)).collect();
                let lacks = o.lacks().map_or(String::new(), |l| format!("{l}.\n"));
                let tip = format!(
                    "{}\n{}.\n{lacks}{}",
                    names.join(", "),
                    o.set.about,
                    o.source()
                );
                if r.on_hover_text(tip).clicked() {
                    chosen = Some(o);
                }
            }
        });
    if entered(ui, &field) && !find.trim().is_empty() {
        chosen = offers.first();
    }
    if let Some(o) = chosen {
        run.push(("detections.color-by", show_set(o)));
        find.clear();
        ui.close();
    }
    ui.data_mut(|d| d.insert_temp(id, find));
}

/// What to give `detections.color-by` to show a set. The genes have the same
/// colours each time, whatever was shown before.
fn show_set(o: &Offer) -> Value {
    let columns: Vec<&str> = o.genes.iter().map(|g| g.0.as_str()).collect();
    let colors: Vec<usize> = o.genes.iter().map(|g| g.1).collect();
    json!({ "by": columns[0], "with": columns[1..], "colors": colors })
}

fn hex(color: usize) -> String {
    let [r, g, b] = GENE_COLORS[color % GENE_COLORS.len()];
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The gene sets for the open run.
fn sets(v: &mut dyn Viewer, args: &Value) -> CommandResult {
    let d = v.detections().ok_or("no slide open")?;
    let genes = d.genes().cloned();
    let genes = genes.ok_or("the cells on this slide have no gene counts")?;
    let by = d.colored_by().map(|b| b.0.clone());
    let run = v.catalog_run();
    let of = run.as_ref().map(|(d, s)| (d.as_str(), s.as_str()));
    let columns = by.iter().flat_map(ColorBy::together).map(|g| g.0);
    let shown = gene_sets::shown(&genes, of, columns);
    let one = |o: &Offer| {
        let names = o.genes.iter();
        let names = names.map(|(c, k)| json!({ "gene": short(c), "color": hex(*k) }));
        json!({
            "name": o.set.name,
            "about": o.set.about,
            "genes": names.collect::<Vec<_>>(),
            "missing": o.missing,
            "lacks": o.lacks(),
            "from": o.from,
            "heading": o.heading(),
            "source": o.source(),
            "paper": o.study.paper,
            "url": o.study.url,
            "tissue": o.study.tissue,
            "show": show_set(o),
        })
    };
    let search = args["search"].as_str().unwrap_or_default();
    let offers = gene_sets::offers(&genes, of, search);
    Ok(json!({
        "dataset": of.map(|o| o.0),
        "run": of.map(|o| o.1),
        "sets": offers.iter().map(one).collect::<Vec<_>>(),
        "shown": shown.as_ref().map(|o| {
            let mut shown = one(o);
            shown["found"] = json!(o.found(&genes));
            shown
        }),
    }))
}

/// The command that shows these genes, the first of them alone if it is.
fn show_together<'a>(columns: impl Iterator<Item = &'a str>) -> Edit {
    let mut all = columns;
    let by = all.next().unwrap_or("class");
    let with: Vec<&str> = all.collect();
    ("detections.color-by", json!({ "by": by, "with": with }))
}

fn menu(ui: &mut egui::Ui, c: &Coloring, run: &mut Vec<Edit>) {
    ui.set_min_width(200.0);
    let id = egui::Id::unique("color-cells-by");
    let hint = if c.genes.is_some() {
        "Find a gene or measurement"
    } else {
        "Find a measurement"
    };
    let (mut find, field) = find_field(ui, id, hint);
    let mut chosen: Option<String> = None;
    let mut first: Option<String> = None;
    let part = find.trim().to_lowercase();
    if part.is_empty() && ui.selectable_label(c.by.is_none(), "Class").clicked() {
        chosen = Some("class".into());
    }
    let shown: Vec<&str> = c.by.as_ref().map_or_else(Vec::new, |b| {
        std::iter::once(b.column.as_str())
            .chain(b.with.iter().map(|g| g.column.as_str()))
            .collect()
    });
    let is = |column: &str| shown.contains(&column);
    // A second gene can join the first.
    let gene = shown.first().is_some_and(|c| is_counts(c));
    let joins = gene && c.genes.is_some() && shown.len() < MOST_TOGETHER;
    let mut joining = None;
    if let Some(g) = &c.genes {
        let found = g.search(&part, false, LISTED);
        let heading = match (part.is_empty(), found.is_empty()) {
            (true, _) => "Most found genes",
            (_, true) => "No gene of this panel has that in its name",
            _ => "Genes",
        };
        ui.label(egui::RichText::new(heading).small().weak());
        for f in found {
            let column = g.column(f);
            let one = &g.features()[f];
            let r = ui
                .horizontal(|ui| {
                    let r = ui.selectable_label(is(&column), short(&column));
                    if joins && !is(&column) {
                        let tip = format!("Show {} too, in a colour of its own", short(&column));
                        let plus = ui.small_button("+").on_hover_text(&tip);
                        if plus.accessible_name(tip).clicked() {
                            joining = Some(column.clone());
                        }
                    }
                    r
                })
                .inner;
            let tip = format!(
                "{}: in {} of {} cells",
                one.id,
                crate::annotate::thousands(one.cells as usize),
                crate::annotate::thousands(g.len())
            );
            first.get_or_insert_with(|| column.clone());
            if r.on_hover_text(tip).clicked() {
                chosen = Some(column);
            }
        }
    }
    let other = |n: &&String| c.genes.is_none() || !is_counts(n);
    let fits = |n: &&String| n.to_lowercase().contains(&part);
    let columns: Vec<&String> = c.columns.iter().filter(other).filter(fits).collect();
    if !columns.is_empty() {
        ui.label(egui::RichText::new("Measurements").small().weak());
    }
    for n in columns.iter().take(LISTED) {
        first.get_or_insert_with(|| (*n).clone());
        if ui.selectable_label(is(n), *n).clicked() {
            chosen = Some((*n).clone());
        }
    }
    if columns.len() > LISTED {
        let more = columns.len() - LISTED;
        ui.weak(format!("{more} more: type a part of the name"));
    }
    if entered(ui, &field) && !part.is_empty() {
        chosen = first;
    }
    if let Some(more) = joining {
        run.push(show_together(shown.iter().copied().chain([more.as_str()])));
    } else if let Some(by) = chosen {
        run.push(("detections.color-by", json!({ "by": by })));
        find.clear();
        ui.close();
    }
    ui.data_mut(|d| d.insert_temp(id, find));
}

/// What `by` names: a measurement's column, or a gene of the counts, which
/// becomes one.
fn column_of(v: &mut dyn Viewer, by: &str) -> Result<String, String> {
    let d = v.detections_mut().ok_or("no slide open")?;
    if d.column_index(by).is_some() {
        return Ok(by.to_owned());
    }
    let genes = d.genes().cloned();
    if let Some(g) = &genes {
        let named = (0..g.features().len()).find(|&f| g.column(f) == by);
        if let Some(f) = named.or_else(|| g.find(by)) {
            if !g.listed_only() || d.column_index(&g.column(f)).is_some() {
                return d.show_gene(f);
            }
            let counts = v.gene_counts(f)?;
            let d = v.detections_mut().ok_or("no slide open")?;
            return d.show_gene_from(f, &counts);
        }
    }
    let same = |c: &&String| c.eq_ignore_ascii_case(by);
    if let Some(c) = d.columns().iter().find(same) {
        return Ok(c.clone());
    }
    let mut like: Vec<String> = Vec::new();
    if let Some(g) = &genes {
        let found = g.search(by, true, 5);
        like.extend(found.iter().map(|&f| g.features()[f].name.clone()));
    }
    let has = |c: &&String| c.to_lowercase().contains(&by.to_lowercase());
    like.extend(d.columns().iter().filter(has).take(5).cloned());
    Err(match (like.is_empty(), genes.is_some()) {
        (false, _) => format!(
            "no gene or measurement is called {by:?}. Did you mean {}?",
            like.join(", ")
        ),
        (true, true) => format!(
            "no gene or measurement is called {by:?} (genes.list has the genes of this panel)"
        ),
        (true, false) => {
            format!("no measurement is called {by:?}, and these cells have no gene counts")
        }
    })
}

fn color_by(v: &mut dyn Viewer, args: &Value) -> CommandResult {
    let by = args["by"].as_str().ok_or("by is required")?;
    let number = |k: &str| args[k].as_f64().map(|n| n as f32);
    let d = v.detections_mut().ok_or("no slide open")?;
    if d.is_empty() {
        return Err("there are no cells on this slide".into());
    }
    if by.eq_ignore_ascii_case("class") {
        d.color_by(None, None, None)?;
        return Ok(json!({ "by": "class" }));
    }
    let column = column_of(v, by)?;
    let colors = args["colors"].as_array().map(|c| {
        let one = |c: &Value| c.as_u64().map_or(usize::MAX, |c| c as usize);
        c.iter().map(one).collect::<Vec<usize>>()
    });
    let mut all = vec![column.clone()];
    for more in args["with"].as_array().into_iter().flatten() {
        let more = more.as_str().ok_or("with is a list of genes")?;
        let more = column_of(v, more)?;
        if !all.contains(&more) {
            all.push(more);
        }
    }
    if all.len() > 1 {
        let d = v.detections_mut().ok_or("no slide open")?;
        d.color_by_genes(&all, colors.as_deref())?;
        let (by, _) = d.colored_by().ok_or("the measurement is gone")?;
        let genes: Vec<Value> = by
            .together()
            .map(
                |(c, max, k)| json!({ "gene": short(c), "color": hex(k), "full_colour_from": max }),
            )
            .collect();
        let reply = json!({ "by": by.column, "genes": genes, "cells": d.len() });
        v.set_layer_visible(Layer::Detections, true);
        v.set_layer_visible(Layer::DetectionFill, true);
        return Ok(reply);
    }
    let d = v.detections_mut().ok_or("no slide open")?;
    d.color_by(Some(&column), number("min"), number("max"))?;
    let (scale, c) = d.colored_by().ok_or("the measurement is gone")?;
    let values = || {
        (0..d.len())
            .map(|i| d.value(i, c))
            .filter(|v| v.is_finite())
    };
    let mut reply = json!({
        "by": scale.column, "min": scale.min, "max": scale.max,
        "cells": d.len(), "cells_with_a_value": values().count(),
    });
    if is_counts(&column) {
        reply["cells_with_any"] = json!(values().filter(|v| *v > 0.0).count());
        reply["transcripts"] = json!(values().map(f64::from).sum::<f64>());
    }
    // Colours that nobody sees would look like a failure.
    v.set_layer_visible(Layer::Detections, true);
    v.set_layer_visible(Layer::DetectionFill, true);
    Ok(reply)
}

fn list(v: &mut dyn Viewer, args: &Value) -> CommandResult {
    let d = v.detections().ok_or("no slide open")?;
    let g = d
        .genes()
        .ok_or("the cells on this slide have no gene counts")?;
    let limit = args["limit"].as_u64().unwrap_or(50).min(10_000) as usize;
    let part = args["search"].as_str().unwrap_or_default();
    let found = g.search(part, args["controls"] == true, limit);
    let genes = g.features().iter().filter(|f| f.is_gene()).count();
    Ok(json!({
        "genes": genes,
        "controls": g.features().len() - genes,
        "cells": g.len(),
        "found": found.iter().map(|&f| &g.features()[f]).collect::<Vec<_>>(),
    }))
}

pub struct GeneCommands;

impl Extension for GeneCommands {
    fn name(&self) -> &'static str {
        "genes"
    }

    fn register(&self, r: &mut Registry) {
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "file.open-xenium",
                "Open Xenium run…",
                Menu::File,
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "The run's output folder, with experiment.xenium in it. Without it, a folder dialog opens."},
                    "again": {"type": "boolean", "description": "Read the cells again, in place of those on the slide"}
                }}),
                |v, args| v.open_xenium(args),
            )
            .describe("Open the output folder of a Xenium run (10x Genomics): its image with a channel for each stain, and on it the cells that the Xenium software outlined, each with its counts of transcripts of every gene. The cells are read in the background (analysis.status); Undo takes them off. Then detections.color-by colours them by a gene."),
        );
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "file.open-visium-hd",
                "Open Visium HD run…",
                Menu::File,
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "The Space Ranger 4+ run folder (containing outs/segmented_outputs/ or segmented_outputs/). Without it, a folder dialog opens."},
                    "image": {"type": "string", "description": "The matching full-size H&E slide image, when it is not uniquely placed beside outs/"},
                    "again": {"type": "boolean", "description": "Read the cells again, in place of those on the slide"}
                }}),
                |v, args| v.open_visium_hd(args),
            )
            .describe("Open a Space Ranger 4+ Visium HD run (10x Genomics): its full-size H&E image, and on it the cells that Space Ranger outlined, each with its counts of transcripts of every gene. Outlines without a matrix row stay as no counts, never zero. The cells are read in the background (analysis.status); Undo takes them off. Then detections.color-by colours them by a gene."),
        );
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "genes.transcripts",
                "Show transcripts",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "genes": {"type": "array", "maxItems": POINT_COLORS.len(), "items": {"type": "string"}, "description": "Symbols or accessions of the genes to show, in place of those shown now; [] shows none"},
                    "hidden": {"type": "array", "items": {"type": "string"}, "description": "Which of the shown genes to hide for now; [] hides none"}
                }}),
                |v, args| v.transcripts(args),
            )
            .needs_slide()
            .hidden()
            .describe("Show each transcript of up to 8 genes as a point where it was found, on the image of a Xenium run that has its cells on it, in a colour and shape for each gene. They are read in the background: call it again without arguments for the state, the colours, how many transcripts there are and how many of them are in a cell. Transcripts below quality 20 are left out, as they are from the counts of the cells. The points are not kept with the project."),
        );
        r.add(
            Command::with_args(
                "genes.list",
                "List genes",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "search": {"type": "string", "description": "A part of the symbol or accession, such as CD3 or ENSG00000119888"},
                    "controls": {"type": "boolean", "description": "List the control probes and codewords too"},
                    "limit": {"type": "integer", "minimum": 1, "description": "How many at most (default 50)"}
                }}),
                |v, args| list(v, args),
            )
            .needs_slide()
            .hidden()
            .read_only()
            .describe("The genes counted in the slide's cells, most found first: symbol, accession, how many cells have at least one transcript and how many transcripts there are."),
        );
        r.add(
            Command::with_args(
                "genes.sets",
                "List gene sets",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "search": {"type": "string", "description": "A gene's symbol, or a part of a set's name, of a cancer such as glioblastoma, or of a paper's authors. It finds the sets of all studies. Without it: the sets for this run"}
                }}),
                |v, args| sets(v, args),
            )
            .needs_slide()
            .hidden()
            .read_only()
            .describe("Sets of 2 to 5 genes to see together on this spatial run, each from a published paper: those of the run's own paper first (from: paper), then of other studies of the same cancer (same-cancer), then ones that fit any tissue (anywhere). Each says what its genes stand for, where that comes from, and which genes this panel lacks. Give a set's show to detections.color-by to colour the cells by it. shown is the set that the cells have now. The genes are markers that authors used; a cell with one is not proof of its type."),
        );
        r.add(
            Command::with_args(
                "detections.color-by",
                "Colour cells by",
                Menu::Analyze,
                json!({"type": "object", "required": ["by"], "properties": {
                    "by": {"type": "string", "description": "A gene's symbol or accession, a measurement's column name, or \"class\" for the class colours again"},
                    "with": {"type": "array", "maxItems": MOST_TOGETHER - 1, "items": {"type": "string"}, "description": "More genes to show on the same cells at once, each in a colour of its own (up to 4 more). The reply says which colour is which"},
                    "colors": {"type": "array", "maxItems": MOST_TOGETHER, "items": {"type": "integer", "minimum": 0, "maximum": MOST_TOGETHER - 1}, "description": "With several genes: the colour of by and of each one in with, as 0 pink, 1 yellow, 2 blue, 3 green, 4 orange. Without it, genes shown already keep theirs"},
                    "min": {"type": "number", "description": "The value at the dark end of the scale (default: 0 for a gene, else the 0.5th percentile)"},
                    "max": {"type": "number", "description": "The value at the bright end (default: the 99.5th percentile)"}
                }}),
                |v, args| color_by(v, args),
            )
            .needs_slide()
            .hidden()
            .describe("Colour the cells by a gene's transcript count or any other measurement, from dark (little) to bright (much), instead of by class. A gene becomes a measurement column, so plots, gates and exports have it too. Counts are as the instrument gave them, not normalised. The colours are kept with the project; Undo brings the old ones back."),
        );
    }
}

/// Cells read in the background from a Xenium or Visium HD run folder.
#[cfg(not(target_arch = "wasm32"))]
pub enum SpatialCells {
    Xenium(patina_analysis::xenium::Cells),
    VisiumHd(patina_analysis::visium_hd::Cells),
}

#[cfg(not(target_arch = "wasm32"))]
impl SpatialCells {
    pub fn without_outline(&self) -> usize {
        match self {
            SpatialCells::Xenium(c) => c.without_outline,
            SpatialCells::VisiumHd(c) => c.without_outline,
        }
    }

    pub fn uncounted_outlines(&self) -> usize {
        match self {
            SpatialCells::Xenium(_) => 0,
            SpatialCells::VisiumHd(c) => c.uncounted_outlines,
        }
    }

    pub fn add_to(self, dets: &mut patina_core::Detections, time: &str) -> usize {
        match self {
            SpatialCells::Xenium(c) => c.add_to(dets, time),
            SpatialCells::VisiumHd(c) => c.add_to(dets, time),
        }
    }

    pub fn attach_genes_to(self, dets: &mut patina_core::Detections) -> Result<usize, String> {
        match self {
            SpatialCells::Xenium(c) => c.attach_genes_to(dets),
            SpatialCells::VisiumHd(c) => c.attach_genes_to(dets),
        }
    }
}

/// The folder of a Xenium or Visium HD run that is being read.
#[cfg(not(target_arch = "wasm32"))]
pub struct Reading {
    pub task: &'static str,
    pub label: &'static str,
    pub source: Arc<dyn patina_core::TileSource>,
    pub started: std::time::Instant,
    /// When true, the slide already has this run's cells without their gene
    /// counts, so only the gene counts are attached (leaving classes and
    /// added measurements untouched).
    pub restore_genes_only: bool,
    pub job: crate::loader::Job<Result<SpatialCells, String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by(column: &str) -> ColorBy {
        let column = column.to_owned();
        ColorBy {
            column,
            min: 0.0,
            max: 7.0,
            color: 0,
            with: Vec::new(),
            groups: Vec::new(),
        }
    }

    #[test]
    fn a_cell_has_the_colour_of_the_gene_it_has_most_of() {
        let look = |a: f32, b: f32| together([(a, 0), (b, 2)].into_iter());
        assert_eq!(look(1.0, 0.0).0, GENE_COLORS[0]);
        assert_eq!(look(0.0, 1.0).0, GENE_COLORS[2]);
        assert_eq!(look(0.0, 0.0), (NONE_OF_THEM.map(|c| c as u8), 0.0));
        // As much of both: halfway between the two.
        assert_eq!(look(1.0, 1.0).0, [157, 131, 209]);
        // Few transcripts are darker than many.
        assert!(look(0.2, 0.0).0[0] < look(0.8, 0.0).0[0]);
    }

    #[test]
    fn the_key_says_what_is_counted() {
        assert_eq!(
            title(&by("Gene: EPCAM"), false),
            "Gene: EPCAM (transcripts per cell)"
        );
        assert_eq!(title(&by("Nucleus: CD8 mean"), true), "Nucleus: CD8 mean");
        let [_, top] = ends(0.0, by("Gene: EPCAM").max);
        assert_eq!(top, "7 or more");
        assert_eq!([0.1134, 0.8, 2.37].map(two_digits), ["0.11", "0.8", "2.4"]);
    }
}
