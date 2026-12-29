//! Whose annotations are whose: who drew each shape, a colour for each
//! person, which people's shapes are switched off, and where two people's
//! outlines differ.

use std::collections::{BTreeMap, BTreeSet};

use geo::{Area, BooleanOps, BoundingRect, Euclidean, Length, MultiPolygon};

use crate::annotation::Annotation;

/// How the annotations of several people are shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeopleView {
    /// Colour shapes by who drew them, not by class.
    pub by_person: bool,
    /// Whose shapes are not drawn.
    pub hidden: BTreeSet<String>,
    /// Only these two people's shapes are drawn, and where they differ is
    /// filled in.
    pub between: Option<Between>,
}

/// Two people whose outlines are compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Between {
    pub first: String,
    pub second: String,
    /// Only their shapes of this class; `None` takes all their shapes.
    pub class: Option<String>,
}

/// Where two people's outlines differ, in slide pixels.
#[derive(Debug, Clone)]
pub struct Differences {
    pub first_only: MultiPolygon<f64>,
    pub second_only: MultiPolygon<f64>,
    /// How much each outlined, and how much both did, in square pixels.
    pub first: f64,
    pub second: f64,
    pub both: f64,
    /// Their lines and points, which have no area to compare.
    pub left_out: usize,
}

/// A connected area that only one of the two outlined.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    /// The first of the two outlined it; otherwise the second.
    pub first: bool,
    pub area: f64,
    /// `[x0, y0, x1, y1]`
    pub bounds: [f64; 4],
}

/// Regions narrower than this share of the size of everything outlined are
/// two hands following the same edge, not a difference to talk about.
const EDGE: f64 = 0.02;

impl Differences {
    /// Compare the areas `between` names among `shapes`, of which
    /// `drawn_by` says whose each is. Shapes of one person that overlap
    /// count once.
    pub fn of<'a>(
        shapes: impl IntoIterator<Item = &'a Annotation>,
        between: &Between,
        drawn_by: impl Fn(&Annotation) -> Option<&str>,
    ) -> Self {
        let (mut first, mut second) = (Vec::new(), Vec::new());
        let mut left_out = 0;
        for a in shapes {
            let of = match drawn_by(a) {
                Some(p) if p == between.first => &mut first,
                Some(p) if p == between.second => &mut second,
                _ => continue,
            };
            if between.class.is_some() && a.class != between.class {
                continue;
            }
            match a.shape.to_multi_polygon() {
                Some(mp) => of.push(mp),
                None => left_out += 1,
            }
        }
        let first = crate::annotation::union_all(&first);
        let second = crate::annotation::union_all(&second);
        Self {
            both: first.intersection(&second).unsigned_area(),
            first: first.unsigned_area(),
            second: second.unsigned_area(),
            first_only: first.difference(&second),
            second_only: second.difference(&first),
            left_out,
        }
    }

    /// How far the two agree, from 0 to 1: twice what both outlined over the
    /// sum of what each did (the Dice coefficient). `None` when neither
    /// outlined anything.
    pub fn dice(&self) -> Option<f64> {
        let sum = self.first + self.second;
        (sum > 0.0).then(|| (2.0 * self.both / sum).min(1.0))
    }

    /// The areas only one of them outlined, the largest first, without the
    /// thin strips along edges both drew.
    pub fn regions(&self) -> Vec<Region> {
        let whole = (self.first + self.second - self.both).max(0.0).sqrt();
        let side = |mp: &MultiPolygon<f64>, first: bool| {
            mp.iter()
                .filter_map(|p| {
                    let area = p.unsigned_area();
                    let round: f64 = std::iter::once(p.exterior())
                        .chain(p.interiors())
                        .map(|r| Euclidean.length(r))
                        .sum();
                    // A strip's mean width is about twice its area over its
                    // outline.
                    if round <= 0.0 || 2.0 * area / round < EDGE * whole {
                        return None;
                    }
                    let b = p.bounding_rect()?;
                    Some(Region {
                        first,
                        area,
                        bounds: [b.min().x, b.min().y, b.max().x, b.max().y],
                    })
                })
                .collect::<Vec<_>>()
        };
        let mut out = side(&self.first_only, true);
        out.extend(side(&self.second_only, false));
        out.sort_by(|a, b| b.area.total_cmp(&a.area));
        out
    }
}

/// Whose annotation it is: its owner, or its author when none is named.
pub fn whose(a: &Annotation) -> Option<&str> {
    [&a.owner, &a.author]
        .into_iter()
        .find_map(|p| p.as_deref().filter(|p| !p.is_empty()))
}

/// Told apart on pink, on white and on black, with the common kinds of
/// colour blindness too, and none like the yellow of a selected shape.
const COLORS: [[u8; 3]; 8] = [
    [0, 114, 178],
    [230, 138, 0],
    [0, 158, 115],
    [213, 60, 0],
    [86, 180, 233],
    [130, 90, 44],
    [120, 200, 60],
    [110, 90, 210],
];

/// A colour for each of `people`. Each keeps their own from slide to slide,
/// unless two here would have the same: then the later name takes the next
/// free one. Past eight people colours repeat.
pub fn colors<'a>(people: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, [u8; 3]> {
    let people: BTreeSet<&str> = people.into_iter().collect();
    let mut taken = [false; COLORS.len()];
    people
        .into_iter()
        .map(|p| {
            let hash = p
                .bytes()
                .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
            if taken.iter().all(|t| *t) {
                taken = Default::default();
            }
            let mut i = hash as usize % COLORS.len();
            while taken[i] {
                i = (i + 1) % COLORS.len();
            }
            taken[i] = true;
            (p.to_owned(), COLORS[i])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_has_a_colour_of_their_own() {
        let few = colors(["ann", "ben"]);
        let names: Vec<String> = (0..8).map(|i| format!("p{i}")).collect();
        let many = colors(names.iter().map(String::as_str));
        let different: BTreeSet<_> = many.values().collect();
        assert_eq!(different.len(), 8);
        assert_eq!(colors(["ann"])["ann"], few["ann"], "the same alone");
        assert_eq!(colors(["ben", "ann", "ann"]), few);
        let crowd: Vec<String> = (0..20).map(|i| format!("p{i}")).collect();
        assert_eq!(colors(crowd.iter().map(String::as_str)).len(), 20);
    }

    fn square(by: &str, class: Option<&str>, x: f64, y: f64, side: f64) -> Annotation {
        let shape = crate::annotation::Shape::rect_from_corners([x, y], [x + side, y + side]);
        let mut a = Annotation::new(format!("{by}-{x}-{y}"), shape);
        a.owner = Some(by.into());
        a.class = class.map(str::to_owned);
        a
    }

    fn between(class: Option<&str>) -> Between {
        Between {
            first: "ann".into(),
            second: "ben".into(),
            class: class.map(str::to_owned),
        }
    }

    #[test]
    fn what_only_one_outlined() {
        let shapes = [
            // Both drew this one, Ben a hair wider.
            square("ann", Some("Tumor"), 0.0, 0.0, 1000.0),
            square("ben", Some("Tumor"), 0.0, 0.0, 1002.0),
            // Only Ben this one, twice over, and Eve is not compared.
            square("ben", Some("Tumor"), 3000.0, 0.0, 500.0),
            square("ben", Some("Tumor"), 3000.0, 0.0, 500.0),
            square("ann", Some("Stroma"), 6000.0, 0.0, 100.0),
            square("eve", Some("Tumor"), 9000.0, 0.0, 900.0),
        ];
        let d = Differences::of(&shapes, &between(None), whose);
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1.0, "{a} is not {b}");
        near(d.both, 1e6);
        near(d.first, 1.01e6);
        near(d.second, 1002.0 * 1002.0 + 250_000.0);
        near(d.first_only.unsigned_area(), 10_000.0);
        near(d.second_only.unsigned_area(), 254_004.0);
        near(100.0 * d.dice().unwrap(), 88.0);
        let r = d.regions();
        assert_eq!(r.len(), 2, "not the hair: {r:?}");
        assert!(!r[0].first && r[1].first);
        near(r[0].bounds[0], 3000.0);
        near(r[0].bounds[2], 3500.0);

        let d = Differences::of(&shapes, &between(Some("Tumor")), whose);
        near(d.first_only.unsigned_area(), 0.0);
        assert_eq!(d.regions().len(), 1);
    }

    #[test]
    fn nothing_to_compare_and_nothing_alike() {
        let d = Differences::of(&[], &between(None), whose);
        assert_eq!(d.dice(), None);
        assert!(d.regions().is_empty());
        let mut line = square("ann", None, 0.0, 0.0, 9.0);
        line.shape = crate::annotation::Shape::Points(vec![[1.0, 1.0]]);
        let shapes = [line, square("ben", None, 50.0, 50.0, 10.0)];
        let d = Differences::of(&shapes, &between(None), whose);
        assert_eq!((d.dice(), d.left_out), (Some(0.0), 1));
        assert_eq!(d.regions().len(), 1);
    }

    #[test]
    fn a_shape_is_its_owners() {
        let mut a = Annotation::new("a".into(), crate::annotation::Shape::Points(vec![]));
        assert_eq!(whose(&a), None);
        a.author = Some("agent".into());
        assert_eq!(whose(&a), Some("agent"));
        a.owner = Some("ann".into());
        assert_eq!(whose(&a), Some("ann"));
        a.owner = Some(String::new());
        assert_eq!(whose(&a), Some("agent"));
    }
}
