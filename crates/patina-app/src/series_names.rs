//! The names beside the outlines on a scan. All are placed together, over
//! every line, so that none covers another.

use egui::{Color32, Painter, Pos2, Rect, Vec2};

/// A name wanted beside an outline.
pub struct Name {
    /// Where the outline is on screen.
    pub of: Rect,
    pub text: String,
    pub color: Color32,
}

/// Write each name above its outline, or below it if another name is there,
/// within the view. With names in both places it goes without: the list
/// beside the scan has it. The first ones choose first.
pub fn paint(painter: &Painter, names: impl IntoIterator<Item = Name>) {
    let clip = painter.clip_rect().shrink(4.0);
    let mut taken: Vec<Rect> = Vec::new();
    for n in names {
        let g = painter.layout_no_wrap(n.text, egui::FontId::proportional(13.0), n.color);
        let size = g.size() + Vec2::new(10.0, 4.0);
        let x = (n.of.center().x - size.x / 2.0)
            .clamp(clip.min.x, (clip.max.x - size.x).max(clip.min.x));
        let at = |y: f32| {
            let y = y.clamp(clip.min.y, (clip.max.y - size.y).max(clip.min.y));
            Rect::from_min_size(Pos2::new(x, y), size)
        };
        let places = [at(n.of.min.y - size.y - 4.0), at(n.of.max.y + 4.0)];
        let free = |r: &Rect| !taken.iter().any(|t| t.intersects(*r));
        let Some(r) = places.into_iter().find(free) else {
            continue;
        };
        painter.rect_filled(r, 4.0, Color32::from_black_alpha(170));
        painter.galley(r.min + Vec2::new(5.0, 2.0), g, n.color);
        taken.push(r);
    }
}
