//! Is a slide's PHI check out of date? The check writes the rules it ran
//! under (`PHI rules`, such as `2026-12-15.1`, with `+site:<v>` when a site
//! file was added) and, when it looked at the slide itself, the ink rules
//! in its report (`engines.ink`, starting with a date). When Patina's rules
//! are newer than a slide's, the check is stale: it runs again before the
//! slide is reviewed, so a reviewer never answers findings the current
//! rules no longer make.
//!
//! The rules themselves live in `patina-phi`, which this crate cannot use;
//! the app and the server tell it the current versions at start-up with
//! [`set_current`] (`patina_phi::register_versions`). Until then nothing
//! counts as stale.

use std::sync::RwLock;

use crate::project::{KEY_PHI_REPORT, SOURCE_PHI, Slide};

/// The key of the pair holding the rules a check ran under.
pub const KEY_RULES: &str = "PHI rules";

/// The rules in force: the field rules' version and the ink rules'.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Current {
    pub rules: String,
    pub ink: String,
}

static CURRENT: RwLock<Option<Current>> = RwLock::new(None);

/// Say which rules are in force.
pub fn set_current(rules: &str, ink: &str) {
    if let Ok(mut c) = CURRENT.write() {
        *c = Some(Current {
            rules: rules.to_owned(),
            ink: ink.to_owned(),
        });
    }
}

/// The rules in force, once someone said.
pub fn current() -> Option<Current> {
    CURRENT.read().ok().and_then(|c| c.clone())
}

/// `2026-12-13.2` (or `2026-12-13.2+site:x`) as a date and a number to
/// compare: the default rules' part, since a site's own file has its own
/// versions. `None` for anything else ("unversioned").
fn rules_key(v: &str) -> Option<(String, u32)> {
    let base = v.split('+').next()?.trim();
    let (date, n) = match base.split_once('.') {
        Some((d, n)) => (d, n.trim().parse().ok()?),
        None => (base, 0),
    };
    is_date(date).then(|| (date.to_owned(), n))
}

/// The date an ink rules string starts with.
fn ink_date(v: &str) -> Option<&str> {
    let d = v.get(..10)?;
    is_date(d).then_some(d)
}

fn is_date(d: &str) -> bool {
    let b = d.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

fn phi_pair<'a>(slide: &'a Slide, key: &str) -> Option<&'a str> {
    slide
        .metadata
        .iter()
        .find(|kv| kv.source == SOURCE_PHI && kv.key == key)
        .map(|kv| kv.value.as_str())
}

/// Why the slide's PHI check is out of date (`checked under PHI rules
/// 2026-12-13.2; the rules are now 2026-12-15.1`), or `None` when it is
/// current, was never run, or its rules can't be told.
pub fn outdated(slide: &Slide) -> Option<String> {
    outdated_under(slide, current().as_ref())
}

/// [`outdated`] against the rules `now` rather than this program's own:
/// a desktop app judges a server's slides by the rules the server checks
/// with, since only the server can check them again. `None` (a server
/// that does not say) counts nothing as stale.
pub fn outdated_under(slide: &Slide, now: Option<&Current>) -> Option<String> {
    let now = now?;
    let report: Option<serde_json::Value> =
        phi_pair(slide, KEY_PHI_REPORT).and_then(|r| serde_json::from_str(r).ok());
    let had = phi_pair(slide, KEY_RULES).map(str::to_owned).or_else(|| {
        report
            .as_ref()
            .and_then(|r| r["rules_version"].as_str().map(str::to_owned))
    });
    if let (Some(had), Some(want)) = (had.as_deref().and_then(rules_key), rules_key(&now.rules))
        && had < want
    {
        return Some(format!(
            "checked under PHI rules {}.{}; the rules are now {}.{}",
            had.0, had.1, want.0, want.1
        ));
    }
    let ink = report
        .as_ref()
        .and_then(|r| r["engines"]["ink"].as_str().map(str::to_owned));
    if let (Some(had), Some(want)) = (ink.as_deref().and_then(ink_date), ink_date(&now.ink))
        && had < want
    {
        return Some(format!(
            "checked under ink rules of {had}; they are now of {want}"
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;

    fn slide(rules: &str, ink: Option<&str>) -> Slide {
        let mut report = serde_json::json!({ "rules_version": rules, "engines": {} });
        if let Some(i) = ink {
            report["engines"]["ink"] = serde_json::json!(i);
        }
        let kv = |k: &str, v: String| KeyValue {
            key: k.into(),
            value: v,
            source: SOURCE_PHI.into(),
        };
        Slide {
            id: "s".into(),
            name: "s.svs".into(),
            metadata: vec![
                kv(KEY_RULES, rules.into()),
                kv(KEY_PHI_REPORT, report.to_string()),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn older_rules_or_ink_make_a_check_stale() {
        assert_eq!(
            rules_key("2026-12-13.2+site:7"),
            Some(("2026-12-13".into(), 2))
        );
        assert_eq!(rules_key("unversioned"), None);
        set_current("2026-12-15.1", "2026-12-15: specks <1 mm");
        let old = outdated(&slide("2026-12-13.2", None)).unwrap();
        assert!(
            old.contains("2026-12-13.2") && old.contains("2026-12-15.1"),
            "{old}"
        );
        assert!(outdated(&slide("2026-12-15.1", None)).is_none());
        assert!(outdated(&slide("2026-12-15.1+site:a", Some("2026-12-15: x"))).is_none());
        assert!(outdated(&slide("2026-12-15.1", Some("2026-12-14: old"))).is_some());
        // Rules it can't read are not stale.
        assert!(outdated(&slide("unversioned", None)).is_none());
        // Judged by a store's own rules: a server on the old rules finds
        // its slide current; one that does not say finds nothing stale.
        let old_rules = Current {
            rules: "2026-12-13.2".into(),
            ink: "2026-12-13: x".into(),
        };
        assert!(outdated_under(&slide("2026-12-13.2", None), Some(&old_rules)).is_none());
        assert!(outdated_under(&slide("2026-12-13.2", None), None).is_none());
        // The sheet says so, and sign-off is refused until it is checked again.
        let s = slide("2026-12-13.2", None);
        let sheet = crate::review_sheet::build(&s, &serde_json::json!({"features": []}));
        assert!(sheet.outdated.is_some());
        let err = crate::review_sheet::sign_off(&sheet, "ann", None, None).unwrap_err();
        assert!(err.contains("check it again"), "{err}");
        let sheet = crate::review_sheet::build_under(
            &s,
            &serde_json::json!({"features": []}),
            Some(&old_rules),
        );
        assert!(sheet.outdated.is_none());
    }
}
