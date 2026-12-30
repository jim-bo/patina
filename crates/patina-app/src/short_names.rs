//! Slide names cut to fit under small pictures, so that no two names look
//! alike: slides of one study often differ only in the middle of the name,
//! where the patient's number is.

use std::collections::HashMap;

/// The names in a list, and how each was cut.
#[derive(Default)]
pub struct ShortNames {
    /// Every name once, sorted.
    names: Vec<String>,
    /// Which part of the names, between marks such as "-", has the most
    /// different values: the patient's number, or the slide's.
    telling: Option<usize>,
    /// By name and the room it had, in points.
    cut: HashMap<(String, u32), String>,
}

/// A name that was cut: what is left of it, with "…" for the rest.
struct Cut<'a> {
    head: &'a [char],
    middle: &'a [char],
    middle_at: usize,
    tail: &'a [char],
}

impl Cut<'_> {
    fn text(&self) -> String {
        let mut out: String = self.head.iter().collect();
        out.push('…');
        if !self.middle.is_empty() {
            out.extend(self.middle);
            out.push('…');
        }
        out.extend(self.tail);
        out
    }

    /// Whether it has `part` of a name of `n` characters in full.
    fn shows(&self, part: &std::ops::Range<usize>, n: usize) -> bool {
        part.end <= self.head.len()
            || part.start >= n - self.tail.len()
            || (self.middle_at <= part.start && part.end <= self.middle_at + self.middle.len())
    }

    /// Whether `name` could have been cut to this, too.
    fn fits(&self, name: &str) -> bool {
        let of = |c: &[char]| c.iter().collect::<String>();
        name.strip_prefix(&*of(self.head))
            .and_then(|n| n.strip_suffix(&*of(self.tail)))
            .is_some_and(|n| n.contains(&*of(self.middle)))
    }
}

/// The parts of a name between the marks in it.
fn parts(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| !c.is_alphanumeric())
}

impl ShortNames {
    pub fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        let mut names: Vec<String> = names.map(str::to_owned).collect();
        names.sort_unstable();
        names.dedup();
        let mut values: Vec<std::collections::HashSet<&str>> = Vec::new();
        for n in &names {
            for (i, part) in parts(n).enumerate() {
                if i == values.len() {
                    values.push(Default::default());
                }
                values[i].insert(part);
            }
        }
        let most = values.iter().map(|v| v.len()).max().filter(|n| *n > 1);
        let telling = most.and_then(|n| values.iter().position(|v| v.len() == n));
        Self {
            telling,
            names,
            cut: HashMap::new(),
        }
    }

    /// `name`, or if it is wider than `max` what fits of it. What is left
    /// tells it from every other name in the list wherever the room allows
    /// that, and otherwise from as many as possible. It has the part in which
    /// the names differ most in full, if that can be.
    pub fn fit(&mut self, name: &str, max: f32, width: impl Fn(&str) -> f32) -> String {
        if width(name) <= max {
            return name.to_owned();
        }
        let key = (name.to_owned(), max.max(0.0) as u32);
        if let Some(cut) = self.cut.get(&key) {
            return cut.clone();
        }
        let cut = self.shorten(name, max, width);
        self.cut.insert(key, cut.clone());
        cut
    }

    fn shorten(&self, name: &str, max: f32, width: impl Fn(&str) -> f32) -> String {
        let chars: Vec<char> = name.chars().collect();
        let n = chars.len();
        // As much of the end as fits beside the rest.
        let with_tail = |head: usize, middle: std::ops::Range<usize>| -> Option<Cut<'_>> {
            (0..n - head.max(middle.end)).rev().find_map(|tail| {
                let cut = Cut {
                    head: &chars[..head],
                    middle: &chars[middle.clone()],
                    middle_at: middle.start,
                    tail: &chars[n - tail..],
                };
                (width(&cut.text()) <= max).then_some(cut)
            })
        };
        // The start and the end, about as much of both: the end, which often
        // has a cycle or region number, comes first.
        let mut cuts: Vec<Cut<'_>> = (0..n).filter_map(|h| with_tail(h, 0..0)).collect();
        cuts.sort_by_key(|c| {
            let (h, t) = (c.head.len(), c.tail.len());
            (h.abs_diff(t), h > t)
        });
        // Without the start that all of them share.
        let shared = self.shared();
        if shared > 0 {
            cuts.extend((shared + 1..n).filter_map(|end| with_tail(0, shared..end)));
        }
        if let Some(part) = self.telling_part(name) {
            if part.start > 0 {
                let ends = part.end..n;
                cuts.extend(ends.filter_map(|end| with_tail(0, part.start..end)));
            }
            cuts.sort_by_key(|c| !c.shows(&part, n));
        }
        let mut best: Option<(usize, String)> = None;
        for cut in cuts {
            let alike = self.alike(name, &cut);
            if best.as_ref().is_none_or(|(least, _)| alike < *least) {
                best = Some((alike, cut.text()));
            }
            if alike == 0 {
                break;
            }
        }
        best.map_or_else(|| "…".to_owned(), |(_, text)| text)
    }

    /// Where the part that differs most is in `name`, in characters.
    fn telling_part(&self, name: &str) -> Option<std::ops::Range<usize>> {
        let part = parts(name).nth(self.telling?)?;
        let from = part.as_ptr() as usize - name.as_ptr() as usize;
        let start = name[..from].chars().count();
        Some(start..start + part.chars().count())
    }

    /// How many other names could be cut to this one.
    fn alike(&self, name: &str, cut: &Cut<'_>) -> usize {
        let head: String = cut.head.iter().collect();
        let from = self.names.partition_point(|n| *n < head);
        let same = self.names[from..]
            .iter()
            .take_while(|n| n.starts_with(&head));
        same.filter(|n| *n != name && cut.fits(n)).count()
    }

    /// How many characters every name starts with, up to the last mark
    /// between two parts of the name.
    fn shared(&self) -> usize {
        let (Some(a), Some(b)) = (self.names.first(), self.names.last()) else {
            return 0;
        };
        // Sorted, so what these two share all of them do.
        let same = a.chars().zip(b.chars()).take_while(|(a, b)| a == b);
        let same: Vec<char> = same.map(|(a, _)| a).collect();
        same.iter()
            .rposition(|c| !c.is_alphanumeric())
            .map_or(0, |i| i + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::ShortNames;

    fn chars(t: &str) -> f32 {
        t.chars().count() as f32
    }

    #[test]
    fn a_name_that_fits_is_left_alone_and_a_single_one_keeps_both_ends() {
        let mut s = ShortNames::new(["exemplar-001-cycle-08.ome.tiff"].into_iter());
        assert_eq!(s.fit("short.tif", 20.0, chars), "short.tif");
        let e = s.fit("exemplar-001-cycle-08.ome.tiff", 16.0, chars);
        assert_eq!(e, "exempla…ome.tiff");
    }

    /// Issue 741: with the middle cut out, slides of several patients read
    /// alike.
    #[test]
    fn slides_of_two_patients_never_read_alike() {
        let mut names = Vec::new();
        for site in ["B8", "A3", "CJ"] {
            for patient in [4143, 4146, 4153, 5545, 3306] {
                for slide in ["01A-01-BS1", "01A-02-TS2", "11A-01-BS1", "01Z-00-DX1"] {
                    names.push(format!("TCGA-{site}-{patient}-{slide}"));
                }
            }
        }
        let mut s = ShortNames::new(names.iter().map(String::as_str));
        for room in 13..24 {
            let mut seen = std::collections::HashMap::new();
            for n in &names {
                let short = s.fit(n, room as f32, chars);
                assert!(chars(&short) <= room as f32, "{short} in {room}");
                let patient = &n[..12];
                assert!(short.contains(&n[8..12]), "{short} is {n} in {room}");
                let other = seen.insert(short.clone(), patient);
                assert!(
                    other.is_none_or(|o| o == patient),
                    "{short} is {other:?} and {patient} in {room}"
                );
            }
        }
    }

    #[test]
    fn too_little_room_still_gives_something_that_fits() {
        let mut s = ShortNames::new(["aaaa-1-bbbb", "aaaa-2-bbbb"].into_iter());
        assert_eq!(s.fit("aaaa-1-bbbb", 1.0, chars), "…");
        assert!(chars(&s.fit("aaaa-1-bbbb", 3.0, chars)) <= 3.0);
    }
}
