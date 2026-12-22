//! An agent's triage calls: before a person reviews a case, an agent looks
//! at every image and leaves how risky each one looks and why, plus a line
//! for the case. See `docs/review.md`.
//!
//! A call is only a note for the reviewer. It answers nothing on the
//! decision sheet ([`crate::review_sheet`]), changes no PHI status and
//! signs nothing off, and it is kept apart from the reviewer's answers.
//!
//! Calls are slide pairs under the `review` source, like suggestions, so
//! they travel with the slide on any store: [`KEY_TRIAGE`] is the slide's
//! own; [`KEY_CASE_TRIAGE`] is the case's, written on each of its slides
//! that is not signed off, because a case has no record of its own. Each
//! says which agent, model and prompt version made it. A slide that is
//! signed off takes no more calls, so what the agent said before the
//! person decided stays on record.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::project::Slide;
use crate::review::pair;
use crate::review_sheet::KEY_OUTCOME;

/// The pair holding a slide's [`SlideTriage`], as JSON.
pub const KEY_TRIAGE: &str = "review.triage";
/// The pair holding its case's [`CaseTriage`], as JSON.
pub const KEY_CASE_TRIAGE: &str = "review.case_triage";

/// Longest reason or summary, in characters.
pub const MAX_TEXT: usize = 500;
/// Longest agent, model or prompt version, in characters.
pub const MAX_NAME: usize = 100;
/// Most slides in one call.
pub const MAX_SLIDES: usize = 200;

/// How risky an image looks, least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// Nothing on the glass that could identify anyone.
    None,
    /// Pen marks with no characters.
    Pen,
    /// Something the agent could not settle.
    Look,
    /// Writing, a label or a sticker.
    Text,
}

impl Tier {
    pub const ALL: [Tier; 4] = [Tier::None, Tier::Pen, Tier::Look, Tier::Text];

    pub fn id(self) -> &'static str {
        match self {
            Tier::None => "none",
            Tier::Pen => "pen",
            Tier::Look => "look",
            Tier::Text => "text",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tier::None => "No risk seen",
            Tier::Pen => "Pen mark",
            Tier::Look => "Look closer",
            Tier::Text => "Writing",
        }
    }

    pub fn parse(s: &str) -> Result<Tier, String> {
        Tier::ALL
            .into_iter()
            .find(|t| t.id() == s)
            .ok_or_else(|| format!("tier is one of {}", Tier::ALL.map(Tier::id).join(", ")))
    }
}

/// Who made a call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Author {
    /// The agent's name.
    pub agent: String,
    /// The model it ran.
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_version: String,
    /// The login it worked under.
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub at: String,
}

impl Author {
    /// "triage-bot (claude-opus-5-6, prompt v3)".
    pub fn describe(&self) -> String {
        if self.prompt_version.is_empty() {
            format!("{} ({})", self.agent, self.model)
        } else {
            format!(
                "{} ({}, prompt {})",
                self.agent, self.model, self.prompt_version
            )
        }
    }
}

/// A slide's call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlideTriage {
    pub tier: Tier,
    pub why: String,
    #[serde(flatten)]
    pub author: Author,
}

/// A case's call. `tier` is what the agent set, if anything; what people
/// are shown is [`case_tier`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseTriage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    pub summary: String,
    #[serde(flatten)]
    pub author: Author,
}

/// A request to record calls: some slides, a case, or both.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// The calls on slides (at most 200).
    #[serde(default)]
    pub slides: Vec<SlideCall>,
    /// The case `summary` (and `case_tier`) are about.
    #[serde(default)]
    pub case: Option<String>,
    /// One line on the case for the reviewer.
    #[serde(default)]
    pub summary: Option<String>,
    /// The case's tier; the riskiest of its slides when left out, and
    /// never shown lower than that.
    #[serde(default)]
    pub case_tier: Option<Tier>,
    pub agent: String,
    pub model: String,
    #[serde(default)]
    pub prompt_version: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SlideCall {
    /// Slide id (or a name unique in the project).
    pub slide: String,
    pub tier: Tier,
    /// One line for the reviewer.
    pub why: String,
}

fn text(what: &str, s: &str, max: usize) -> Result<String, String> {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match s.chars().count() {
        0 => Err(format!("{what} is required")),
        n if n > max => Err(format!("{what} is {n} characters; at most {max}")),
        _ => Ok(s),
    }
}

impl Request {
    /// Check the request and say who is calling.
    pub fn author(&self, by: &str, at: Option<String>) -> Result<Author, String> {
        if self.slides.is_empty() && self.case.is_none() {
            return Err("give slides, or a case with its summary, or both".into());
        }
        if self.slides.len() > MAX_SLIDES {
            return Err(format!("at most {MAX_SLIDES} slides in one call"));
        }
        if self.case.is_some() != self.summary.is_some() {
            return Err("case and summary go together".into());
        }
        if self.case_tier.is_some() && self.case.is_none() {
            return Err("case_tier needs case and summary".into());
        }
        Ok(Author {
            agent: text("agent", &self.agent, MAX_NAME)?,
            model: text("model", &self.model, MAX_NAME)?,
            prompt_version: match &self.prompt_version {
                Some(p) if !p.trim().is_empty() => text("prompt_version", p, MAX_NAME)?,
                _ => String::new(),
            },
            by: by.to_owned(),
            at: at.unwrap_or_default(),
        })
    }

    /// The pairs to write, by slide id. `found` are the slides `slides`
    /// names, in order; `case_slides` every slide of `case`. Nothing is
    /// written unless every part of the request is good.
    pub fn pairs(
        &self,
        author: &Author,
        found: &[Slide],
        case_slides: &[Slide],
    ) -> Result<BTreeMap<String, Vec<(String, String)>>, String> {
        let mut out: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for (call, slide) in self.slides.iter().zip(found) {
            if pair(slide, KEY_OUTCOME).is_some() {
                return Err(format!(
                    "{} is signed off; triage is for slides still in review",
                    slide.name
                ));
            }
            if out.contains_key(&slide.id) {
                return Err(format!("{} is listed twice", slide.name));
            }
            let t = SlideTriage {
                tier: call.tier,
                why: text("why", &call.why, MAX_TEXT)?,
                author: author.clone(),
            };
            out.insert(slide.id.clone(), vec![encode(KEY_TRIAGE, &t)]);
        }
        if let (Some(case), Some(summary)) = (&self.case, &self.summary) {
            let t = CaseTriage {
                tier: self.case_tier,
                summary: text("summary", summary, MAX_TEXT)?,
                author: author.clone(),
            };
            if case_slides.is_empty() {
                return Err(format!("no case {case} in this project"));
            }
            let mut n = 0;
            for s in case_slides {
                if pair(s, KEY_OUTCOME).is_none() {
                    out.entry(s.id.clone())
                        .or_default()
                        .push(encode(KEY_CASE_TRIAGE, &t));
                    n += 1;
                }
            }
            if n == 0 {
                return Err(format!("every slide of case {case} is signed off"));
            }
        }
        Ok(out)
    }
}

fn encode<T: Serialize>(key: &str, v: &T) -> (String, String) {
    (key.to_owned(), serde_json::to_string(v).unwrap_or_default())
}

/// The slide's call, if an agent made one.
pub fn of(slide: &Slide) -> Option<SlideTriage> {
    serde_json::from_str(pair(slide, KEY_TRIAGE)?).ok()
}

/// The case's call as this slide carries it.
pub fn case_on(slide: &Slide) -> Option<CaseTriage> {
    serde_json::from_str(pair(slide, KEY_CASE_TRIAGE)?).ok()
}

/// The newest call on a case, from its slides.
pub fn case_call<'a>(slides: impl IntoIterator<Item = &'a Slide>) -> Option<CaseTriage> {
    slides
        .into_iter()
        .filter_map(case_on)
        .max_by(|a, b| a.author.at.cmp(&b.author.at))
}

/// The tier to show for a case: the riskiest of its slides' tiers and the
/// one set for the case, so a case never looks safer than its slides.
pub fn case_tier(
    call: Option<&CaseTriage>,
    slides: impl IntoIterator<Item = Tier>,
) -> Option<Tier> {
    slides.into_iter().chain(call.and_then(|c| c.tier)).max()
}

/// `s` in at most `max` characters, cut with an ellipsis.
pub fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// Add the slide's calls to its decision sheet's JSON.
pub fn add_to_sheet(sheet: &mut Value, slide: &Slide) {
    if let Some(t) = of(slide) {
        sheet["triage"] = json!(t);
    }
    if let Some(t) = case_on(slide) {
        sheet["case_triage"] = json!(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;
    use crate::review::SOURCE;

    fn slide(id: &str, pairs: &[(String, String)]) -> Slide {
        Slide {
            id: id.into(),
            name: format!("{id}.svs"),
            metadata: pairs
                .iter()
                .map(|(k, v)| KeyValue {
                    key: k.clone(),
                    value: v.clone(),
                    source: SOURCE.into(),
                })
                .collect(),
            ..Slide::default()
        }
    }

    fn request(v: Value) -> Request {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn calls_are_kept_on_the_slides_with_who_made_them() {
        let r = request(json!({
            "slides": [{"slide": "a", "tier": "pen", "why": " a ring,\n no characters "}],
            "case": "C1", "summary": "One ring", "case_tier": "none",
            "agent": "bot", "model": "m1", "prompt_version": "v3"
        }));
        let by = r
            .author("alice", Some("2026-12-22T00:00:00Z".into()))
            .unwrap();
        assert_eq!(by.describe(), "bot (m1, prompt v3)");
        let (a, b) = (slide("a", &[]), slide("b", &[]));
        let out = r
            .pairs(&by, std::slice::from_ref(&a), &[a.clone(), b])
            .unwrap();
        let (a, b) = (slide("a", &out["a"]), slide("b", &out["b"]));
        let t = of(&a).unwrap();
        assert_eq!(
            (t.tier, t.why.as_str()),
            (Tier::Pen, "a ring, no characters")
        );
        assert_eq!(t.author.by, "alice");
        assert!(of(&b).is_none());
        let c = case_call([&a, &b]).unwrap();
        assert_eq!(c.summary, "One ring");
        // Set lower than its slides: the slides win.
        assert_eq!(case_tier(Some(&c), [Tier::Pen]), Some(Tier::Pen));
        assert_eq!(case_tier(None, []), None);
        assert_eq!(shorten("One ring", 5), "One…");
        let mut sheet = json!({});
        add_to_sheet(&mut sheet, &a);
        assert_eq!(sheet["triage"]["tier"], "pen");
        assert_eq!(sheet["case_triage"]["model"], "m1");
    }

    #[test]
    fn signed_off_slides_keep_what_was_said_before() {
        let signed = slide("a", &[(KEY_OUTCOME.into(), "deidentified".into())]);
        let open = slide("b", &[]);
        let r = request(
            json!({"slides": [{"slide": "a", "tier": "none", "why": "x"}], "agent": "b", "model": "m"}),
        );
        let by = r.author("alice", None).unwrap();
        assert!(
            r.pairs(&by, std::slice::from_ref(&signed), &[])
                .unwrap_err()
                .contains("signed off")
        );
        let r = request(json!({"case": "C", "summary": "s", "agent": "b", "model": "m"}));
        let out = r.pairs(&by, &[], &[signed.clone(), open]).unwrap();
        assert_eq!(out.keys().collect::<Vec<_>>(), ["b"]);
        assert!(r.pairs(&by, &[], &[signed]).is_err());
    }

    #[test]
    fn incomplete_requests_are_refused() {
        for v in [
            json!({"agent": "b", "model": "m"}),
            json!({"case": "C", "agent": "b", "model": "m"}),
            json!({"case": "C", "summary": "s", "agent": "b", "model": " "}),
        ] {
            assert!(request(v.clone()).author("a", None).is_err(), "{v}");
        }
        assert!(Tier::parse("clean").is_err());
    }
}
