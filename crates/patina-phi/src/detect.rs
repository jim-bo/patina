//! Value detectors: dates, accession numbers, MRN-like digit runs, phone
//! numbers, e-mail addresses, US social security numbers, and a site's own
//! patterns. They run on every value a rule does not call safe, on the file
//! name and folders, and (later) on text read from label images.
//!
//! They are deliberately loose: a false alarm costs a reviewer a second, a
//! miss can leak a patient. Words that are never PHI (version strings,
//! scanner models) should be made safe by a rule rather than by narrowing a
//! detector.

use std::sync::LazyLock;

use regex::Regex;

use crate::rules::SitePattern;

/// One detector hit: what it looks like and where in the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub kind: String,
    pub start: usize,
    pub end: usize,
}

struct Detector {
    kind: &'static str,
    re: Regex,
}

/// The shapes are shared with the app's own look at names and labels
/// ([`patina_core::personal`]).
static DETECTORS: LazyLock<Vec<Detector>> = LazyLock::new(|| {
    patina_core::personal::PATTERNS
        .iter()
        .map(|(kind, re)| Detector {
            kind,
            re: Regex::new(re).expect("detector regex"),
        })
        .collect()
});

/// Every detector hit in `value`, site patterns included, in order, with
/// overlapping hits of the same kind merged.
pub fn detect(value: &str, site: &[SitePattern]) -> Vec<Hit> {
    detect_in(value, site, false)
}

/// As [`detect`], for a numeric field (a TIFF or DICOM number): the MRN
/// detector is left out, since sizes, offsets and counts are digit runs too.
pub fn detect_number(value: &str, site: &[SitePattern]) -> Vec<Hit> {
    detect_in(value, site, true)
}

fn detect_in(value: &str, site: &[SitePattern], numeric: bool) -> Vec<Hit> {
    // `_` joins words in file names (`Doe_Jane_S24-01234.svs`) but is a word
    // character to `\b`; read it as a space. Same length, so offsets hold.
    let spaced = value.replace('_', " ");
    let value = spaced.as_str();
    let mut hits = Vec::new();
    for d in DETECTORS.iter().filter(|d| !(numeric && d.kind == "mrn")) {
        for c in d.re.captures_iter(value) {
            // A group (the MRN digits) narrows the hit to the identifier.
            let m = c.get(1).unwrap_or_else(|| c.get(0).expect("whole match"));
            hits.push(Hit {
                kind: d.kind.to_owned(),
                start: m.start(),
                end: m.end(),
            });
        }
    }
    for p in site {
        for m in p.re.find_iter(value) {
            hits.push(Hit {
                kind: format!("site:{}", p.name),
                start: m.start(),
                end: m.end(),
            });
        }
    }
    hits.sort_by_key(|h| (h.start, std::cmp::Reverse(h.end)));
    // Drop a hit inside an earlier one (an MRN inside an accession number,
    // the digits of a date).
    let mut out: Vec<Hit> = Vec::new();
    for h in hits {
        if out.iter().any(|o| o.start <= h.start && h.end <= o.end) {
            continue;
        }
        out.push(h);
    }
    out
}

/// A value with identifying characters hidden: in each run of letters or
/// digits the first character stays, and in runs of four or more the last
/// does too; separators stay. `S24-01234` becomes `S**-0***4`, which shows
/// the shape of the identifier but not the identifier. Long values are cut
/// to 48 characters.
pub fn mask(value: &str) -> String {
    let chars: Vec<char> = value.chars().take(48).collect();
    let mut out = String::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            // One line per excerpt: newlines and tabs become spaces.
            out.push(' ');
            i += 1;
        } else if chars[i].is_alphanumeric() {
            let start = i;
            while i < chars.len() && chars[i].is_alphanumeric() {
                i += 1;
            }
            let run = i - start;
            for (k, c) in chars[start..i].iter().enumerate() {
                if k == 0 || (run >= 4 && k == run - 1) {
                    out.push(*c);
                } else {
                    out.push('*');
                }
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    if value.chars().count() > 48 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(v: &str) -> Vec<String> {
        detect(v, &[]).into_iter().map(|h| h.kind).collect()
    }

    #[test]
    fn detectors_find_the_usual_shapes() {
        assert_eq!(kinds("S24-01234"), ["accession"]);
        assert_eq!(kinds("Doe_Jane_S24-01234.svs"), ["accession"]);
        assert_eq!(kinds("SP-24-123456"), ["accession"]);
        assert_eq!(kinds("scanned 2024-03-05 09:15"), ["date"]);
        assert_eq!(kinds("12/29/09"), ["date"]);
        assert_eq!(kinds("05-MAR-2024"), ["date"]);
        assert_eq!(kinds("20240305"), ["date"]);
        assert_eq!(kinds("MRN 0012345"), ["mrn"]);
        assert_eq!(kinds("pt 12345678 left"), ["mrn"]);
        assert_eq!(kinds("call (617) 555-0134"), ["phone"]);
        assert_eq!(kinds("123-45-6789"), ["ssn"]);
        assert_eq!(kinds("jane.doe@example.org"), ["email"]);
    }

    #[test]
    fn ordinary_values_pass() {
        for v in [
            "0.2526",
            "20x",
            "Aperio Image Library v12.0.15",
            "DAPI",
            "1024",
            "CD8 (AF555)",
            "46000x32914",
            "level_0",
            "3.14159265",
        ] {
            assert!(kinds(v).is_empty(), "{v}: {:?}", kinds(v));
        }
    }

    #[test]
    fn site_patterns_add_their_own_kind() {
        let p = SitePattern {
            name: "local".into(),
            re: Regex::new(r"\bQX\d{5}\b").unwrap(),
        };
        let h = detect("block QX12345", &[p]);
        assert_eq!(h[0].kind, "site:local");
    }

    #[test]
    fn masks_keep_the_shape_only() {
        assert_eq!(mask("S24-01234"), "S**-0***4");
        assert_eq!(mask("Jane Doe"), "J**e D**");
        assert_eq!(mask("2024-03-05"), "2**4-0*-0*");
        assert_eq!(mask("a\nb"), "a b");
        assert!(detect_number("12345678", &[]).is_empty());
        assert_eq!(detect_number("20240305", &[])[0].kind, "date");
    }
}
