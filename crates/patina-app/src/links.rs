//! Links that a web page opens in the app: `patina://catalog/acrobat` shows
//! that dataset's page in the Data catalog.
//!
//! Any page can hold such a link, so one only ever shows a place. It never
//! downloads, adds, changes or deletes anything, and holds no address or path.

/// What such a link starts with. The system sends these to Patina
/// (`packaging/macos/Info.plist.in`, `packaging/linux/patina.desktop`).
const SCHEME: &str = "patina:";

/// Said of a link that this version can't follow.
pub const UNKNOWN: &str = "This version of Patina doesn't know that link. A newer version may.";

/// Whether `s` is such a link, understood or not.
pub fn is_link(s: &str) -> bool {
    s.get(..SCHEME.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(SCHEME))
}

/// The dataset that a link names.
pub fn dataset(link: &str) -> Option<&str> {
    let rest = is_link(link).then(|| &link[SCHEME.len()..])?;
    let id = rest.strip_prefix("//catalog/")?;
    let id = id.split(['?', '#']).next()?.trim_end_matches('/');
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    (!id.is_empty() && id.len() <= 100 && id.chars().all(plain)).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_datasets_page() {
        assert_eq!(dataset("patina://catalog/acrobat"), Some("acrobat"));
        assert_eq!(dataset("Patina://catalog/tcga-ov/?a=1"), Some("tcga-ov"));
        for bad in [
            "patina://catalog/",
            "patina://catalog/a/b",
            "patina://catalog/../../etc/passwd",
            "patina://catalog/a%20b",
            "patina://open?path=/etc/hosts",
            "https://catalog/acrobat",
            "é",
        ] {
            assert_eq!(dataset(bad), None, "{bad}");
        }
        assert!(is_link("patina://open") && !is_link("/data/patina.svs"));
    }
}
