//! Hiding the background of a slide that slide QC has read (View > Hide
//! background): everything outside its `Tissue` outlines is covered in white
//! on brightfield and black on fluorescence. When asked, what QC flagged is
//! covered too, in grey, so it can't pass for empty glass. Only the drawing
//! changes.
//! The blackout that takes patient details out of a copy is
//! `patina_phi::deid`.

use egui::{Color32, Pos2, Rect};
use patina_api::BackgroundFill;
use patina_core::annotation::{Annotation, Annotations};

/// The classes `patina_phi::qc` gives its outlines (not built for the web).
const TISSUE_CLASS: &str = "Tissue";
pub const IGNORED_CLASS: &str = "Ignored";

/// Longest side of the mask, in pixels: finer than the overview the tissue
/// is outlined on, and small enough for every graphics card.
const MASK_MAX: f64 = 2048.0;

/// Over flagged areas: unlike glass, unlike no signal, and no stain is grey.
const FLAGGED: Color32 = Color32::from_gray(128);

/// The fills people switched to, for brightfield and for fluorescence.
#[derive(Debug, Default, Clone, Copy)]
pub struct Fills {
    brightfield: Option<BackgroundFill>,
    fluorescence: Option<BackgroundFill>,
}

impl Fills {
    pub fn of(self, brightfield: bool) -> BackgroundFill {
        if brightfield {
            self.brightfield.unwrap_or(BackgroundFill::White)
        } else {
            self.fluorescence.unwrap_or(BackgroundFill::Black)
        }
    }

    pub fn set(&mut self, brightfield: bool, fill: BackgroundFill) {
        if brightfield {
            self.brightfield = Some(fill);
        } else {
            self.fluorescence = Some(fill);
        }
    }
}

/// What a mask pixel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Background,
    Tissue,
    Flagged,
}

/// The mask of the slide on the canvas, kept until its outlines change.
#[derive(Default)]
pub struct Blackout {
    /// Generation of the annotations, the fill, and whether flagged areas
    /// are in it.
    made: Option<(u64, BackgroundFill, bool)>,
    texture: Option<egui::TextureHandle>,
}

/// Whether slide QC outlined `a`.
pub fn from_qc(a: &Annotation) -> bool {
    a.extra.get("qc").and_then(serde_json::Value::as_bool) == Some(true)
}

/// Whether `a` is tissue that slide QC outlined.
pub fn qc_tissue(a: &Annotation) -> bool {
    from_qc(a) && a.class.as_deref() == Some(TISSUE_CLASS)
}

/// Whether slide QC has outlined tissue here, so there is a background.
pub fn ready(set: &Annotations) -> bool {
    set.all().iter().any(qc_tissue)
}

/// Set the mask pixels whose centres lie in `a` to `value`.
fn stamp(mask: &mut [Part], width: usize, scale: f64, a: &Annotation, value: Part) {
    let Some(area) = a.shape.to_multi_polygon() else {
        return;
    };
    let height = mask.len() / width.max(1);
    for p in &area.0 {
        // The crossings of each mask row with the outline and its holes.
        let mut rows: Vec<Vec<f64>> = vec![Vec::new(); height];
        for ring in std::iter::once(p.exterior()).chain(p.interiors()) {
            for l in ring.lines() {
                let (a, b) = if l.start.y <= l.end.y {
                    (l.start, l.end)
                } else {
                    (l.end, l.start)
                };
                let row = |y: f64| (y * scale - 0.5).ceil().clamp(0.0, height as f64) as usize;
                for (y, row) in rows.iter_mut().enumerate().take(row(b.y)).skip(row(a.y)) {
                    let at = (y as f64 + 0.5) / scale;
                    row.push((a.x + (b.x - a.x) * (at - a.y) / (b.y - a.y)) * scale);
                }
            }
        }
        for (y, mut row) in rows.into_iter().enumerate() {
            row.sort_by(f64::total_cmp);
            for s in row.as_chunks::<2>().0 {
                let x = |x: f64| (x - 0.5).ceil().clamp(0.0, width as f64) as usize;
                mask[y * width + x(s[0])..y * width + x(s[1])].fill(value);
            }
        }
    }
}

/// What each part of a slide of `size` level-0 pixels is: one per mask
/// pixel, and the mask's width. Any annotation of class `Tissue` counts, so
/// a person can add tissue that QC missed.
fn parts(set: &Annotations, size: [f64; 2], flagged: bool) -> (Vec<Part>, usize) {
    let scale = (MASK_MAX / size[0].max(size[1])).min(1.0);
    let side = |v: f64| ((v * scale).round() as usize).max(1);
    let (w, h) = (side(size[0]), side(size[1]));
    let mut mask = vec![Part::Background; w * h];
    let is = |a: &Annotation, class: &str| a.class.as_deref() == Some(class);
    for a in set.all().iter().filter(|a| is(a, TISSUE_CLASS)) {
        stamp(&mut mask, w, scale, a, Part::Tissue);
    }
    if flagged {
        for a in set
            .all()
            .iter()
            .filter(|a| from_qc(a) && !is(a, TISSUE_CLASS) && !is(a, IGNORED_CLASS))
        {
            stamp(&mut mask, w, scale, a, Part::Flagged);
        }
    }
    (mask, w)
}

/// Cover the background over the slide's tiles. `slide` is where the whole
/// slide lies on the screen; `look` is the fill, and whether flagged areas
/// are covered too. Does nothing before QC has run.
pub fn paint(
    painter: &egui::Painter,
    b: &mut Blackout,
    set: &Annotations,
    size: [f64; 2],
    slide: Rect,
    look: (BackgroundFill, bool),
) {
    let (fill, flagged) = look;
    let key = (set.generation(), fill, flagged);
    if b.made != Some(key) {
        b.made = Some(key);
        b.texture = ready(set).then(|| {
            let (mask, w) = parts(set, size, flagged);
            let background = match fill {
                BackgroundFill::White => Color32::WHITE,
                BackgroundFill::Black => Color32::BLACK,
            };
            let pixels = mask
                .iter()
                .map(|p| match p {
                    Part::Background => background,
                    Part::Tissue => Color32::TRANSPARENT,
                    Part::Flagged => FLAGGED,
                })
                .collect();
            let image = egui::ColorImage::new([w, mask.len() / w], pixels);
            painter
                .ctx()
                .load_texture("qc-blackout", image, egui::TextureOptions::LINEAR)
        });
    }
    let Some(t) = &b.texture else { return };
    // A point over each edge, where tiles are rounded up to whole pixels; the
    // texture's edge pixels repeat there.
    let over = egui::Vec2::splat(1.0);
    let uv = over / slide.size().max(over);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)).expand2(uv);
    painter.image(t.id(), slide.expand2(over), whole, Color32::WHITE);
}

/// Says that the cover is Patina's and not on the slide, at the top of the
/// canvas; `clear` is the part no panel covers.
pub fn label(painter: &egui::Painter, clear: Rect, flagged: bool) {
    let text = if flagged {
        "Background hidden, flagged areas grey: on screen only"
    } else {
        "Background hidden on screen only"
    };
    let font = egui::FontId::proportional(12.0);
    let galley = painter.layout_no_wrap(text.into(), font, crate::theme::tokens::TEXT);
    let size = galley.size() + egui::vec2(16.0, 8.0);
    // The top, because the scale bar and the zoom buttons are at the foot.
    let at = clear.center_top() + egui::vec2(-size.x / 2.0, 8.0);
    painter.rect_filled(
        Rect::from_min_size(at, size),
        4.0,
        crate::theme::tokens::BG_RAISED.gamma_multiply(0.9),
    );
    painter.galley(at + egui::vec2(8.0, 4.0), galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::annotation::Shape;

    fn add(set: &mut Vec<Annotation>, class: &str, qc: bool, x: f64, w: f64) {
        let mut a = Annotation::new(
            format!("a{}", set.len()),
            Shape::Rectangle {
                x,
                y: 0.0,
                w,
                h: 50.0,
            },
        );
        a.class = Some(class.into());
        if qc {
            a.extra.insert("qc".into(), true.into());
        }
        set.push(a);
    }

    #[test]
    fn only_tissue_stays_and_flagged_areas_go_when_asked() {
        let mut items = Vec::new();
        add(&mut items, "Tissue", false, 80.0, 10.0);
        let mut set = Annotations::new(1);
        set.load(items.clone(), Vec::new());
        assert!(!ready(&set), "a person's own outline is not a QC run");
        add(&mut items, "Tissue", true, 10.0, 40.0);
        add(&mut items, "Ignored", true, 60.0, 5.0);
        add(&mut items, "Fold", true, 20.0, 10.0);
        add(&mut items, "Tumor", false, 95.0, 5.0);
        set.load(items, Vec::new());
        assert!(ready(&set));
        let row = |flagged| {
            let (m, w) = parts(&set, [100.0, 100.0], flagged);
            assert_eq!((w, m.len()), (100, 10_000));
            let below = m[60 * 100..].iter();
            assert!(below.clone().all(|p| *p == Part::Background));
            m[..100].to_vec()
        };
        let mut want = vec![Part::Background; 100];
        want[10..50].fill(Part::Tissue);
        want[80..90].fill(Part::Tissue);
        assert_eq!(row(false), want);
        want[20..30].fill(Part::Flagged);
        assert_eq!(row(true), want);
    }

    #[test]
    fn a_switched_fill_is_kept_for_its_kind_of_slide() {
        let mut f = Fills::default();
        assert_eq!(f.of(true), BackgroundFill::White);
        assert_eq!(f.of(false), BackgroundFill::Black);
        f.set(true, BackgroundFill::Black);
        assert_eq!(f.of(true), BackgroundFill::Black);
        f.set(true, BackgroundFill::White);
        f.set(false, BackgroundFill::White);
        assert_eq!(f.of(true), BackgroundFill::White);
        assert_eq!(f.of(false), BackgroundFill::White);
    }
}
