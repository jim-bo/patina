//! What the networks outline.

use patina_radiology::label_map::{Concept, Label};

const TABLE: &str = include_str!("structures.tsv");

/// One of the structures the networks know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Structure {
    /// Its number in the outlines, from 1.
    pub number: u8,
    /// TotalSegmentator's name for it, such as `kidney_left`.
    pub key: &'static str,
    /// Such as `Left kidney`.
    pub name: &'static str,
    kind: Concept,
    side: Option<Concept>,
    lies_in: Option<Concept>,
}

/// All 117, by number. Both networks have the same.
pub fn structures() -> Vec<Structure> {
    TABLE
        .lines()
        .filter(|l| !l.starts_with('#'))
        .zip(1..)
        .map(|(line, number)| {
            let mut words = line.split('\t');
            let mut next = || words.next().unwrap_or_default();
            let (key, name) = (next(), next());
            let kind = Concept(next(), next());
            let side = match next() {
                "left" => Some(Concept("7771000", "Left")),
                "right" => Some(Concept("24028007", "Right")),
                _ => None,
            };
            let organ = Concept(next(), next());
            Structure {
                number,
                key,
                name,
                kind,
                side,
                lies_in: (!organ.0.is_empty()).then_some(organ),
            }
        })
        .collect()
}

impl Structure {
    /// How it is written in a DICOM Segmentation.
    pub(crate) fn label(&self) -> Label {
        Label {
            number: self.number,
            name: self.name,
            category: match self.lies_in {
                Some(_) => Concept("49755003", "Morphologically Altered Structure"),
                None => Concept("123037004", "Anatomical Structure"),
            },
            kind: self.kind,
            side: self.side,
            lies_in: self.lies_in,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_whole() {
        let all = structures();
        assert_eq!(all.len(), 117);
        assert_eq!((all[4].number, all[4].name), (5, "Liver"));
        assert_eq!((all[116].number, all[116].key), (117, "costal_cartilages"));
        for s in &all {
            assert!(!s.kind.1.is_empty(), "{}", s.key);
            assert!(s.kind.0.bytes().all(|b| b.is_ascii_digit()), "{}", s.key);
            // The side in the name is the side in the code.
            let side = ["left", "right"]
                .into_iter()
                .find(|side| s.key.split('_').any(|w| w == *side));
            let coded = s.side.map(|c| c.1.to_lowercase());
            let named = s.name.split(' ').next().map(str::to_lowercase);
            if s.key != "lung_middle_lobe_right" {
                assert_eq!(coded.as_deref(), side, "{}", s.key);
            }
            if side.is_some() {
                assert_eq!(named.as_deref(), side, "{}", s.key);
            }
        }
    }
}
