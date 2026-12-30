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
/// within the view and off `notice`, which is written over the picture too.
/// With names in both places it goes without: the list beside the scan has
/// it. The first ones choose first. Returns where they were written.
pub fn paint(painter: &Painter, names: impl IntoIterator<Item = Name>, notice: Rect) -> Vec<Rect> {
    let clip = painter.clip_rect().shrink(4.0);
    let mut taken: Vec<Rect> = Vec::new();
    for n in names {
        let g = painter.layout_no_wrap(n.text, egui::FontId::proportional(13.0), n.color);
        let size = g.size() + Vec2::new(10.0, 4.0);
        let Some(r) = place(clip, n.of, size, &taken, notice) else {
            continue;
        };
        painter.rect_filled(r, 4.0, Color32::from_black_alpha(170));
        painter.galley(r.min + Vec2::new(5.0, 2.0), g, n.color);
        taken.push(r);
    }
    taken
}

/// Where a name of `size` goes: above the outline `of`, below it, or, where
/// the notice is in the way, just over or under that.
fn place(clip: Rect, of: Rect, size: Vec2, taken: &[Rect], notice: Rect) -> Option<Rect> {
    let x = (of.center().x - size.x / 2.0).clamp(clip.min.x, (clip.max.x - size.x).max(clip.min.x));
    let at = |y: f32| {
        let y = y.clamp(clip.min.y, (clip.max.y - size.y).max(clip.min.y));
        Rect::from_min_size(Pos2::new(x, y), size)
    };
    let usual = [at(of.min.y - size.y - 4.0), at(of.max.y + 4.0)];
    let mut places = usual.to_vec();
    if usual.iter().any(|r| r.intersects(notice)) {
        places.extend([at(notice.min.y - size.y - 4.0), at(notice.max.y + 4.0)]);
    }
    let free = |r: &Rect| !r.intersects(notice) && !taken.iter().any(|t| t.intersects(*r));
    places.into_iter().find(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Rect = Rect {
        min: Pos2::new(0.0, 0.0),
        max: Pos2::new(840.0, 390.0),
    };
    const SIZE: Vec2 = Vec2::new(120.0, 20.0);

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
    }

    /// On a phone held sideways (#969): the outline is as tall as the view,
    /// and its name was pushed onto the notice at the foot of it.
    #[test]
    fn a_name_keeps_off_the_notice() {
        let notice = rect(320.0, 290.0, 520.0, 308.0);
        let of = rect(300.0, 60.0, 540.0, 288.0);
        let above = place(VIEW, of, SIZE, &[], notice).unwrap();
        assert!(above.max.y <= of.min.y, "above it, as ever: {above:?}");
        // Another name is there already.
        let r = place(VIEW, of, SIZE, &[above], notice).expect("it still has a place");
        assert!(!r.intersects(notice) && !r.intersects(above), "{r:?}");
        // Under the notice at the top of a narrow view, too.
        let top = rect(320.0, 40.0, 520.0, 58.0);
        let r = place(VIEW, rect(300.0, 66.0, 540.0, 380.0), SIZE, &[], top).unwrap();
        assert!(!r.intersects(top), "{r:?}");
    }

    #[test]
    fn a_name_without_the_notice_in_its_way_goes_where_it_did() {
        let of = rect(100.0, 100.0, 200.0, 200.0);
        let notice = rect(320.0, 290.0, 520.0, 308.0);
        let above = place(VIEW, of, SIZE, &[], notice).unwrap();
        assert_eq!(above.max.y, 96.0);
        let below = place(VIEW, of, SIZE, &[above], notice).unwrap();
        assert_eq!(below.min.y, 204.0);
        assert_eq!(place(VIEW, of, SIZE, &[above, below], notice), None);
    }
}
