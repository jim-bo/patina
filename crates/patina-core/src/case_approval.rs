//! Approve case: a person signs off every slide of a case in one step.
//!
//! The agent's suggestions still standing on unanswered items are taken as
//! the person's answers, then each slide is signed off exactly as signing
//! it off alone would ([`crate::review_sheet::sign_off`]). It is all or
//! nothing: if any slide cannot be signed off as it stands, nothing is
//! written and every slide in the way is named with its reason. A slide
//! already signed off is left alone.
//!
//! Approving certifies the images as they are, so a slide with anything to
//! remove is refused: it needs its own sign-off and a de-identified copy.
//! So is one an agent put in a risky tier (`look` or `text`,
//! [`crate::review_triage`]): that takes opening it and signing it off.
//! It is a person's step; stores and servers refuse agents.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::project::{ProjectId, ProjectStore, Slide, SlideId, SlideQuery};
use crate::review_sheet::{self as sheet, Pairs, Sheet};
use crate::review_triage::{self, Tier};
use crate::work::{Stage, slide_stage};

/// The pair that marks a sign-off made with the whole case: `true`, or
/// empty when the slide was signed off on its own.
pub const KEY_APPROVED: &str = "review.case_approval";

/// What approving writes on one slide.
#[derive(Debug, Clone, PartialEq)]
pub struct Approved {
    pub slide: String,
    pub name: String,
    /// Suggestions taken as answers.
    pub accepted: usize,
    /// The PHI status it sets.
    pub status: &'static str,
    pub summary: String,
    pub answers: BTreeMap<String, sheet::Answer>,
    /// The review pairs to write, answers included.
    pub pairs: Pairs,
}

/// A slide in the way of approving its case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    pub slide: String,
    pub name: String,
    pub why: String,
}

/// Why the case cannot be approved, in one message.
pub fn refusal(case: &str, blocked: &[Blocked]) -> String {
    let list: Vec<String> = blocked
        .iter()
        .map(|b| format!("{}: {}", b.name, b.why))
        .collect();
    format!(
        "case {case} was not approved and nothing was signed off. {}",
        list.join("; ")
    )
}

/// The case's slides as the store has them now must be the ones the person
/// was shown (`seen`): a slide added since has not been looked at.
pub fn same_slides(case: &str, now: &[Slide], seen: &[String]) -> Result<(), String> {
    if now.is_empty() {
        return Err(format!("no case {case} in this project"));
    }
    if let Some(s) = now.iter().find(|s| !seen.contains(&s.id)) {
        return Err(format!(
            "case {case} has a slide you were not shown, {}: open the case again",
            s.name
        ));
    }
    match seen.iter().find(|id| !now.iter().any(|s| &s.id == *id)) {
        Some(id) => Err(format!(
            "slide {id} is not in case {case} any more: open the case again"
        )),
        None => Ok(()),
    }
}

/// What approving the case would write on each slide not yet signed off,
/// or every slide in the way. `changed` names slides whose file changed
/// since its check, with why.
pub fn plan(
    slides: &[(Slide, Sheet)],
    changed: &BTreeMap<String, String>,
    by: &str,
    at: Option<String>,
    note: Option<String>,
) -> Result<Vec<Approved>, Vec<Blocked>> {
    let (mut out, mut blocked) = (Vec::new(), Vec::new());
    for (s, sh) in slides {
        if sh.signed_off.is_some() {
            continue;
        }
        let one = match changed.get(&s.id) {
            Some(why) => Err(why.clone()),
            None => slide_plan(s, sh, by, at.clone(), note.clone()),
        };
        match one {
            Ok(a) => out.push(a),
            Err(why) => blocked.push(Blocked {
                slide: s.id.clone(),
                name: s.name.clone(),
                why,
            }),
        }
    }
    if blocked.is_empty() {
        Ok(out)
    } else {
        Err(blocked)
    }
}

/// Why this slide would stop its case being approved, if it would. (A
/// file changed since its check is found only on approving.)
pub fn blocker(slide: &Slide, sh: &Sheet) -> Option<String> {
    if sh.signed_off.is_some() {
        return None;
    }
    slide_plan(slide, sh, "", None, None).err()
}

fn slide_plan(
    s: &Slide,
    sh: &Sheet,
    by: &str,
    at: Option<String>,
    note: Option<String>,
) -> Result<Approved, String> {
    // First: without a check there is no sheet, so nothing else that is in
    // the way (a second look, say) can be settled yet.
    if !sh.checked {
        return Err(
            "it has not been checked for PHI: open it and choose Check for PHI first".into(),
        );
    }
    // Someone asked for a closer look at this slide; one key does not
    // answer that.
    match slide_stage(s) {
        Stage::SecondLook => return Err("sent for a second look: sign it off on its own".into()),
        Stage::SentBack => {
            return Err("sent back by its second checker: sign it off on its own".into());
        }
        _ => {}
    }
    // One key passes what looks safe; a slide an agent flagged takes the
    // deliberate step of its own sign-off.
    if let Some(t) = review_triage::of(s).filter(|t| t.tier >= Tier::Look) {
        return Err(format!(
            "an agent flagged it ({}): open it and sign it off on its own",
            t.tier.label()
        ));
    }
    let (answers, accepted) = sheet::accept_suggestions(sh, &sheet::answers(s), None);
    let mut answered = sh.clone();
    for i in &mut answered.items {
        i.answer = answers.get(&i.key).copied();
    }
    if let Some(i) = answered
        .items
        .iter()
        .find(|i| i.answer.is_some_and(sheet::Answer::removes))
    {
        return Err(format!(
            "{} has something to remove: sign it off on its own, then make its de-identified copy",
            i.title
        ));
    }
    let (status, mut pairs) = sheet::sign_off(&answered, by, at, note)?;
    if accepted > 0 {
        pairs.extend(sheet::person_answers(s, &answers, &[]));
    }
    pairs.retain(|(k, _)| k != KEY_APPROVED);
    pairs.push((KEY_APPROVED.to_owned(), "true".to_owned()));
    Ok(Approved {
        slide: s.id.clone(),
        name: s.name.clone(),
        accepted,
        status,
        summary: answered.outcome().summary,
        answers,
        pairs,
    })
}

/// The case's slides with their sheets, checked against the ones the
/// person was shown.
pub async fn load(
    store: &dyn ProjectStore,
    project: &ProjectId,
    case: &str,
    seen: &[SlideId],
) -> crate::Result<Vec<(Slide, Sheet)>> {
    let all = store.query_slides(project, &SlideQuery::default()).await?;
    let now = crate::work::review_slides(all, case);
    same_slides(case, &now, seen).map_err(crate::PatinaError::Forbidden)?;
    let mut out = Vec::with_capacity(now.len());
    for s in now {
        out.push(sheet::load(store, project, &s.id).await?);
    }
    Ok(out)
}

/// The reply every store gives: what was signed off, and how many slides
/// were signed off already.
pub fn reply(case: &str, done: &[Approved], total: usize) -> Value {
    json!({
        "case": case,
        "signed": done.len(),
        "already_signed_off": total - done.len(),
        "accepted": done.iter().map(|a| a.accepted).sum::<usize>(),
        "slides": done.iter().map(|a| json!({
            "slide": a.slide,
            "name": a.name,
            "phi": a.status,
            "accepted": a.accepted,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;
    use crate::review;

    fn pair(source: &str, key: &str, value: String) -> KeyValue {
        KeyValue {
            key: key.into(),
            value,
            source: source.into(),
        }
    }

    /// A checked slide with one questionable field, and what is stored on
    /// it for that field.
    fn slide(id: &str, field: bool, review: &[(&str, Value)]) -> (Slide, Sheet) {
        let findings = if field {
            json!([{"location": "tiff/0/DateTime", "kind": "date", "class": "phi",
                    "confidence": "high", "excerpt": "****", "detector": "rule"}])
        } else {
            json!([])
        };
        let mut s = Slide {
            id: id.into(),
            name: format!("{id}.tif"),
            ..Slide::default()
        };
        s.metadata.push(pair(
            "phi",
            "PHI report",
            json!({"findings": findings}).to_string(),
        ));
        for (k, v) in review {
            let v = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
            s.metadata.push(pair(review::SOURCE, k, v));
        }
        let sh = sheet::build(&s, &json!({}));
        assert!(sh.checked);
        assert_eq!(sh.items.is_empty(), !field, "{:?}", sh.items);
        (s, sh)
    }

    fn key() -> String {
        slide("k", true, &[]).1.items[0].key.clone()
    }

    fn suggested(answer: &str) -> (&'static str, Value) {
        let mut m = serde_json::Map::new();
        m.insert(key(), json!({"answer": answer, "why": "w", "by": "bot"}));
        (sheet::KEY_SUGGESTIONS, Value::Object(m))
    }

    fn answered(answer: &str) -> (&'static str, Value) {
        let mut m = serde_json::Map::new();
        m.insert(key(), json!(answer));
        (sheet::KEY_ITEMS, Value::Object(m))
    }

    fn go(slides: &[(Slide, Sheet)]) -> Result<Vec<Approved>, Vec<Blocked>> {
        plan(slides, &BTreeMap::new(), "ann", None, None)
    }

    #[test]
    fn suggestions_are_taken_and_signed_off_slides_left() {
        let slides = [
            slide("a", false, &[]),
            slide("b", true, &[suggested("keep")]),
            slide("c", false, &[(sheet::KEY_OUTCOME, json!("deidentified"))]),
        ];
        let done = go(&slides).unwrap();
        assert_eq!(done.len(), 2);
        assert_eq!((done[0].accepted, done[1].accepted), (0, 1));
        assert!(done.iter().all(|a| a.status == "deidentified"));
        assert!(done[1].pairs.iter().any(|(k, _)| k == sheet::KEY_ITEMS));
        let r = reply("C", &done, slides.len());
        assert_eq!(
            (&r["signed"], &r["already_signed_off"]),
            (&json!(2), &json!(1))
        );
    }

    #[test]
    fn anything_unsettled_stops_the_whole_case() {
        let clean = slide("ok", false, &[]);
        for (what, bad) in [
            ("answer", slide("x", true, &[])),
            ("unsure", slide("x", true, &[answered("unsure")])),
            ("remove", slide("x", true, &[answered("strip")])),
            ("remove", slide("x", true, &[suggested("strip")])),
            (
                "second look",
                slide("x", false, &[(review::KEY_DECISION, json!("unsure"))]),
            ),
        ] {
            let b = go(&[clean.clone(), bad]).unwrap_err();
            assert_eq!(b.len(), 1);
            assert!(b[0].why.contains(what), "{what}: {}", b[0].why);
            assert!(refusal("C", &b).contains("x.tif"));
        }
        // Unchecked comes first, even on a slide sent for a second look:
        // it has no sheet to be signed off on.
        for review in [vec![], vec![(review::KEY_DECISION, "unsure")]] {
            let mut s = Slide::default();
            for (k, v) in review {
                s.metadata.push(pair(review::SOURCE, k, v.to_owned()));
            }
            let sh = sheet::build(&s, &json!({}));
            let b = go(&[(s, sh)]).unwrap_err();
            assert!(b[0].why.contains("not been checked"), "{}", b[0].why);
        }
        let changed = BTreeMap::from([("ok".to_owned(), "its file changed".to_owned())]);
        let b = plan(&[clean], &changed, "ann", None, None).unwrap_err();
        assert_eq!(b[0].why, "its file changed");
    }

    #[test]
    fn a_slide_an_agent_flagged_needs_its_own_sign_off() {
        let tiered = |t: &str| {
            let call = json!({"tier": t, "why": "w", "agent": "a", "model": "m"});
            slide("x", false, &[(review_triage::KEY_TRIAGE, call)])
        };
        for (tier, ok) in [
            ("none", true),
            ("pen", true),
            ("look", false),
            ("text", false),
        ] {
            let one = tiered(tier);
            assert_eq!(blocker(&one.0, &one.1).is_none(), ok, "{tier}");
            assert_eq!(go(&[one]).is_ok(), ok, "{tier}");
        }
    }

    #[test]
    fn a_persons_own_answer_wins_over_a_suggestion() {
        let s = slide("a", true, &[suggested("strip"), answered("keep")]);
        let done = go(&[s]).unwrap();
        assert_eq!(done[0].accepted, 0);
    }

    #[test]
    fn only_the_slides_shown_can_be_approved() {
        let now = [slide("a", false, &[]).0, slide("b", false, &[]).0];
        let ids = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(same_slides("C", &now, &ids(&["b", "a"])).is_ok());
        let e = same_slides("C", &now, &ids(&["a"])).unwrap_err();
        assert!(e.contains("not shown") && e.contains("b.tif"), "{e}");
        assert!(same_slides("C", &now, &ids(&["a", "b", "z"])).is_err());
        assert!(same_slides("C", &[], &[]).is_err());
    }
}
