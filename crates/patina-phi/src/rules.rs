//! Field rules: which locations are safe, always PHI, or left to the value
//! detectors. Rules are data (`rules/default.toml`, plus a site's own file),
//! matched first to last; see the comment at the top of the default file.

use regex::Regex;
use serde::Deserialize;

/// What a rule says about a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Safe,
    Phi,
    Check,
}

#[derive(Debug, Clone, Deserialize)]
struct RuleFile {
    #[serde(default)]
    version: Option<String>,
    #[serde(default, rename = "rule")]
    rules: Vec<RawRule>,
    #[serde(default, rename = "pattern")]
    patterns: Vec<RawPattern>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawRule {
    #[serde(rename = "match")]
    glob: String,
    class: Class,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    severity: Option<crate::Severity>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawPattern {
    name: String,
    regex: String,
}

/// One compiled rule.
#[derive(Debug, Clone)]
pub struct Rule {
    pub glob: String,
    pub class: Class,
    /// What a `phi` rule reports, such as `date` or `label-image`.
    pub kind: Option<String>,
    /// How serious its findings are (high when not given).
    pub severity: Option<crate::Severity>,
    re: Regex,
}

/// A site's own value pattern, such as its accession-number format.
#[derive(Debug, Clone)]
pub struct SitePattern {
    pub name: String,
    pub re: Regex,
}

/// The rules in force: a site's rules first, then the defaults.
#[derive(Debug, Clone)]
pub struct Rules {
    /// Default rules version, plus the site file's when there is one.
    pub version: String,
    pub rules: Vec<Rule>,
    pub patterns: Vec<SitePattern>,
}

/// The rules shipped with Patina.
pub const DEFAULT_RULES: &str = include_str!("../rules/default.toml");

/// Rules for certifying files that went through a de-identification
/// pipeline: any associated image left in them is a finding
/// (`rules/submission.toml`). Used by name as a site file.
pub const SUBMISSION_RULES: &str = include_str!("../rules/submission.toml");

/// Rule sets shipped with Patina that can be named instead of a file.
pub const NAMED: [(&str, &str); 1] = [("submission", SUBMISSION_RULES)];

impl Rules {
    /// The default rules alone.
    pub fn default_rules() -> Self {
        Self::parse(DEFAULT_RULES).expect("the default PHI rules parse")
    }

    /// Rules from TOML text (the default file's shape).
    pub fn parse(text: &str) -> Result<Self, String> {
        let f: RuleFile = toml::from_str(text).map_err(|e| format!("PHI rules: {e}"))?;
        let mut rules = Vec::with_capacity(f.rules.len());
        for r in f.rules {
            let re = glob_regex(&r.glob).map_err(|e| format!("PHI rule `{}`: {e}", r.glob))?;
            rules.push(Rule {
                glob: r.glob,
                class: r.class,
                kind: r.kind,
                severity: r.severity,
                re,
            });
        }
        let mut patterns = Vec::new();
        for p in f.patterns {
            let re = Regex::new(&p.regex).map_err(|e| format!("PHI pattern `{}`: {e}", p.name))?;
            patterns.push(SitePattern { name: p.name, re });
        }
        Ok(Self {
            version: f.version.unwrap_or_else(|| "unversioned".into()),
            rules,
            patterns,
        })
    }

    /// The defaults with a site's file in front: its rules win, its patterns
    /// are added.
    pub fn with_site(site_text: &str) -> Result<Self, String> {
        let site = Self::parse(site_text)?;
        let mut d = Self::default_rules();
        d.version = format!("{}+site:{}", d.version, site.version);
        let mut rules = site.rules;
        rules.extend(d.rules);
        d.rules = rules;
        d.patterns.extend(site.patterns);
        Ok(d)
    }

    /// The rules a setting names: empty or `default` for the defaults, a
    /// shipped set by name (see [`NAMED`]), or the path of a site file.
    pub fn load(spec: &str) -> Result<Self, String> {
        let spec = spec.trim();
        if spec.is_empty() || spec == "default" {
            return Ok(Self::default_rules());
        }
        if let Some((_, text)) = NAMED.iter().find(|(n, _)| *n == spec) {
            return Self::with_site(text);
        }
        let text = std::fs::read_to_string(spec).map_err(|e| format!("{spec}: {e}"))?;
        Self::with_site(&text)
    }

    /// The first rule that matches a location.
    pub fn classify(&self, location: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.re.is_match(location))
    }
}

/// A glob as an anchored, case-insensitive regex: `*` within a segment,
/// `**` across segments (`**/` and `/**` also match nothing), `{a,b}`
/// alternatives (nestable, may be empty). Everything else is literal.
fn glob_regex(glob: &str) -> Result<Regex, regex::Error> {
    fn body(chars: &[char], i: &mut usize, in_brace: bool) -> String {
        let mut out = String::new();
        while *i < chars.len() {
            let c = chars[*i];
            match c {
                '*' if chars.get(*i + 1) == Some(&'*') => {
                    let after_slash = chars.get(*i + 2) == Some(&'/');
                    let before_slash = *i > 0 && chars[*i - 1] == '/';
                    if after_slash {
                        out.push_str("(?:.*/)?");
                        *i += 3;
                    } else if before_slash && out.ends_with('/') {
                        out.pop();
                        out.push_str("(?:/.*)?");
                        *i += 2;
                    } else {
                        out.push_str(".*");
                        *i += 2;
                    }
                    continue;
                }
                '*' => out.push_str("[^/]*"),
                '{' => {
                    *i += 1;
                    let mut alts = vec![body(chars, i, true)];
                    while chars.get(*i) == Some(&',') {
                        *i += 1;
                        alts.push(body(chars, i, true));
                    }
                    // `i` is at the closing brace.
                    out.push_str("(?:");
                    out.push_str(&alts.join("|"));
                    out.push(')');
                }
                ',' | '}' if in_brace => return out,
                _ => out.push_str(&regex::escape(&c.to_string())),
            }
            *i += 1;
        }
        out
    }
    let chars: Vec<char> = glob.trim().chars().collect();
    let mut i = 0;
    Regex::new(&format!("(?i)^{}$", body(&chars, &mut i, false)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(glob: &str, loc: &str) -> bool {
        glob_regex(glob).unwrap().is_match(loc)
    }

    #[test]
    fn globs_match_segments_and_alternatives() {
        assert!(m("tiff/**/tag 270", "tiff/ifd[0]/tag 270"));
        assert!(m("tiff/**/tag 270", "tiff/ifd[0]/sub[1]/tag 270"));
        assert!(!m("tiff/**/tag 270", "tiff/ifd[0]/tag 2700"));
        assert!(m("tiff/**/tag {256,257}", "tiff/ifd[3]/tag 257"));
        assert!(m(
            "**/OME/Experimenter{,/**,@*}",
            "t/xml/OME/Experimenter@Email"
        ));
        assert!(m("**/OME/Experimenter{,/**,@*}", "t/xml/OME/Experimenter"));
        assert!(!m(
            "**/OME/Experimenter{,/**,@*}",
            "t/xml/OME/ExperimenterGroup"
        ));
        assert!(m("dicom/**(0010,*)", "dicom/file[0]/(0010,0010)"));
        assert!(m(
            "dicom/**({0010,0038},*)",
            "dicom/file[0]/(0040,0560)/0/(0010,0020)"
        ));
        assert!(m(
            "zarr/**/{multiscales,ome/multiscales}/**",
            "zarr/.zattrs/multiscales/*/axes/*/name"
        ));
        assert!(m(
            "**/OriginalMetadata[{*Date*,*Time*}]",
            "x/OriginalMetadata[Acquisition date]"
        ));
        assert!(m("name", "NAME"));
        assert!(!m("path/*", "path/0/x"));
    }

    #[test]
    fn the_default_rules_parse() {
        let r = Rules::default_rules();
        assert!(r.rules.len() > 50);
        assert_eq!(
            r.classify("tiff/ifd[0]/tag 270/aperio/Filename")
                .map(|r| r.class),
            Some(Class::Phi)
        );
        assert_eq!(
            r.classify("tiff/ifd[0]/tag 270/aperio/MPP")
                .map(|r| r.class),
            Some(Class::Safe)
        );
        assert_eq!(
            r.classify("tiff/ifd[0]/tag 256").map(|r| r.class),
            Some(Class::Safe)
        );
        assert_eq!(
            r.classify("dicom/file[0]/(0010,0010)").map(|r| r.class),
            Some(Class::Phi)
        );
        assert!(r.classify("tiff/ifd[0]/tag 270/aperio/Mystery").is_none());
    }

    #[test]
    fn site_rules_come_first() {
        let r = Rules::with_site(
            r#"version = "site-1"
            [[rule]]
            match = "tiff/**/aperio/Rack"
            class = "safe"
            [[pattern]]
            name = "site-accession"
            regex = 'DF\d{2}-\d{5}'"#,
        )
        .unwrap();
        assert_eq!(
            r.classify("tiff/ifd[0]/tag 270/aperio/Rack")
                .map(|r| r.class),
            Some(Class::Safe)
        );
        assert_eq!(r.patterns.len(), 1);
        assert!(r.version.ends_with("+site:site-1"));
    }
}
