//! Whether a new prediction layer can be shown on its slide: what is refused
//! before it is saved, and which layers say that they lie outside the slide.
//!
//! Coordinates at the wrong level or in µm are an easy mistake for a model to
//! make, and a layer that can't be seen looks like one that found nothing.

use serde::{Deserialize, Serialize};

use crate::prediction::{PredictionData, PredictionLayer, PredictionTile, ScoredPoint};

/// How much of a layer lies outside its slide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum Outside {
    /// Some of its tiles or points do.
    Partly,
    /// All of them do: nothing can be seen.
    Wholly,
}

/// How far a layer's tiles or points reach, in level-0 pixels. It is kept in
/// the layer's header, so that a list can say what lies outside the slide
/// without reading the layer.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LayerReach {
    /// Of all left and top edges, the least and the greatest.
    pub starts: [[f32; 2]; 2],
    /// Of all right and bottom edges, the least and the greatest.
    pub ends: [[f32; 2]; 2],
}

/// The left, top, right and bottom of each tile or point.
fn boxes(data: &PredictionData) -> Box<dyn Iterator<Item = [f32; 4]> + '_> {
    match data {
        PredictionData::Map(m) => {
            Box::new(m.tiles.iter().map(|t| [t.x, t.y, t.x + t.w, t.y + t.h]))
        }
        PredictionData::Points(p) => Box::new(p.points.iter().map(|p| [p.x, p.y, p.x, p.y])),
        // Cells come from the slide itself.
        PredictionData::Cells(_) => Box::new(std::iter::empty()),
    }
}

/// Whether a box shares nothing with a slide of `size`. A tile that only
/// sticks out over the edge is as it should be.
fn is_outside(b: [f32; 4], point: bool, size: [f64; 2]) -> bool {
    let [x0, y0, x1, y1] = b.map(f64::from);
    let before = |end: f64| if point { end < 0.0 } else { end <= 0.0 };
    let after = |start: f64, side: f64| if point { start > side } else { start >= side };
    before(x1) || before(y1) || after(x0, size[0]) || after(y0, size[1])
}

impl LayerReach {
    pub fn of(data: &PredictionData) -> Option<LayerReach> {
        let mut all = boxes(data);
        let [x0, y0, x1, y1] = all.next()?;
        let mut r = LayerReach {
            starts: [[x0, y0]; 2],
            ends: [[x1, y1]; 2],
        };
        for [x0, y0, x1, y1] in all {
            for (span, at) in [(&mut r.starts, [x0, y0]), (&mut r.ends, [x1, y1])] {
                for k in 0..2 {
                    span[0][k] = span[0][k].min(at[k]);
                    span[1][k] = span[1][k].max(at[k]);
                }
            }
        }
        // JSON has no word for the others, and nothing shows them anyway.
        let all = [r.starts, r.ends];
        all.iter()
            .flatten()
            .flatten()
            .all(|v| v.is_finite())
            .then_some(r)
    }

    /// What lies outside a slide of `size` (width and height in level-0
    /// pixels), or `None` when nothing does.
    pub fn outside(&self, size: [f64; 2]) -> Option<Outside> {
        let ([near, far], [first, last]) = (self.starts, self.ends);
        let point = self.starts == self.ends;
        // Some side of the slide has everything beyond it.
        if is_outside([near[0], near[1], last[0], last[1]], point, size) {
            return Some(Outside::Wholly);
        }
        // The one furthest beyond any side, as a box of its own.
        let furthest = is_outside([far[0], far[1], first[0], first[1]], point, size);
        furthest.then_some(Outside::Partly)
    }
}

impl PredictionLayer {
    /// What lies outside a slide of `size`, and how many tiles or points.
    pub fn outside(&self, size: [f64; 2]) -> Option<(Outside, usize)> {
        let point = matches!(self.data, PredictionData::Points(_));
        let (mut all, mut out) = (0, 0);
        for b in boxes(&self.data) {
            all += 1;
            out += usize::from(is_outside(b, point, size));
        }
        match out {
            0 => None,
            n if n == all => Some((Outside::Wholly, n)),
            n => Some((Outside::Partly, n)),
        }
    }

    /// Why a new layer can't be shown, if it can't. A stored layer isn't asked
    /// this ([`PredictionLayer::validate`] is what every layer has to pass),
    /// so one saved before the rule can still be opened and removed.
    pub fn check_new(&self) -> Result<(), String> {
        match &self.data {
            PredictionData::Map(m) => {
                let good = |t: &PredictionTile| {
                    [t.x, t.y, t.w, t.h].iter().all(|v| v.is_finite()) && t.w > 0.0 && t.h > 0.0
                };
                if let Some(i) = m.tiles.iter().position(|t| !good(t)) {
                    let t = m.tiles[i];
                    return Err(format!(
                        "tile {i} is [{}, {}, {}, {}]: a tile is [x, y, width, height] in level-0 pixels, and its width and height must be more than 0",
                        t.x, t.y, t.w, t.h
                    ));
                }
            }
            PredictionData::Points(p) => {
                let good = |p: &ScoredPoint| {
                    [p.x, p.y, p.radius].iter().all(|v| v.is_finite()) && p.radius >= 0.0
                };
                if let Some(i) = p.points.iter().position(|p| !good(p)) {
                    let p = &p.points[i];
                    return Err(format!(
                        "point {i} is at {}, {} with a radius of {}: a point is in level-0 pixels, and its radius can't be less than 0",
                        p.x, p.y, p.radius
                    ));
                }
            }
            PredictionData::Cells(_) => {}
        }
        if !(0.0..=1.0).contains(&self.display.opacity) {
            return Err(format!(
                "display.opacity is {}, but it goes from 0 to 1 (0.55 is 55%)",
                self.display.opacity
            ));
        }
        check_range(self.display.range)
    }
}

/// Why colours can't be spread over `range`, if they can't.
pub fn check_range(range: Option<[f32; 2]>) -> Result<(), String> {
    match range {
        Some([min, max]) if !(min.is_finite() && max.is_finite() && min <= max) => Err(format!(
            "the range [{min}, {max}] is [min, max], and its min can't be more than its max"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const SIZE: [f64; 2] = [1000.0, 800.0];

    fn layer(more: Value) -> PredictionLayer {
        let mut v = json!({ "name": "Score" });
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        PredictionLayer::from_json(&v, None).unwrap()
    }

    fn tiles(t: Value) -> PredictionLayer {
        let values = vec![0.5; t.as_array().unwrap().len()];
        layer(json!({ "tiles": t, "values": values }))
    }

    #[test]
    fn what_cannot_be_shown_is_refused_with_the_reason() {
        let good = tiles(json!([[0, 0, 10, 10]]));
        assert_eq!(good.check_new(), Ok(()));
        for bad in [json!([[0, 0, -10, -10]]), json!([[0, 0, 10, 0]])] {
            let why = tiles(bad).check_new().unwrap_err();
            assert!(why.contains("more than 0"), "{why}");
        }
        let point = json!([{ "x": 1, "y": 1, "score": 1, "radius": -2 }]);
        let points = layer(json!({ "kind": "points", "points": point }));
        assert!(points.check_new().unwrap_err().contains("radius"));
        let shown = |display: Value| {
            layer(json!({ "tiles": [[0, 0, 9, 9]], "values": [1], "display": display })).check_new()
        };
        assert!(
            shown(json!({ "opacity": 55 }))
                .unwrap_err()
                .contains("0 to 1")
        );
        assert!(shown(json!({ "opacity": -0.1 })).is_err());
        assert!(
            shown(json!({ "range": [1, 0] }))
                .unwrap_err()
                .contains("max")
        );
        assert_eq!(shown(json!({ "opacity": 0.55, "range": [0, 1] })), Ok(()));
    }

    #[test]
    fn a_layer_says_what_lies_outside() {
        let both = |l: &PredictionLayer| {
            let exact = l.outside(SIZE);
            let listed = l.summary().reach.and_then(|r| r.outside(SIZE));
            assert_eq!(exact.map(|e| e.0), listed);
            exact
        };
        // A last column that sticks out over the edge is as it should be.
        let fits = tiles(json!([[0, 0, 512, 512], [512, 512, 512, 512]]));
        assert_eq!(both(&fits), None);
        let some = tiles(json!([[0, 0, 512, 512], [1000, 0, 512, 512]]));
        assert_eq!(both(&some), Some((Outside::Partly, 1)));
        let none = tiles(json!([[4000, 0, 512, 512], [9000, 0, 512, 512]]));
        assert_eq!(both(&none), Some((Outside::Wholly, 2)));
        let before = tiles(json!([[-20, 0, 20, 20], [0, 0, 20, 20]]));
        assert_eq!(both(&before), Some((Outside::Partly, 1)));
        let at = |x: i32| json!({ "x": x, "y": 5, "score": 1 });
        let points = |p: Value| layer(json!({ "kind": "points", "points": p }));
        assert_eq!(both(&points(json!([at(0), at(1000)]))), None);
        let one = points(json!([at(5), at(1001)]));
        assert_eq!(both(&one), Some((Outside::Partly, 1)));
        assert_eq!(both(&points(json!([]))), None);
    }
}
