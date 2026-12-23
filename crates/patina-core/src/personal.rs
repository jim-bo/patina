//! Shapes of text that can point to a patient: dates, accession numbers,
//! MRN-like digit runs, phone numbers, e-mail addresses and US social
//! security numbers.
//!
//! The PHI check (`patina-phi`) compiles [`PATTERNS`] with its own engine
//! and adds a site's patterns. [`looks_like`] answers for one short text
//! anywhere, the browser included: a name a file or a person gave a channel
//! or a label, before an agent reads it. A name written in letters alone
//! (`Doe`) has no shape to find, so neither replaces a person's look.

use std::sync::LazyLock;

use regex_lite::Regex;

/// Each shape's kind and pattern. A group narrows the hit to the
/// identifier.
pub const PATTERNS: [(&str, &str); 8] = [
    // 2024-03-05, 2024/3/5, 20240305 (with a plausible year and month).
    (
        "date",
        r"(?x)\b(?:19|20)\d{2}[-/.](?:0?[1-9]|1[0-2])[-/.](?:0?[1-9]|[12]\d|3[01])(?:[T\s]\d{1,2}:\d{2}(?::\d{2})?)?\b
           |\b(?:19|20)\d{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12]\d|3[01])\b",
    ),
    // 03/05/2024, 3-5-24, 05.03.2024.
    (
        "date",
        r"\b(?:0?[1-9]|[12]\d|3[01])[-/.](?:0?[1-9]|[12]\d|3[01])[-/.](?:(?:19|20)\d{2}|\d{2})\b",
    ),
    // 5 Mar 2024, March 5, 2024, 05-MAR-2024.
    (
        "date",
        r"(?ix)\b(?:\d{1,2}[\s\-]?)?(?:jan|feb|mar|apr|may|jun|jul|aug|sep|sept|oct|nov|dec)[a-z]*\.?[\s\-]?(?:\d{1,2},?[\s\-]?)?(?:19|20)\d{2}\b",
    ),
    // Surgical-pathology accession numbers: S24-01234, SP-24-1234,
    // CS2401234, AB24-123456.
    (
        "accession",
        r"(?i)\b[A-Z]{1,4}-?\d{2}-\d{3,7}\b|\b[A-Z]{1,3}\d{2}-?\d{4,7}\b|\b[A-Z]{2,4}-\d{2}-\d{3,7}\b",
    ),
    // US social security numbers.
    ("ssn", r"\b\d{3}-\d{2}-\d{4}\b"),
    // Phone numbers: (617) 555-0134, 617-555-0134, +1 617 555 0134.
    (
        "phone",
        r"(?:\+\d{1,3}[\s.-]?)?\(?\b\d{3}\)?[\s.-]\d{3}[\s.-]\d{4}\b",
    ),
    ("email", r"(?i)\b[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b"),
    // Medical record numbers: a run of 6 to 10 digits standing alone (with
    // an optional MRN prefix).
    (
        "mrn",
        r"(?i)\bMRN[:#\s]*\d{4,12}\b|(?:^|[^\d.,])(\d{6,10})(?:$|[^\d.,])",
    ),
];

static COMPILED: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    PATTERNS
        .iter()
        .map(|(kind, re)| (*kind, Regex::new(re).expect("a pattern that parses")))
        .collect()
});

/// What kind of patient detail a text may hold, in words (`a date`).
pub fn looks_like(text: &str) -> Option<&'static str> {
    // `_` joins words in names but is a word character to `\b`.
    let text = text.replace('_', " ");
    let (kind, _) = COMPILED.iter().find(|(_, re)| re.is_match(&text))?;
    Some(match *kind {
        "date" => "a date",
        "accession" => "an accession number",
        "ssn" => "a social security number",
        "phone" => "a phone number",
        "email" => "an e-mail address",
        _ => "a record number",
    })
}

/// The same for a channel's name. A marker's repeat number is not an
/// accession number, though `KI67-001` has the shape of one.
pub fn in_channel_name(name: &str) -> Option<&'static str> {
    let repeat = name.rsplit_once('-').is_some_and(|(marker, n)| {
        n.len() <= 3
            && n.chars().all(|c| c.is_ascii_digit())
            && crate::mapping::marker_id(marker).is_some()
    });
    if repeat { None } else { looks_like(name) }
}

/// The same for what a file records about an antibody. Catalog numbers
/// (`MA513473`) have the shape of accession and record numbers.
pub fn in_antibody(text: &str) -> Option<&'static str> {
    looks_like(text).filter(|k| !["an accession number", "a record number"].contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_names_pass_and_identifiers_do_not() {
        for n in [
            "06_CD68_Argo535",
            "KI67-001",
            "CD8-002",
            "CD320NKP46",
            "PD-L1 (AF555)",
            "",
        ] {
            assert_eq!(in_channel_name(n), None, "{n}");
        }
        assert_eq!(
            in_channel_name("CD8_S24-01234"),
            Some("an accession number")
        );
        assert_eq!(in_channel_name("S24-012"), Some("an accession number"));
        assert_eq!(in_channel_name("CD3 2024-03-05"), Some("a date"));
        assert_eq!(
            in_channel_name("PanCK MRN 0012345"),
            Some("a record number")
        );
        assert_eq!(in_antibody("Invitrogen MA513473"), None);
        assert_eq!(in_antibody("lot 03/05/2024"), Some("a date"));
    }
}
