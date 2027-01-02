//! The PHI decision sheet: a slide's PHI check report turned into the
//! questions a reviewer answers, one per finding, and the sign-off that
//! turns those answers into the slide's PHI status.
//!
//! The sheet has four sections, in the order a reviewer works:
//!
//! 1. **Metadata**: each flagged field. Strip it from a shared copy, or keep
//!    it (a claim that it identifies no one).
//! 2. **Label** and 3. **Macro**: drop, keep, or (macro) crop to tissue.
//!    Other associated images join section 3.
//! 4. **Marks on the slide**: each box the check drew (and each box an
//!    outside detector imported): writing to redact, a pen mark to keep, or
//!    not ink at all.
//!
//! Every item can also be answered *unsure*, which keeps the slide from
//! being signed off and sends it to a second look.
//!
//! Answers are kept as one slide pair, [`KEY_ITEMS`] (a JSON object from
//! item key to answer id) under the `review` source, so they travel with the
//! slide like every other review pair, on any [`crate::project::ProjectStore`].
//! Sign-off ([`sign_off`]) is refused until every item has an answer and
//! none is unsure; it then says which PHI status the slide gets:
//!
//! - any answer that removes something (strip, drop, crop, redact):
//!   `contains_phi`, and the slide needs a de-identified copy;
//! - otherwise `deidentified`: the signer certifies the slide as it stands.
//!
//! Only a person signs off; agents and scripts may read the sheet and
//! answer nothing. The desktop app and the server both build the sheet with
//! [`build`] and check a sign-off with [`sign_off`], so they cannot drift.
//! See `docs/review.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::project::{KEY_PHI_REPORT, ProjectId, ProjectStore, SOURCE_PHI, Slide, SlideId};
use crate::review::{self, CANDIDATE_CLASS, Decision, class_of};
use crate::review_triage::Tier;

/// The pair holding the reviewer's answers: a JSON object from item key to
/// answer id.
pub const KEY_ITEMS: &str = "review.items";
/// The pair holding the outcome of a sign-off: `contains_phi` or
/// `deidentified`.
pub const KEY_OUTCOME: &str = "review.outcome";
/// `needed` when the signed-off slide needs a de-identified copy.
pub const KEY_COPY: &str = "review.copy";
/// A second check of a signed-off slide: `confirmed` or `sent_back` (empty
/// once the slide is signed off again).
pub const KEY_SECOND: &str = "review.second_check";
pub const KEY_SECOND_BY: &str = "review.second_by";
pub const KEY_SECOND_AT: &str = "review.second_at";
pub const KEY_SECOND_NOTE: &str = "review.second_note";
/// What a copy would leave out as it was signed: the [`CopyPlan`] of the
/// sign-off, as JSON. A copy is only made while the sheet still says this.
pub const KEY_SIGNED_PLAN: &str = "review.signed_plan";
/// Every sign-off of the slide that a person withdrew, as JSON, oldest
/// first ([`Withdrawal`]). Later sign-offs leave it as it is.
pub const KEY_WITHDRAWN: &str = "review.withdrawn";
/// On a de-identified copy, whose sign-off it shows: [`SIGN_OFF_CARRIED`]
/// for the one its original had, or [`SIGN_OFF_OWN`] once a person signs the
/// copy itself off.
pub const KEY_COPY_SIGN_OFF: &str = "review.copy_sign_off";
pub const SIGN_OFF_CARRIED: &str = "carried";
pub const SIGN_OFF_OWN: &str = "own";
/// On a de-identified copy, who signed its original off, and when.
pub const KEY_COPY_SIGNED_BY: &str = "review.copy_signed_by";
pub const KEY_COPY_SIGNED_AT: &str = "review.copy_signed_at";
/// On a de-identified copy that is not to be shared any more, why:
/// [`COPY_REPLACED`] or [`COPY_ENDED`]. It says nothing of its original.
pub const KEY_COPY_OUT_OF_DATE: &str = "review.copy_out_of_date";
/// A newer copy was made.
pub const COPY_REPLACED: &str = "replaced";
/// The sign-off it was made from ended.
pub const COPY_ENDED: &str = "sign_off_ended";
/// On a de-identified copy, the answers nobody gave on it: a JSON object
/// from item key to [`AnswerFrom`]. Answers not named are a person's.
pub const KEY_ANSWERS_FROM: &str = "review.answers_from";
/// The status a sent-back slide goes back to.
pub const SENT_BACK_STATUS: &str = "flagged";

/// The sheet's sections, in working order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Metadata,
    Label,
    Macro,
    Marks,
}

impl Section {
    pub const ALL: [Section; 4] = [
        Section::Metadata,
        Section::Label,
        Section::Macro,
        Section::Marks,
    ];

    pub fn number(self) -> usize {
        self as usize + 1
    }

    pub fn title(self) -> &'static str {
        match self {
            Section::Metadata => "Metadata",
            Section::Label => "Label image",
            Section::Macro => "Macro and other images",
            Section::Marks => "Marks on the slide",
        }
    }

    /// The question the section asks, shown under its title.
    pub fn question(self) -> &'static str {
        match self {
            Section::Metadata => "Should each flagged field be removed from a shared copy?",
            Section::Label => "Does the label identify anyone?",
            Section::Macro => "Does the image show the label, writing or anything identifying?",
            Section::Marks => {
                "Is each mark writing that could identify someone, or a pathologist's pen mark?"
            }
        }
    }

    /// One or two sentences of guidance, shown under the question.
    pub fn guidance(self) -> &'static str {
        match self {
            Section::Metadata => {
                "Stripping is always safe. Keeping a field is a claim that it identifies no one: \
                 dates, accession numbers, names and device serials usually count."
            }
            Section::Label => {
                "Names, dates, accession and record numbers, and barcodes that encode them are \
                 PHI. A stain name or block number alone is not."
            }
            Section::Macro => {
                "The macro often shows the label at one end. Crop to tissue keeps the overview \
                 and loses the label; drop removes the image."
            }
            Section::Marks => {
                "Circles, dots and arrows are pen marks. Letters or numbers, even partial ones, \
                 are writing. Draw a Redact region if the writing runs past the box."
            }
        }
    }

    /// What the section says when it has no items.
    pub fn empty(self) -> &'static str {
        match self {
            Section::Metadata => "No flagged fields",
            Section::Label => "No label image, or nothing read on it",
            Section::Macro => "No macro image, or nothing read on it",
            Section::Marks => "No writing or ink found on the slide",
        }
    }
}

/// An answer to one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// Metadata: remove the field from a shared copy.
    Strip,
    /// Metadata or image: keep it; it identifies no one.
    Keep,
    /// Image: leave it out of a shared copy.
    Drop,
    /// Macro: keep only the part showing tissue.
    Crop,
    /// Mark: writing; redact it.
    Redact,
    /// Mark: a pathologist's pen mark; keep it.
    PenMark,
    /// Mark: not ink at all (dust, fold, tissue).
    Dismiss,
    /// Needs a second look.
    Unsure,
}

impl Answer {
    pub const ALL: [Answer; 8] = [
        Answer::Strip,
        Answer::Keep,
        Answer::Drop,
        Answer::Crop,
        Answer::Redact,
        Answer::PenMark,
        Answer::Dismiss,
        Answer::Unsure,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Answer::Strip => "strip",
            Answer::Keep => "keep",
            Answer::Drop => "drop",
            Answer::Crop => "crop",
            Answer::Redact => "redact",
            Answer::PenMark => "pen_mark",
            Answer::Dismiss => "dismiss",
            Answer::Unsure => "unsure",
        }
    }

    pub fn parse(s: &str) -> Option<Answer> {
        Answer::ALL.into_iter().find(|a| a.id() == s)
    }

    /// The button text, for an item in `section`.
    pub fn label(self, section: Section) -> &'static str {
        match (self, section) {
            (Answer::Strip, _) => "PHI: strip",
            (Answer::Keep, Section::Metadata) => "Not PHI: keep",
            (Answer::Keep, _) => "No PHI: keep",
            (Answer::Drop, _) => "Has PHI: drop",
            (Answer::Crop, _) => "Crop to tissue",
            (Answer::Redact, _) => "Writing: redact",
            (Answer::PenMark, _) => "Pen mark: keep",
            (Answer::Dismiss, _) => "Not ink: dismiss",
            (Answer::Unsure, _) => "Unsure",
        }
    }

    /// Short past-tense form for a summary chip.
    pub fn short(self) -> &'static str {
        match self {
            Answer::Strip => "strip",
            Answer::Keep => "keep",
            Answer::Drop => "drop",
            Answer::Crop => "crop",
            Answer::Redact => "redact",
            Answer::PenMark => "pen mark",
            Answer::Dismiss => "dismissed",
            Answer::Unsure => "unsure",
        }
    }

    /// Does this answer say something identifying must be removed?
    pub fn removes(self) -> bool {
        matches!(
            self,
            Answer::Strip | Answer::Drop | Answer::Crop | Answer::Redact
        )
    }
}

/// Where an answer on a de-identified copy came from, when no person gave
/// it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerFrom {
    /// The reviewer gave it on the original, and it came with the copy.
    Original,
    /// Patina filled it in: the original's check had not flagged the field,
    /// so nobody was asked about it.
    Patina,
    /// The copy was made before copies kept this, so it can't be told.
    Unrecorded,
}

impl AnswerFrom {
    /// In words, under the item.
    pub fn text(self) -> &'static str {
        match self {
            AnswerFrom::Original => "Answered on the original slide, not on this copy",
            AnswerFrom::Patina => {
                "Filled in by Patina where the original slide's sheet had not asked"
            }
            AnswerFrom::Unrecorded => {
                "Not recorded whether a person gave this answer or it came with the copy"
            }
        }
    }
}

/// One question on the sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Stable key the answer is kept under: `field:<location>`,
    /// `image:<name>` or `mark:<box id>`.
    pub key: String,
    pub section: Section,
    /// What it is, in plain words ("Filename", "Label", "Possible writing").
    pub title: String,
    /// Why it was raised, in plain words.
    pub reason: String,
    /// The masked value or text read, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    /// The field's real value, for the person reviewing only: filled in
    /// by [`Sheet::reveal`], never by [`build`], so agents, logs and the
    /// stored report only ever see the masked excerpt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Where the check found it, and with which rule: shown on request.
    pub details: String,
    /// Other fields this one question covers (`field:` items only): the
    /// same kind of finding in the same format, such as an Aperio
    /// description's Date and Time. The answer applies to all of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    /// The box on the slide, for marks: the annotation's id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotation: Option<String>,
    /// The answers this item takes, in button order.
    pub choices: Vec<Answer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
    /// Where the answer came from, when no person gave it on this slide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_from: Option<AnswerFrom>,
    /// An agent's suggested answer, for the person to accept or overrule
    /// ([`suggest`]). Never an answer itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Suggestion>,
}

/// An agent's suggested answer to one item, with its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub answer: Answer,
    /// Why, in the agent's words (shown to the reviewer).
    #[serde(default)]
    pub why: String,
    /// Who suggested it (the agent's login).
    #[serde(default)]
    pub by: String,
}

impl Item {
    /// The inventory locations a `field:` item answers for: its own, then
    /// those it groups ([`Item::also`]). Empty for other items.
    pub fn locations(&self) -> Vec<&str> {
        match self.key.strip_prefix("field:") {
            Some(loc) => std::iter::once(loc)
                .chain(self.also.iter().map(String::as_str))
                .collect(),
            None => Vec::new(),
        }
    }

    /// "4.2": its section's number and its place in the section.
    pub fn number(&self, sheet: &Sheet) -> String {
        let n = sheet
            .items
            .iter()
            .filter(|i| i.section == self.section)
            .position(|i| i.key == self.key)
            .map_or(0, |p| p + 1);
        format!("{}.{n}", self.section.number())
    }
}

/// The whole sheet for one slide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    /// The slide has a PHI check report. Without one there is nothing to
    /// review and nothing to sign off.
    pub checked: bool,
    /// When the report was made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    pub items: Vec<Item>,
    /// The sign-off already recorded, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_off: Option<SignedOff>,
    /// Why the PHI check is out of date (made under older rules), while
    /// the slide is not signed off: it is checked again before sign-off
    /// ([`crate::phi_rules`]). Answers given so far stay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outdated: Option<String>,
    /// Why the sign-off doesn't cover what a copy would leave out now:
    /// no copy is made until the slide is signed off again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_again: Option<String>,
    /// The sign-offs that were withdrawn, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdrawn: Vec<Withdrawal>,
    /// What a copy would leave out, going by the answers so far.
    #[serde(skip)]
    pub plan: CopyPlan,
    /// How risky an agent's triage found the slide ([`crate::review_triage`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_tier: Option<Tier>,
    /// For a de-identified copy, how it came to be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<CopyOrigin>,
}

/// How a de-identified copy came to be. It names no slide, so that the copy
/// says nothing about its original.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CopyOrigin {
    /// Who signed the original off, and when; None for a copy made before
    /// copies kept this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_at: Option<String>,
    /// Who made the copy, and when, until a person signs the copy off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub made_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub made_at: Option<String>,
    /// A person signed the copy itself off since.
    pub signed_itself: bool,
    /// Why the copy is out of date and not to be shared, if it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_date: Option<String>,
}

/// Why this de-identified copy is out of date and not to be shared, if it is.
pub fn copy_out_of_date(slide: &Slide) -> Option<&'static str> {
    if !crate::work::is_copy(slide) {
        return None;
    }
    match review::pair(slide, KEY_COPY_OUT_OF_DATE)? {
        "" => None,
        COPY_REPLACED => Some("A newer copy was made after this one."),
        _ => Some("The sign-off this copy was made from no longer stands."),
    }
}

/// Mark the copy made from `original` as out of date, and any copy made from
/// that one. The copy `original` names may be gone: then there is nothing to
/// mark.
pub async fn outdate_copies(
    store: &dyn ProjectStore,
    project: &ProjectId,
    original: &Slide,
    why: &str,
) -> crate::Result<()> {
    let named = |s: &Slide| {
        review::pair(s, KEY_COPY_SLIDE)
            .filter(|c| !c.is_empty())
            .map(str::to_owned)
    };
    let mut seen = vec![original.id.clone()];
    let mut next = named(original);
    while let Some(id) = next.take().filter(|id| !seen.contains(id)) {
        let Ok(copy) = store.get_slide(project, &id).await else {
            break;
        };
        // The id can be another slide's in a project that was put together
        // from others: only a copy is marked.
        if !crate::work::is_copy(&copy) {
            break;
        }
        store
            .set_metadata(
                project,
                std::slice::from_ref(&id),
                review::SOURCE,
                &[(KEY_COPY_OUT_OF_DATE.to_owned(), why.to_owned())],
            )
            .await?;
        next = named(&copy);
        seen.push(id);
    }
    Ok(())
}

/// How the slide came to be, when it is a de-identified copy.
pub fn copy_origin(slide: &Slide) -> Option<CopyOrigin> {
    if !crate::work::is_copy(slide) {
        return None;
    }
    let own = |k: &str| {
        review::pair(slide, k)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let signed_itself = review::pair(slide, KEY_COPY_SIGN_OFF) == Some(SIGN_OFF_OWN);
    Some(CopyOrigin {
        signed_by: own(KEY_COPY_SIGNED_BY),
        signed_at: own(KEY_COPY_SIGNED_AT),
        made_by: own(review::KEY_BY).filter(|_| !signed_itself),
        made_at: own(review::KEY_AT).filter(|_| !signed_itself),
        signed_itself,
        out_of_date: copy_out_of_date(slide).map(str::to_owned),
    })
}

impl CopyOrigin {
    /// "Copied from a slide signed off by ann on 2026-12-28. Copy made by
    /// bob on 2026-12-28."
    pub fn text(&self) -> String {
        let who = |by: &Option<String>, at: &Option<String>| {
            let mut t = String::new();
            if let Some(by) = by {
                t += &format!(" by {by}");
            }
            if let Some(day) = at.as_deref().and_then(|a| a.get(..10)) {
                t += &format!(" on {day}");
            }
            t
        };
        let mut t = format!(
            "Copied from a slide signed off{}.",
            who(&self.signed_by, &self.signed_at)
        );
        let made = who(&self.made_by, &self.made_at);
        if !made.is_empty() {
            t += &format!(" Copy made{made}.");
        }
        t
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignedOff {
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// A sign-off that a person withdrew: both steps, who took each and why.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Withdrawal {
    /// The PHI status the sign-off set.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_at: Option<String>,
    /// Who had confirmed it in a second check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_by: Option<String>,
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub reason: String,
}

impl Withdrawal {
    /// "Signed off by ann on 2026-12-28, withdrawn by bob on 2026-12-29."
    pub fn text(&self) -> String {
        let on = |at: &Option<String>| {
            let day = at.as_deref().and_then(|a| a.get(..10));
            day.map(|d| format!(" on {d}")).unwrap_or_default()
        };
        let signer = self.signed_by.as_ref();
        let signer = signer.map(|b| format!(" by {b}")).unwrap_or_default();
        let checked = self.confirmed_by.as_ref();
        let checked = checked
            .map(|b| format!(", confirmed by {b}"))
            .unwrap_or_default();
        format!(
            "Signed off{signer}{}{checked}, withdrawn by {}{}.",
            on(&self.signed_at),
            self.by,
            on(&self.at)
        )
    }
}

/// The sign-offs of `slide` that were withdrawn, oldest first.
pub fn withdrawals(slide: &Slide) -> Vec<Withdrawal> {
    review::pair(slide, KEY_WITHDRAWN)
        .and_then(|v| serde_json::from_str(v).ok())
        .unwrap_or_default()
}

/// What the answers so far add up to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub total: usize,
    pub answered: usize,
    /// Of those, the ones no person gave on this slide (see [`AnswerFrom`]).
    #[serde(default)]
    pub not_by_person: usize,
    pub unsure: usize,
    /// Unanswered items with an agent's suggestion waiting.
    #[serde(default)]
    pub suggested: usize,
    /// Something must be removed before the slide is shared.
    pub contains_phi: bool,
    /// The PHI status a sign-off would set, once every item is answered.
    pub status: &'static str,
    /// In words: "contains PHI: a de-identified copy will strip 3 metadata
    /// fields, drop the label and redact 1 region".
    pub summary: String,
}

impl Sheet {
    pub fn section(&self, s: Section) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(move |i| i.section == s)
    }

    /// This sheet with `answers` in place of its own, none of which marks
    /// anything new to black out.
    pub fn with_answers(&self, answers: &BTreeMap<String, Answer>) -> Sheet {
        let mut out = self.clone();
        for i in &mut out.items {
            i.answer = answers.get(&i.key).copied();
        }
        out.plan = plan_of(answers.clone(), &out.items, out.plan.redact);
        out
    }

    pub fn item(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.key == key)
    }

    /// The first item without an answer, in working order.
    pub fn next_open(&self) -> Option<&Item> {
        self.items.iter().find(|i| i.answer.is_none())
    }

    /// How far the sheet is, for its progress bar and each section's last
    /// line. Answers nobody gave here are not called answered.
    pub fn progress<'a>(items: impl IntoIterator<Item = &'a Item>) -> String {
        let (mut total, mut answered, mut here) = (0, 0, 0);
        for i in items {
            total += 1;
            answered += usize::from(i.answer.is_some());
            here += usize::from(i.answer.is_some() && i.answer_from.is_none());
        }
        let what = if here == answered {
            "answered"
        } else {
            "filled in"
        };
        format!("{answered} of {total} {what}")
    }

    /// Who filled in a copy's answers, in a line under the progress bar.
    /// None when every answer was given on this slide.
    pub fn filled_in_by(&self) -> Option<String> {
        let count = |from: Option<AnswerFrom>| {
            let of = |i: &&Item| i.answer.is_some() && i.answer_from == from;
            self.items.iter().filter(of).count()
        };
        let parts: Vec<String> = [
            (count(Some(AnswerFrom::Original)), "from the original slide"),
            (count(Some(AnswerFrom::Patina)), "by Patina"),
            (count(Some(AnswerFrom::Unrecorded)), "not recorded by whom"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
        if parts.is_empty() {
            return None;
        }
        let here = match count(None) {
            0 => "none answered here".to_owned(),
            n => format!("{n} answered here"),
        };
        Some(format!("{}, {here}.", parts.join(", ")))
    }

    pub fn outcome(&self) -> Outcome {
        let total = self.items.len();
        let answered = self.items.iter().filter(|i| i.answer.is_some()).count();
        let unsure = self
            .items
            .iter()
            .filter(|i| i.answer == Some(Answer::Unsure))
            .count();
        let count = |section: Section, a: Answer| {
            self.section(section)
                .filter(|i| i.answer == Some(a))
                .count()
        };
        let mut parts = Vec::new();
        let fields: usize = self
            .section(Section::Metadata)
            .filter(|i| i.answer == Some(Answer::Strip))
            .map(|i| 1 + i.also.len())
            .sum();
        if fields > 0 {
            parts.push(format!("strip {}", plural(fields, "metadata field")));
        }
        for i in self
            .items
            .iter()
            .filter(|i| matches!(i.section, Section::Label | Section::Macro))
        {
            match i.answer {
                Some(Answer::Drop) => parts.push(format!("drop the {}", i.title.to_lowercase())),
                Some(Answer::Crop) => {
                    parts.push(format!("crop the {} to tissue", i.title.to_lowercase()));
                }
                _ => {}
            }
        }
        let regions = count(Section::Marks, Answer::Redact);
        if regions > 0 {
            parts.push(format!("redact {}", plural(regions, "region")));
        }
        let contains_phi = !parts.is_empty();
        let summary = if !self.checked {
            "Not checked for PHI yet: run the PHI check first.".to_owned()
        } else if contains_phi {
            format!(
                "Contains PHI. A de-identified copy will {}.",
                join_and(&parts)
            )
        } else if let Some(why) = self.copy.as_ref().and_then(|c| c.out_of_date.as_deref()) {
            format!("Out of date, don't share. {why}")
        } else if answered == total && self.copy.as_ref().is_some_and(|c| !c.signed_itself) {
            "Nothing left to answer. The copy was checked for PHI when it was made.".to_owned()
        } else if total == 0 && self.agent_tier.is_some_and(|t| t >= Tier::Look) {
            "The check found nothing, but an agent flagged this slide: look at it before you sign off."
                .to_owned()
        } else if total == 0 {
            "The check found nothing. Signing off certifies the slide as it stands.".to_owned()
        } else if answered < total {
            format!(
                "Not decided yet: {} still to answer.",
                plural(total - answered, "item")
            )
        } else {
            "No PHI so far. Signing off certifies the slide as it stands.".to_owned()
        };
        let suggested = self
            .items
            .iter()
            .filter(|i| i.answer.is_none() && i.suggestion.is_some())
            .count();
        let not_by_person = self
            .items
            .iter()
            .filter(|i| i.answer.is_some() && i.answer_from.is_some())
            .count();
        Outcome {
            total,
            answered,
            not_by_person,
            unsure,
            suggested,
            contains_phi,
            status: if contains_phi {
                "contains_phi"
            } else {
                "deidentified"
            },
            summary,
        }
    }

    /// The slide-level review decision the answers imply, so the queue's
    /// counts, filters and CSV keep working: writing redacted is `text`,
    /// any pen mark kept is `pen-mark`, otherwise `clear`; any unsure item
    /// is `unsure`.
    pub fn decision(&self) -> Decision {
        let marks: Vec<Answer> = self
            .section(Section::Marks)
            .filter_map(|i| i.answer)
            .collect();
        if self.items.iter().any(|i| i.answer == Some(Answer::Unsure)) {
            Decision::Unsure
        } else if marks.contains(&Answer::Redact) {
            Decision::Text
        } else if marks.contains(&Answer::PenMark) {
            Decision::PenMark
        } else {
            Decision::Clear
        }
    }

    /// Put the real values of metadata fields on their items, for the
    /// person reviewing: `values` maps a field's location (as the report
    /// names it) to its text. Agents never get a revealed sheet.
    pub fn reveal(&mut self, values: &BTreeMap<String, String>) {
        for i in &mut self.items {
            let found: Vec<String> = i
                .locations()
                .iter()
                .filter_map(|l| values.get(*l).cloned())
                .collect();
            if !found.is_empty() {
                i.value = Some(found.join(" · "));
            }
        }
    }

    /// JSON for agents and the server's routes: the sheet, each item's
    /// number, and the outcome.
    pub fn to_json(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if let Some(items) = v["items"].as_array_mut() {
            for (j, i) in self.items.iter().enumerate() {
                items[j]["number"] = json!(i.number(self));
            }
        }
        v["outcome"] = serde_json::to_value(self.outcome()).unwrap_or_default();
        v
    }
}

fn plural(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

fn join_and(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

// The parts of a stored PHI report the sheet reads. The report is
// `patina_phi::Report`; core reads it as data so that every store can
// build a sheet without the checker.
#[derive(Deserialize)]
struct StoredReport {
    #[serde(default)]
    checked_at: Option<String>,
    #[serde(default)]
    findings: Vec<StoredFinding>,
    #[serde(default)]
    regions: Vec<StoredRegion>,
}

#[derive(Deserialize)]
struct StoredFinding {
    location: String,
    kind: String,
    #[serde(default)]
    excerpt: Option<String>,
    #[serde(default)]
    rule: Option<String>,
    #[serde(default)]
    repeats: Option<u32>,
}

#[derive(Deserialize)]
struct StoredRegion {
    image: String,
    kind: String,
    #[serde(default)]
    excerpt: String,
}

/// The reviewer's answers stored on a slide, by item key.
pub fn answers(slide: &Slide) -> BTreeMap<String, Answer> {
    review::pair(slide, KEY_ITEMS)
        .and_then(|v| serde_json::from_str::<BTreeMap<String, String>>(v).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| Some((k, Answer::parse(&v)?)))
        .collect()
}

/// The answers on a de-identified copy that no person gave there, by item
/// key ([`KEY_ANSWERS_FROM`]).
pub fn answers_from(slide: &Slide) -> BTreeMap<String, AnswerFrom> {
    if !crate::work::is_copy(slide) {
        return BTreeMap::new();
    }
    match review::pair(slide, KEY_ANSWERS_FROM) {
        Some(v) => serde_json::from_str(v).unwrap_or_default(),
        // Made before copies kept this.
        None => answers(slide)
            .into_keys()
            .map(|k| (k, AnswerFrom::Unrecorded))
            .collect(),
    }
}

/// The pair that stores where answers came from.
pub fn answers_from_pair(from: &BTreeMap<String, AnswerFrom>) -> (String, String) {
    (
        KEY_ANSWERS_FROM.to_owned(),
        serde_json::to_string(from).unwrap_or_default(),
    )
}

/// The pairs that store the answers a person gave on `slide`: `new` is all
/// of them, `given` the items just answered. On a de-identified copy those
/// are the person's from now on.
pub fn person_answers(slide: &Slide, new: &BTreeMap<String, Answer>, given: &[&str]) -> Pairs {
    let mut pairs = vec![answers_pair(new)];
    if crate::work::is_copy(slide) {
        let old = answers(slide);
        let mut from = answers_from(slide);
        from.retain(|k, _| !given.contains(&k.as_str()) && new.get(k) == old.get(k));
        pairs.push(answers_from_pair(&from));
    }
    pairs
}

/// The pair holding agents' suggested answers: a JSON object from item
/// key to [`Suggestion`].
pub const KEY_SUGGESTIONS: &str = "review.suggestions";

/// The suggestions stored on a slide, by item key.
pub fn suggestions(slide: &Slide) -> BTreeMap<String, Suggestion> {
    review::pair(slide, KEY_SUGGESTIONS)
        .and_then(|v| serde_json::from_str(v).ok())
        .unwrap_or_default()
}

/// The pair that stores `suggestions`.
pub fn suggestions_pair(suggestions: &BTreeMap<String, Suggestion>) -> (String, String) {
    (
        KEY_SUGGESTIONS.to_owned(),
        serde_json::to_string(suggestions).unwrap_or_default(),
    )
}

/// Record an agent's suggested answers (`answer` None clears one), checking
/// each item exists and takes the answer. A suggestion is only that: the
/// person accepts it ([`accept_suggestions`]) or answers otherwise, and a
/// signed-off slide takes none. Returns the new suggestions.
pub fn suggest(
    sheet: &Sheet,
    stored: &BTreeMap<String, Suggestion>,
    given: &[(String, Option<Answer>, String)],
    by: &str,
) -> Result<BTreeMap<String, Suggestion>, String> {
    if !sheet.checked {
        return Err("this slide has not been checked for PHI yet; nothing to suggest".into());
    }
    if sheet.signed_off.is_some() {
        return Err("this slide is signed off; suggestions are for slides still in review".into());
    }
    let mut out = stored.clone();
    for (key, answer, why) in given {
        let item = sheet
            .item(key)
            .ok_or_else(|| format!("no item {key:?} on this slide's sheet"))?;
        match answer {
            Some(a) if !item.choices.contains(a) => {
                return Err(format!(
                    "{} takes {}",
                    item.title,
                    item.choices
                        .iter()
                        .map(|c| c.id())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            Some(a) => {
                out.insert(
                    key.clone(),
                    Suggestion {
                        answer: *a,
                        why: why.trim().chars().take(500).collect(),
                        by: by.to_owned(),
                    },
                );
            }
            None => {
                out.remove(key);
            }
        }
    }
    Ok(out)
}

/// A person accepts suggestions: each unanswered item with a suggestion
/// (only those in `keys`, when given) takes the suggested answer. Answers
/// already given stay. Returns the new answers and how many were taken.
pub fn accept_suggestions(
    sheet: &Sheet,
    stored: &BTreeMap<String, Answer>,
    keys: Option<&[String]>,
) -> (BTreeMap<String, Answer>, usize) {
    let mut out = stored.clone();
    let mut n = 0;
    for i in &sheet.items {
        if keys.is_some_and(|k| !k.contains(&i.key)) || out.contains_key(&i.key) {
            continue;
        }
        if let Some(s) = &i.suggestion {
            out.insert(i.key.clone(), s.answer);
            n += 1;
        }
    }
    (out, n)
}

/// Whether a slide can be signed off with no questions asked: checked
/// under the current rules, never signed off, and its check found
/// nothing, so the sheet has no items, and no agent's triage saw anything
/// on it either. These are what a person may sign
/// off together ("sign off clean slides"); a slide with any item is
/// signed off on its own, after its sheet is answered.
pub fn clean(sheet: &Sheet) -> bool {
    sheet.checked
        && sheet.outdated.is_none()
        && sheet.signed_off.is_none()
        && sheet.items.is_empty()
        && sheet.withdrawn.is_empty()
        && sheet.agent_tier.is_none_or(|t| t == Tier::None)
}

/// Why a slide is not [`clean`], in a few words (empty when it is).
pub fn not_clean_reason(sheet: &Sheet) -> &'static str {
    if !sheet.checked {
        "not checked for PHI yet"
    } else if sheet.signed_off.is_some() {
        "already signed off"
    } else if sheet.outdated.is_some() {
        "checked under older rules: check it again"
    } else if !sheet.items.is_empty() {
        "its check found something: answer its sheet and sign it off on its own"
    } else if !sheet.withdrawn.is_empty() {
        "a sign-off of it was withdrawn: look at it and sign it off on its own"
    } else if sheet.agent_tier.is_some_and(|t| t != Tier::None) {
        "an agent's triage saw something on it: look at it and sign it off on its own"
    } else {
        ""
    }
}

/// The pair that stores `answers`.
pub fn answers_pair(answers: &BTreeMap<String, Answer>) -> (String, String) {
    let m: BTreeMap<&str, &str> = answers.iter().map(|(k, a)| (k.as_str(), a.id())).collect();
    (
        KEY_ITEMS.to_owned(),
        serde_json::to_string(&m).unwrap_or_default(),
    )
}

fn stored_report(slide: &Slide) -> Option<StoredReport> {
    let mut pairs = slide.metadata.iter();
    let kv = pairs.find(|kv| kv.source == SOURCE_PHI && kv.key == KEY_PHI_REPORT)?;
    serde_json::from_str(&kv.value).ok()
}

/// Build the sheet for `slide` from its stored PHI report and answers.
/// `features` is the slide's annotations as a GeoJSON FeatureCollection:
/// `Candidate` boxes imported from an outside detector become marks too.
pub fn build(slide: &Slide, features: &Value) -> Sheet {
    build_under(slide, features, crate::phi_rules::current().as_ref())
}

/// [`build`], judging whether the check is out of date by the rules
/// `rules` (those of the store that checks the slide; `None` when it does
/// not say) rather than this program's own.
pub fn build_under(
    slide: &Slide,
    features: &Value,
    rules: Option<&crate::phi_rules::Current>,
) -> Sheet {
    let report = stored_report(slide);
    let given = answers(slide);
    let from = answers_from(slide);
    let copy = copy_origin(slide);
    let carried = copy.as_ref().is_some_and(|c| !c.signed_itself);
    let signed_off = review::pair(slide, KEY_OUTCOME).map(|o| SignedOff {
        outcome: o.to_owned(),
        // On a copy nobody signed off itself, these are who made it and when.
        by: review::pair(slide, review::KEY_BY)
            .filter(|_| !carried)
            .map(str::to_owned),
        at: review::pair(slide, review::KEY_AT)
            .filter(|_| !carried)
            .map(str::to_owned),
    });
    let Some(report) = report else {
        let plan = plan_now(slide, features, &[]);
        let sign_again = signed_off
            .as_ref()
            .and_then(|_| not_as_signed(slide, &plan))
            .map(str::to_owned);
        return Sheet {
            checked: false,
            checked_at: None,
            items: Vec::new(),
            signed_off,
            outdated: None,
            sign_again,
            withdrawn: withdrawals(slide),
            plan,
            agent_tier: None,
            copy,
        };
    };
    let mut items = Vec::new();

    // Images: one item per associated image, gathering what was read on it.
    let mut images: BTreeMap<String, Vec<&StoredFinding>> = BTreeMap::new();
    for f in &report.findings {
        if let Some(rest) = f.location.strip_prefix("image/") {
            let name = rest.split('/').next().unwrap_or(rest);
            // Writing on the overview is the slide itself: the marks below.
            if name != "overview" {
                images.entry(name.to_owned()).or_default().push(f);
            }
        }
    }
    // Label first, then macro, then the rest by name.
    let mut names: Vec<&String> = images.keys().collect();
    names.sort_by_key(|n| (image_rank(n), (*n).clone()));
    for name in names {
        let found = &images[name];
        let section = if name == "label" {
            Section::Label
        } else {
            Section::Macro
        };
        let read: Vec<&str> = found.iter().filter_map(|f| f.excerpt.as_deref()).collect();
        let barcode = found.iter().any(|f| f.location.contains("/barcode["));
        let reason = match (read.is_empty(), barcode) {
            (_, true) => "A barcode was decoded on it; barcodes often encode an accession number.",
            (false, false) => "Text was read on it.",
            (true, false) => {
                "It may hold writing that could not be read (no OCR, or nothing legible)."
            }
        };
        let mut choices = vec![Answer::Drop, Answer::Keep];
        if name == "macro" {
            choices.insert(1, Answer::Crop);
        }
        choices.push(Answer::Unsure);
        let key = format!("image:{name}");
        items.push(Item {
            value: None,
            answer: given.get(&key).copied(),
            key,
            section,
            title: capitalise(name),
            reason: reason.to_owned(),
            excerpt: (!read.is_empty()).then(|| read.join(" · ")),
            details: found
                .iter()
                .map(|f| format!("{} ({})", f.location, f.kind))
                .collect::<Vec<_>>()
                .join("; "),
            also: Vec::new(),
            annotation: None,
            choices,
            answer_from: None,
            suggestion: None,
        });
    }

    // Metadata: one item per kind of finding in each format (an Aperio
    // description's Date and Time are one question, its scanner fields
    // another), so a slide that is all scanner header asks a handful of
    // questions rather than one per field. Fields no rule knows, or that
    // could not be read, each stay a question of their own.
    let mut groups: BTreeMap<(String, String), usize> = BTreeMap::new();
    for f in report
        .findings
        .iter()
        .filter(|f| !f.location.starts_with("image/"))
    {
        let key = format!("field:{}", f.location);
        if items
            .iter()
            .any(|i: &Item| i.key == key || i.also.contains(&f.location))
        {
            continue;
        }
        let format = f.location.split('/').next().unwrap_or_default().to_owned();
        let group = (format, f.kind.clone());
        let alone = matches!(f.kind.as_str(), "unclassified" | "unreadable");
        let mut details = f.location.clone();
        if let Some(r) = &f.rule {
            details += &format!(" · rule {r}");
        }
        if let Some(n) = f.repeats.filter(|&n| n > 1) {
            details += &format!(" · in {n} places");
        }
        if !alone && let Some(&at) = groups.get(&group) {
            let item = &mut items[at];
            item.also.push(f.location.clone());
            let titles: Vec<String> = item.locations().iter().map(|l| field_title(l)).collect();
            item.title = join_and(&titles);
            if let Some(x) = &f.excerpt {
                item.excerpt = Some(match item.excerpt.take() {
                    Some(had) => format!("{had} · {x}"),
                    None => x.clone(),
                });
            }
            item.details += &format!("; {details}");
            continue;
        }
        if !alone {
            groups.insert(group, items.len());
        }
        items.push(Item {
            value: None,
            answer: given.get(&key).copied(),
            key,
            section: Section::Metadata,
            title: field_title(&f.location),
            reason: match field_note(&f.location) {
                Some(n) => format!("{} {n}", reason(&f.kind)),
                None => reason(&f.kind).to_owned(),
            },
            excerpt: f.excerpt.clone(),
            details,
            also: Vec::new(),
            annotation: None,
            choices: vec![Answer::Strip, Answer::Keep, Answer::Unsure],
            answer_from: None,
            suggestion: None,
        });
    }
    items.sort_by_key(|i| i.section);

    // A multichannel slide the ink pass could not judge has no boxes, so the
    // whole slide is the question. No redact answer: with no box there would
    // be nothing to black out.
    if let Some(f) = report
        .findings
        .iter()
        .find(|f| f.location == crate::phi_triage::OVERVIEW_UNREAD)
    {
        let key = "mark:slide".to_owned();
        items.push(Item {
            value: None,
            answer: given.get(&key).copied(),
            key,
            section: Section::Marks,
            title: "Ink could not be ruled out".to_owned(),
            reason: "The check can't say whether there is ink on this slide: its channels \
                     could not be read, or its tissue varies too much for ink to stand out. \
                     Look over the whole slide, and draw a Redact region round any writing \
                     before answering."
                .to_owned(),
            excerpt: None,
            details: format!("{} ({})", f.location, f.kind),
            also: Vec::new(),
            annotation: None,
            choices: vec![Answer::Keep, Answer::Unsure],
            answer_from: None,
            suggestion: None,
        });
    }

    // Marks: the check's boxes, numbered as `patina_phi::record` ids them,
    // then boxes imported from other detectors.
    for (n, r) in report
        .regions
        .iter()
        .filter(|r| r.image == "slide")
        .enumerate()
    {
        let id = format!("phi-{n}");
        let key = format!("mark:{id}");
        let (title, reason) = if r.kind == "ink" {
            (
                "Pen mark",
                "A pen mark (a line, dot, ring or arrow) was found here; it is \
                 too simple to hold writing, and no text was read in it.",
            )
        } else if r.kind == "writing" {
            (
                "Possible writing",
                "Marks the size and shape of letters or digits were found \
                 here; no text was read in them.",
            )
        } else {
            ("Possible writing", "Text was read in marker ink here.")
        };
        items.push(Item {
            value: None,
            answer: given.get(&key).copied(),
            key,
            section: Section::Marks,
            title: title.to_owned(),
            reason: reason.to_owned(),
            excerpt: (!r.excerpt.is_empty() && r.kind == "text").then(|| r.excerpt.clone()),
            details: format!("Patina PHI check, box {id}"),
            also: Vec::new(),
            annotation: Some(id),
            choices: mark_choices(),
            answer_from: None,
            suggestion: None,
        });
    }
    for f in features["features"].as_array().into_iter().flatten() {
        if class_of(f) != Some(CANDIDATE_CLASS) || f["properties"].get("phi").is_some() {
            continue;
        }
        let Some(id) = feature_id(f) else { continue };
        let key = format!("mark:{id}");
        if items.iter().any(|i| i.key == key) {
            continue;
        }
        let name = f["properties"]["name"].as_str().unwrap_or_default();
        items.push(Item {
            value: None,
            answer: given.get(&key).copied(),
            key,
            section: Section::Marks,
            title: "Area marked for review".to_owned(),
            reason: "A person, an agent or an outside detector marked this area; Patina's own check did not."
                .to_owned(),
            excerpt: (!name.is_empty()).then(|| name.to_owned()),
            details: format!("Imported Candidate box {id}"),
            also: Vec::new(),
            annotation: Some(id),
            choices: mark_choices(),
            answer_from: None,
            suggestion: None,
        });
    }

    let suggested = suggestions(slide);
    for i in &mut items {
        i.suggestion = suggested.get(&i.key).cloned();
        i.answer_from = from.get(&i.key).copied();
        // A question over several fields is Patina's answer if any is.
        if i.locations()
            .iter()
            .any(|l| from.get(&format!("field:{l}")) == Some(&AnswerFrom::Patina))
            && i.answer_from.is_some()
        {
            i.answer_from = Some(AnswerFrom::Patina);
        }
    }
    let outdated = signed_off
        .is_none()
        .then(|| crate::phi_rules::outdated_under(slide, rules))
        .flatten();
    let plan = plan_now(slide, features, &items);
    let sign_again = signed_off
        .as_ref()
        .and_then(|_| not_as_signed(slide, &plan))
        .map(str::to_owned);
    Sheet {
        checked: true,
        checked_at: report.checked_at,
        items,
        signed_off,
        outdated,
        sign_again,
        withdrawn: withdrawals(slide),
        plan,
        agent_tier: crate::review_triage::of(slide).map(|t| t.tier),
        copy,
    }
}

fn mark_choices() -> Vec<Answer> {
    vec![
        Answer::Redact,
        Answer::PenMark,
        Answer::Dismiss,
        Answer::Unsure,
    ]
}

/// A GeoJSON feature's id, as Patina and QuPath write it.
pub fn feature_id(f: &Value) -> Option<String> {
    match &f["id"] {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn image_rank(name: &str) -> u8 {
    match name {
        "label" => 0,
        "macro" => 1,
        _ => 2,
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// A field's name for people: the last part of its location.
fn field_title(location: &str) -> String {
    match location {
        "name" => return "File name".to_owned(),
        l if l.starts_with("path/") => return "Folder name".to_owned(),
        _ => {}
    }
    // A field split out of a description or property list keeps its whole
    // key ("S/N" is one key, not a path).
    if let Some((_, key)) = location.split_once("/aperio/") {
        return key.to_owned();
    }
    // Original metadata in OME-XML (Bio-Formats, and Patina's own copies):
    // the key whole, and a TIFF tag by its name.
    if let Some(key) = location
        .split_once("OriginalMetadata[")
        .and_then(|(_, k)| k.strip_suffix(']'))
    {
        if let Some(t) = key.strip_prefix("TIFF tag ").and_then(|t| t.parse().ok())
            && let (Some(n), at) = tag_title(t)
        {
            return format!("{n} ({at})");
        }
        return key.to_owned();
    }
    if let Some((head, key)) = location.split_once("/kv/") {
        return match tiff_tag(head).map(tag_title) {
            Some((Some(n), _)) => format!("{key} ({n})"),
            Some((None, at)) => format!("{key} ({at})"),
            None => key.to_owned(),
        };
    }
    if let Some(t) = tiff_tag(location) {
        let (name, at) = tag_title(t);
        return match name {
            Some(n) => format!("{n} ({at})"),
            None => at,
        };
    }
    location.rsplit('/').next().unwrap_or(location).to_owned()
}

/// The tag number of a location that is exactly `tiff/ifd[n]/tag T`.
fn tiff_tag(location: &str) -> Option<u32> {
    let rest = location.strip_prefix("tiff/")?;
    let (_, tag) = rest.split_once("/tag ")?;
    tag.parse().ok()
}

/// A TIFF tag's plain name, if known, and where it comes from.
fn tag_title(tag: u32) -> (Option<&'static str>, String) {
    let name = match tag {
        269 => Some("Document name"),
        270 => Some("Image description"),
        271 => Some("Scanner make"),
        272 => Some("Scanner model"),
        285 => Some("Page name"),
        305 => Some("Software"),
        306 => Some("Scan date and time"),
        315 => Some("Operator"),
        316 => Some("Host computer"),
        33432 => Some("Copyright"),
        // Hamamatsu NDPI.
        65420 => Some("NDPI file format"),
        65421 => Some("Magnification"),
        65427 => Some("Slide label text"),
        65428 => Some("Authentication code"),
        65442 => Some("Scanner serial number"),
        65448 => Some("Firmware version"),
        65449 => Some("Scanner properties"),
        _ => None,
    };
    let at = if (65420..=65500).contains(&tag) {
        format!("Hamamatsu tag {tag}")
    } else if tag >= 32768 {
        format!("Vendor private tag {tag}")
    } else {
        format!("TIFF tag {tag}")
    };
    (name, at)
}

/// A note for fields whose meaning Patina does not know.
fn field_note(location: &str) -> Option<&'static str> {
    let t = tiff_tag(location)?;
    (tag_title(t).0.is_none() && t >= 32768)
        .then_some("A scanner maker's private field; Patina does not know what it holds, so look at the value.")
}

/// Why a finding of this kind was raised, in plain words.
pub fn reason(kind: &str) -> &'static str {
    match kind {
        "date" => "A date. Dates more precise than the year count as identifiers.",
        "accession" => "Looks like a surgical pathology accession number.",
        "mrn" => "Looks like a medical record number.",
        "ssn" => "Looks like a US social security number.",
        "phone" => "Looks like a phone number.",
        "email" => "Looks like an e-mail address.",
        "patient" | "person" | "name" => "A field that holds a person's name.",
        "identifier" | "specimen" | "study" | "procedure" => {
            "An identifier field (patient, specimen, study or accession)."
        }
        "device" => "A scanner or device serial number. Many protocols strip these.",
        "place" => "A place or institution name.",
        "barcode" => "A barcode value; barcodes often encode an accession number.",
        "unclassified" => "No rule knows this field, so it is flagged until someone decides.",
        "unreadable" => "A field the check could not read.",
        k if k.starts_with("site:") => "Matches a pattern your site added.",
        k if k.ends_with("-field") || k == "field" || k == "original-metadata" => {
            "A free-text field from the scanner that may hold names or numbers."
        }
        _ => "The PHI check's rules treat this field as possibly identifying.",
    }
}

/// What kinds of thing the slide's PHI check found and where, in short words
/// ("a date, in the file's metadata"), for places that show no decision
/// sheet. Never a value, not even masked, nor a field's name or a site's own
/// pattern.
pub fn found(slide: &Slide) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in stored_report(slide).iter().flat_map(|r| &r.findings) {
        let what = match f.kind.as_str() {
            "date" => "a date",
            "accession" => "what looks like an accession number",
            "mrn" => "what looks like a medical record number",
            "ssn" => "what looks like a social security number",
            "phone" => "what looks like a phone number",
            "email" => "what looks like an e-mail address",
            "patient" | "person" | "name" => "a field for a person's name",
            "identifier" | "specimen" | "study" | "procedure" => "a field for an identifier",
            "device" => "a serial number of a device",
            "place" => "a place or institution",
            "unclassified" => "a field that no rule knows",
            "unreadable" => "a field that could not be read",
            k if k.ends_with("-field") || k == "field" || k == "original-metadata" => {
                "free text from the scanner"
            }
            _ => "something that may identify a person",
        };
        let part = f.location.strip_prefix("image/");
        let said = match part.map(|p| p.split_once('/').unwrap_or((p, ""))) {
            Some(("overview", "")) => {
                "ink on the slide could not be ruled out: look over all of it".to_owned()
            }
            Some(("overview", at)) if at.starts_with("ink") => "a pen mark on the slide".to_owned(),
            Some(("overview", _)) => "possible writing on the slide".to_owned(),
            Some((image, at)) => {
                let image = match image {
                    "label" => "the label image",
                    "macro" => "the macro image",
                    _ => "another image in the file",
                };
                match at {
                    "" => format!("{image}, which may show writing"),
                    at if at.starts_with("barcode") => format!("a barcode on {image}"),
                    _ => format!("writing on {image}"),
                }
            }
            None if f.location == "name" => format!("{what}, in the file name"),
            None if f.location.starts_with("path/") => format!("{what}, in a folder name"),
            None => format!("{what}, in the file's metadata"),
        };
        if !out.contains(&said) {
            out.push(said);
        }
    }
    out
}

/// Set `answer` for `key`, checking that the item exists and takes it.
/// Returns the new answers.
pub fn answer(
    sheet: &Sheet,
    stored: &BTreeMap<String, Answer>,
    key: &str,
    answer: Option<Answer>,
) -> Result<BTreeMap<String, Answer>, String> {
    let item = sheet
        .item(key)
        .ok_or_else(|| format!("no item {key:?} on this slide's sheet"))?;
    let mut out = stored.clone();
    match answer {
        Some(a) if !item.choices.contains(&a) => {
            return Err(format!(
                "{} takes {}",
                item.title,
                item.choices
                    .iter()
                    .map(|c| c.id())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        Some(a) => {
            out.insert(key.to_owned(), a);
        }
        None => {
            out.remove(key);
        }
    }
    Ok(out)
}

/// Key-value pairs to write under the `review` source.
pub type Pairs = Vec<(String, String)>;

/// Check that `sheet` can be signed off and return the PHI status it sets
/// and the review pairs to write. Refused while any item is unanswered or
/// unsure, and for a slide the PHI check has not seen.
pub fn sign_off(
    sheet: &Sheet,
    by: &str,
    at: Option<String>,
    note: Option<String>,
) -> Result<(&'static str, Pairs), String> {
    if !sheet.checked {
        return Err("this slide has not been checked for PHI; check it first".into());
    }
    if let Some(why) = &sheet.outdated {
        return Err(format!(
            "this slide was {why}: check it again before signing off; the answers so far are kept"
        ));
    }
    let o = sheet.outcome();
    if o.unsure > 0 {
        return Err(format!(
            "{} unsure: send the slide for a second look instead",
            plural(o.unsure, "item is"),
        )
        .replace("items is", "items are"));
    }
    if o.answered < o.total {
        return Err(format!(
            "{} still need{} an answer",
            plural(o.total - o.answered, "item"),
            if o.total - o.answered == 1 { "s" } else { "" }
        ));
    }
    let mut pairs = review::decision_pairs(sheet.decision(), by, at, note);
    pairs.push((KEY_OUTCOME.to_owned(), o.status.to_owned()));
    pairs.push((
        KEY_COPY.to_owned(),
        if o.contains_phi { "needed" } else { "" }.to_owned(),
    ));
    if sheet.copy.is_some() {
        pairs.push((KEY_COPY_SIGN_OFF.to_owned(), SIGN_OFF_OWN.to_owned()));
    }
    pairs.push(signed_plan_pair(&sheet.plan));
    // A new sign-off starts any second check afresh.
    pairs.push((KEY_SECOND.to_owned(), String::new()));
    pairs.push((crate::case_approval::KEY_APPROVED.to_owned(), String::new()));
    Ok((o.status, pairs))
}

/// A second checker's verdict on a signed-off slide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The answers and the sign-off stand.
    Confirm,
    /// Back to the reviewer: the sign-off is withdrawn, the slide's PHI
    /// status goes back to `flagged`, and the note says why.
    SendBack,
}

impl Verdict {
    pub fn parse(s: &str) -> Option<Verdict> {
        match s {
            "confirm" | "confirmed" => Some(Verdict::Confirm),
            "send_back" | "send-back" | "sent_back" => Some(Verdict::SendBack),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Verdict::Confirm => "confirmed",
            Verdict::SendBack => "sent_back",
        }
    }
}

/// A second check: verdict, by whom, when and the note.
pub type SecondCheck<'a> = (Verdict, Option<&'a str>, Option<&'a str>, Option<&'a str>);

/// The slide's second check so far.
pub fn second_check_of(slide: &Slide) -> Option<SecondCheck<'_>> {
    let v = review::pair(slide, KEY_SECOND).and_then(Verdict::parse)?;
    Some((
        v,
        review::pair(slide, KEY_SECOND_BY),
        review::pair(slide, KEY_SECOND_AT),
        review::pair(slide, KEY_SECOND_NOTE),
    ))
}

/// Why the sheet can't be confirmed by a second check yet, with how much is
/// left: a check covers every question, as a sign-off does.
pub fn unconfirmable(sheet: &Sheet) -> Option<String> {
    let o = sheet.outcome();
    if o.answered < o.total {
        let n = o.total - o.answered;
        return Some(format!(
            "{} still need{} an answer",
            plural(n, "question"),
            if n == 1 { "s" } else { "" }
        ));
    }
    (o.unsure > 0).then(|| {
        format!(
            "{} answered unsure: change the answer, or send the slide back",
            if o.unsure == 1 {
                "1 question is".to_owned()
            } else {
                format!("{} questions are", o.unsure)
            }
        )
    })
}

/// What a second check writes: pairs to set, keys to remove and, when it
/// sends the slide back, the PHI status it returns to. Refused unless the
/// slide is signed off, by the person who signed it, with a question on the
/// sheet still open for a confirmation, or with no reason for a send-back.
/// On a copy nobody signed off itself, its maker is the one who can't: who
/// signed the original off may (decided in #773). A copy that is out of date
/// waits for nobody, so it takes no check either.
#[allow(clippy::type_complexity)]
pub fn second_check(
    slide: &Slide,
    sheet: &Sheet,
    by: &str,
    at: Option<String>,
    verdict: Verdict,
    note: Option<String>,
) -> Result<(Pairs, Vec<String>, Option<&'static str>), String> {
    if review::pair(slide, KEY_OUTCOME).is_none() {
        return Err("only a signed-off slide can have a second check".into());
    }
    if let Some(why) = copy_out_of_date(slide) {
        return Err(format!(
            "this de-identified copy is out of date and not to be shared, so it takes no second check. {why}"
        ));
    }
    if review::pair(slide, review::KEY_BY) == Some(by) {
        let carried = sheet.copy.as_ref().is_some_and(|c| !c.signed_itself);
        return Err(format!(
            "a second check is by someone other than the person who {}",
            if carried {
                "made the copy"
            } else {
                "signed it off"
            }
        ));
    }
    if review::pair(slide, KEY_SECOND) == Some(Verdict::Confirm.id()) {
        return Err("this slide's second check is done already".into());
    }
    if verdict == Verdict::Confirm
        && let Some(why) = unconfirmable(sheet)
    {
        return Err(format!("this slide can't be confirmed yet: {why}"));
    }
    let note = note.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
    if verdict == Verdict::SendBack && note.is_none() {
        return Err(
            "say in the note why the slide goes back, so the reviewer knows what to change".into(),
        );
    }
    let mut pairs = vec![
        (KEY_SECOND.to_owned(), verdict.id().to_owned()),
        (KEY_SECOND_BY.to_owned(), by.to_owned()),
        (KEY_SECOND_NOTE.to_owned(), note.unwrap_or_default()),
    ];
    if let Some(at) = at {
        pairs.push((KEY_SECOND_AT.to_owned(), at));
    }
    Ok(match verdict {
        Verdict::Confirm => (pairs, Vec::new(), None),
        Verdict::SendBack => (
            pairs,
            vec![KEY_OUTCOME.to_owned(), KEY_COPY.to_owned()],
            Some(SENT_BACK_STATUS),
        ),
    })
}

/// Whether the general key-value calls of a server may change a pair of
/// `slide` under the review's source: `value` is what they would set, None
/// to remove it. Only the pairs a queue needs, never the record of who
/// signed what: that changes through the review, which checks who may.
/// `by` is the person signed in. A key not named here is refused.
pub fn plain_change(
    slide: &Slide,
    key: &str,
    value: Option<&str>,
    by: &str,
    by_agent: bool,
) -> Result<(), String> {
    use crate::review_triage::{KEY_CASE_TRIAGE, KEY_TRIAGE};
    let open = || review::pair(slide, KEY_OUTCOME).is_none();
    let fine = match key {
        review::KEY_ORDER | review::KEY_NOTE | KEY_SUGGESTIONS | KEY_TRIAGE | KEY_CASE_TRIAGE => {
            true
        }
        review::KEY_BY => open() && value.is_none_or(|v| v == by),
        review::KEY_DECISION | review::KEY_AT => open(),
        KEY_ITEMS => open() && !by_agent,
        _ => false,
    };
    if fine {
        return Ok(());
    }
    Err(format!(
        "{key} is part of a slide's PHI review, which changes only when a person answers, signs off or checks its sheet"
    ))
}

/// Record a second check on `store`: the pairs, and the removal of the
/// sign-off when it sends the slide back. Returns the PHI status to set,
/// if any (the caller sets it, as each store keeps status its own way).
pub async fn write_second_check(
    store: &dyn ProjectStore,
    project: &ProjectId,
    slide: &SlideId,
    by: &str,
    verdict: Verdict,
    note: Option<String>,
) -> crate::Result<Option<&'static str>> {
    let (s, sheet) = load(store, project, slide).await?;
    let (pairs, remove, status) =
        second_check(&s, &sheet, by, crate::time::now_rfc3339(), verdict, note)
            .map_err(crate::PatinaError::Forbidden)?;
    if remove.iter().any(|k| k == KEY_OUTCOME) {
        outdate_copies(store, project, &s, COPY_ENDED).await?;
    }
    store
        .set_metadata(project, std::slice::from_ref(slide), review::SOURCE, &pairs)
        .await?;
    if !remove.is_empty() {
        store
            .remove_metadata(
                project,
                std::slice::from_ref(slide),
                Some(review::SOURCE),
                &remove,
            )
            .await?;
    }
    Ok(status)
}

/// The sheet for one slide of a project, read from `store`.
pub async fn load(
    store: &dyn ProjectStore,
    project: &ProjectId,
    slide: &SlideId,
) -> crate::Result<(Slide, Sheet)> {
    let s = store.get_slide(project, slide).await?;
    let features = store.load_annotations(project, slide).await?.features;
    let sheet = build(&s, &features);
    Ok((s, sheet))
}

/// Check a sign-off against the stored sheet and write its review pairs:
/// the part of [`ProjectStore::sign_off_phi`] every store shares. Returns
/// the PHI status the store must then set.
pub async fn write_sign_off(
    store: &dyn ProjectStore,
    project: &ProjectId,
    slide: &SlideId,
    by: &str,
    note: Option<String>,
) -> crate::Result<&'static str> {
    let (_, sheet) = load(store, project, slide).await?;
    let (status, pairs) = sign_off(&sheet, by, crate::time::now_rfc3339(), note)
        .map_err(crate::PatinaError::Forbidden)?;
    store
        .set_metadata(project, std::slice::from_ref(slide), review::SOURCE, &pairs)
        .await?;
    Ok(status)
}

/// The ids of mark boxes answered `redact`, which an export treats as
/// redaction regions alongside `Redact` annotations.
pub fn redacted_marks(slide: &Slide) -> Vec<String> {
    answers(slide)
        .into_iter()
        .filter(|(k, a)| *a == Answer::Redact && k.starts_with("mark:"))
        .map(|(k, _)| k["mark:".len()..].to_owned())
        .collect()
}

/// What a de-identified copy of a signed-off slide leaves out, from the
/// reviewer's answers: the plan [`patina_phi::deid`] carries out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CopyPlan {
    /// Inventory locations answered `strip`.
    pub strip: Vec<String>,
    /// Inventory locations answered `keep` (a claim they identify no one).
    pub keep: Vec<String>,
    /// Associated images answered `keep`; every other one is left out
    /// (`crop` too, until cropping is built).
    pub keep_images: Vec<String>,
    /// Associated images answered `crop`.
    pub crop_images: Vec<String>,
    /// Regions to black out, `[left, top, right, bottom]` in level-0
    /// pixels: `Redact` annotations and marks answered `redact`.
    pub redact: Vec<[f64; 4]>,
}

/// The pair on the original naming its de-identified copy's slide id.
pub const KEY_COPY_SLIDE: &str = "review.copy_slide";

/// The pair on a de-identified copy counting the regions blacked out in it.
/// Only copies with a blackout have it: each waits for a second check.
pub const KEY_COPY_BLACKOUTS: &str = "review.copy_blackouts";

/// How many regions are blacked out in this de-identified copy (0 for a
/// copy without any, and for a slide that is not a copy).
pub fn copy_blackouts(slide: &Slide) -> usize {
    review::pair(slide, KEY_COPY_BLACKOUTS)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// Does this slide still need a second person's look at its blackouts?
/// True for a copy with any until someone other than its maker confirms it.
pub fn blackouts_unchecked(slide: &Slide) -> bool {
    copy_blackouts(slide) > 0 && review::pair(slide, KEY_SECOND) != Some(Verdict::Confirm.id())
}

/// The other slides of `slide`'s case with nothing marked to black out,
/// when `slide` itself has something: images of the same glass (an ROI cut
/// from the slide) can show the same writing. Only slides that name their
/// case can be matched. `redacted` says whether a slide has regions to
/// black out.
pub fn related_unredacted<'a>(
    slide: &Slide,
    slides: &'a [Slide],
    redacted: impl Fn(&Slide) -> bool,
) -> Vec<&'a Slide> {
    let named = slide
        .metadata
        .iter()
        .any(|kv| kv.key == crate::setup::CASE_KEY && !kv.value.trim().is_empty());
    if !named || !redacted(slide) {
        return Vec::new();
    }
    let case = crate::work::case_of(slide);
    slides
        .iter()
        .filter(|s| {
            s.id != slide.id
                && !crate::work::is_copy(s)
                && crate::work::case_of(s) == case
                && !redacted(s)
        })
        .collect()
}

/// The copy plan for a signed-off slide. Refuses a slide that is not
/// signed off, or that a second checker sent back.
pub fn copy_plan(slide: &Slide, features: &Value) -> Result<CopyPlan, String> {
    if review::pair(slide, KEY_OUTCOME).is_none_or(str::is_empty) {
        return Err(format!(
            "{} is not signed off; answer its decision sheet and sign it off first",
            slide.name
        ));
    }
    if review::pair(slide, KEY_SECOND) == Some(Verdict::SendBack.id()) {
        return Err(format!(
            "{} was sent back by its second checker",
            slide.name
        ));
    }
    let sheet = build(slide, features);
    if let Some(why) = sheet.sign_again {
        return Err(format!("no copy was made of {}: {why}", slide.name));
    }
    Ok(sheet.plan)
}

/// Why the sign-off on `slide` doesn't cover `plan`, if it doesn't.
fn not_as_signed(slide: &Slide, plan: &CopyPlan) -> Option<&'static str> {
    match review::pair(slide, KEY_SIGNED_PLAN) {
        Some(p) if serde_json::from_str(p).is_ok_and(|p| same_plan(&p, plan)) => None,
        Some(p) if !p.is_empty() => {
            Some("its answers or marked areas changed since it was signed off. Sign it off again")
        }
        _ => Some(
            "it was signed off before Patina kept what was signed. Look through its answers and sign it off again",
        ),
    }
}

/// Whether two plans leave out the same. An open slide's boxes are held less
/// exactly than the stored ones, so a pixel's difference is none: a blackout
/// is wider than its box by more.
fn same_plan(a: &CopyPlan, b: &CopyPlan) -> bool {
    let near = |x: &[f64; 4], y: &[f64; 4]| x.iter().zip(y).all(|(x, y)| (x - y).abs() <= 1.0);
    let covered =
        |x: &CopyPlan, y: &CopyPlan| x.redact.iter().all(|r| y.redact.iter().any(|q| near(r, q)));
    let fields = |p: &CopyPlan| CopyPlan {
        redact: Vec::new(),
        ..p.clone()
    };
    fields(a) == fields(b) && a.redact.len() == b.redact.len() && covered(a, b) && covered(b, a)
}

/// The pair keeping what a copy leaves out, as signed.
pub fn signed_plan_pair(plan: &CopyPlan) -> (String, String) {
    (
        KEY_SIGNED_PLAN.to_owned(),
        serde_json::to_string(plan).unwrap_or_default(),
    )
}

/// What a copy of `slide` would leave out, by the answers on it now.
fn plan_now(slide: &Slide, features: &Value, items: &[Item]) -> CopyPlan {
    let mut redact = Vec::new();
    for f in review::slide_redactions(slide, features) {
        let mut b = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        fn walk(v: &Value, b: &mut [f64; 4]) {
            match v.as_array() {
                Some(a) if a.len() >= 2 && a[0].is_number() && a[1].is_number() => {
                    let (x, y) = (a[0].as_f64().unwrap_or(0.0), a[1].as_f64().unwrap_or(0.0));
                    b[0] = b[0].min(x);
                    b[1] = b[1].min(y);
                    b[2] = b[2].max(x);
                    b[3] = b[3].max(y);
                }
                Some(a) => a.iter().for_each(|c| walk(c, b)),
                None => {}
            }
        }
        walk(&f["geometry"]["coordinates"], &mut b);
        if b[0] < b[2] && b[1] < b[3] {
            redact.push(b);
        }
    }
    plan_of(answers(slide), items, redact)
}

/// The plan `given` makes, with the regions `redact` blacked out.
fn plan_of(mut given: BTreeMap<String, Answer>, items: &[Item], redact: Vec<[f64; 4]>) -> CopyPlan {
    let mut plan = CopyPlan {
        redact,
        ..Default::default()
    };
    // A field question that covers several fields answers for each.
    for item in items {
        if let Some(a) = given.get(&item.key).copied() {
            for loc in item.also.iter() {
                given.entry(format!("field:{loc}")).or_insert(a);
            }
        }
    }
    for (k, a) in given {
        if let Some(loc) = k.strip_prefix("field:") {
            match a {
                Answer::Keep => plan.keep.push(loc.to_owned()),
                Answer::Strip => plan.strip.push(loc.to_owned()),
                _ => {}
            }
        } else if let Some(name) = k.strip_prefix("image:") {
            match a {
                Answer::Keep => plan.keep_images.push(name.to_owned()),
                Answer::Crop => plan.crop_images.push(name.to_owned()),
                _ => {}
            }
        }
    }
    plan
}

/// What an answer writes: pairs to set, keys to remove and, when it ends a
/// sign-off, the PHI status the slide returns to.
pub type Answered = (Pairs, Vec<String>, Option<&'static str>);

/// What giving `answer` to `key` writes. A sign-off is for the answers it
/// was given to, so a changed answer ends it, with any second check and case
/// approval. A first answer to a question that came up since leaves the
/// sign-off to its second check (#773). On a copy nobody signed off itself there is no sign-off to end,
/// but a check already done was of the old answers.
pub fn write_of_answer(
    slide: &Slide,
    sheet: &Sheet,
    key: &str,
    given: Option<Answer>,
) -> Result<Answered, String> {
    let old = answers(slide);
    let new = answer(sheet, &old, key, given)?;
    let mut pairs = person_answers(slide, &new, &[key]);
    // A question that came up since the sign-off had no answer to change.
    let changed = old.contains_key(key) && new != old;
    if !changed || sheet.signed_off.is_none() {
        return Ok((pairs, Vec::new(), None));
    }
    let carried = sheet.copy.as_ref().is_some_and(|c| !c.signed_itself);
    if carried {
        pairs.push((KEY_SECOND.to_owned(), String::new()));
        return Ok((pairs, Vec::new(), None));
    }
    Ok((pairs, sign_off_keys(slide), Some(SENT_BACK_STATUS)))
}

/// The pairs that make up the slide's sign-off, with its second check and
/// case approval: what goes when it ends.
fn sign_off_keys(slide: &Slide) -> Vec<String> {
    let ended = [
        KEY_OUTCOME,
        KEY_COPY,
        KEY_SIGNED_PLAN,
        KEY_SECOND,
        KEY_SECOND_BY,
        KEY_SECOND_AT,
        KEY_SECOND_NOTE,
        crate::case_approval::KEY_APPROVED,
        review::KEY_DECISION,
        review::KEY_BY,
        review::KEY_AT,
    ];
    ended
        .into_iter()
        .filter(|k| review::pair(slide, k).is_some())
        .map(str::to_owned)
        .collect()
}

/// What withdrawing the slide's sign-off writes. Anyone who may sign off
/// may withdraw a sign-off, their own or someone else's, and says why. The
/// answers stay, the slide waits for a decision again, and
/// [`KEY_WITHDRAWN`] keeps both steps.
pub fn withdraw(
    slide: &Slide,
    sheet: &Sheet,
    by: &str,
    at: Option<String>,
    reason: &str,
) -> Result<Answered, String> {
    let Some(done) = &sheet.signed_off else {
        return Err("this slide is not signed off, so there is nothing to withdraw".into());
    };
    if sheet.copy.as_ref().is_some_and(|c| !c.signed_itself) {
        return Err(
            "nobody signed off this copy itself: withdraw the sign-off on the slide it was made from"
                .into(),
        );
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("say why the sign-off is withdrawn: the reason stays on the record".into());
    }
    let confirmed = review::pair(slide, KEY_SECOND) == Some(Verdict::Confirm.id());
    let mut all = sheet.withdrawn.clone();
    all.push(Withdrawal {
        outcome: done.outcome.clone(),
        signed_by: done.by.clone(),
        signed_at: done.at.clone(),
        confirmed_by: review::pair(slide, KEY_SECOND_BY)
            .filter(|_| confirmed)
            .map(str::to_owned),
        by: by.to_owned(),
        at,
        reason: reason.to_owned(),
    });
    let record = serde_json::to_string(&all).map_err(|e| e.to_string())?;
    Ok((
        vec![(KEY_WITHDRAWN.to_owned(), record)],
        sign_off_keys(slide),
        Some(SENT_BACK_STATUS),
    ))
}

/// Withdraw the slide's sign-off on `store`. Returns the PHI status to set,
/// as [`write_second_check`] does.
pub async fn write_withdrawal(
    store: &dyn ProjectStore,
    project: &ProjectId,
    slide: &SlideId,
    by: &str,
    reason: &str,
) -> crate::Result<Option<&'static str>> {
    let (s, sheet) = load(store, project, slide).await?;
    let (pairs, ended, status) = withdraw(&s, &sheet, by, crate::time::now_rfc3339(), reason)
        .map_err(crate::PatinaError::Forbidden)?;
    let one = std::slice::from_ref(slide);
    outdate_copies(store, project, &s, COPY_ENDED).await?;
    // The record goes first: no sign-off disappears without one.
    store
        .set_metadata(project, one, review::SOURCE, &pairs)
        .await?;
    store
        .remove_metadata(project, one, Some(review::SOURCE), &ended)
        .await?;
    Ok(status)
}

/// "The answer to Label changed from \"No PHI: keep\" to \"Unsure\"."
fn answer_changed(slide: &Slide, sheet: &Sheet, key: &str, given: Option<Answer>) -> String {
    let item = sheet.items.iter().find(|i| i.key == key);
    let title = item.map_or(key, |i| i.title.as_str());
    let said = |a: Option<Answer>| match (a, item) {
        (Some(a), Some(i)) => format!("\"{}\"", a.label(i.section)),
        (Some(a), None) => format!("\"{}\"", a.short()),
        (None, _) => "none".to_owned(),
    };
    format!(
        "The answer to {title} changed from {} to {}.",
        said(answers(slide).get(key).copied()),
        said(given)
    )
}

/// Record an answer on `store` as `by`, ending the sign-off it changes. Returns the
/// PHI status to set, if any, as [`write_second_check`] does.
pub async fn write_answer(
    store: &dyn ProjectStore,
    project: &ProjectId,
    slide: &SlideId,
    key: &str,
    given: Option<Answer>,
    by: &str,
) -> crate::Result<Option<&'static str>> {
    let (s, sheet) = load(store, project, slide).await?;
    let (mut pairs, ended, status) =
        write_of_answer(&s, &sheet, key, given).map_err(crate::PatinaError::Forbidden)?;
    if status.is_some() {
        // The record says what became of the sign-off, as when a person
        // withdraws it.
        let why = answer_changed(&s, &sheet, key, given);
        let at = crate::time::now_rfc3339();
        let (kept, ..) =
            withdraw(&s, &sheet, by, at, &why).map_err(crate::PatinaError::Forbidden)?;
        pairs.extend(kept);
    }
    let one = std::slice::from_ref(slide);
    // The sign-off goes first: a failure between the two leaves no
    // sign-off on answers it was not given to.
    if !ended.is_empty() {
        outdate_copies(store, project, &s, COPY_ENDED).await?;
        store
            .remove_metadata(project, one, Some(review::SOURCE), &ended)
            .await?;
    }
    store
        .set_metadata(project, one, review::SOURCE, &pairs)
        .await?;
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;

    fn put(s: &mut Slide, pairs: Pairs) {
        for (key, value) in pairs {
            s.metadata.retain(|kv| kv.key != key);
            let source = review::SOURCE.to_owned();
            s.metadata.push(KeyValue { key, value, source });
        }
    }

    /// A slide with one box of writing answered `mark`, signed off, and the
    /// box.
    fn signed(mark: &str) -> (Slide, Value) {
        let report = json!({"findings": [
            {"location": "image/overview/text[0]", "kind": "slide-writing", "severity": "high"},
        ], "regions": [{"image": "slide", "kind": "text", "bbox": [0, 0, 10, 10], "excerpt": ""}]});
        let mut s = slide(report, &[("mark:phi-0", mark)]);
        let boxes = json!({"type": "FeatureCollection", "features": [{
            "type": "Feature", "id": "phi-0",
            "properties": {"classification": {"name": "Candidate"}, "phi": {"kind": "text"}},
            "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]]]},
        }]});
        let sheet = build(&s, &boxes);
        put(&mut s, sign_off(&sheet, "ann", None, None).unwrap().1);
        (s, boxes)
    }

    #[test]
    fn a_changed_answer_ends_the_sign_off() {
        let (mut s, boxes) = signed("redact");
        assert_eq!(copy_plan(&s, &boxes).unwrap().redact.len(), 1);
        let sheet = build(&s, &boxes);
        assert_eq!(sheet.sign_again, None);
        let same = write_of_answer(&s, &sheet, "mark:phi-0", Some(Answer::Redact)).unwrap();
        assert_eq!((same.1.len(), same.2), (0, None));
        for a in [Some(Answer::PenMark), Some(Answer::Unsure), None] {
            let (_, ended, status) = write_of_answer(&s, &sheet, "mark:phi-0", a).unwrap();
            assert_eq!(status, Some(SENT_BACK_STATUS));
            for k in [KEY_OUTCOME, KEY_SIGNED_PLAN, KEY_SECOND, review::KEY_BY] {
                assert!(ended.iter().any(|e| e == k), "{k}");
            }
        }
        // Written past the review, as an earlier version did: no copy.
        put(
            &mut s,
            vec![answers_pair(&BTreeMap::from([(
                "mark:phi-0".to_owned(),
                Answer::PenMark,
            )]))],
        );
        let e = copy_plan(&s, &boxes).unwrap_err();
        assert!(e.contains("changed since it was signed off"), "{e}");
    }

    #[test]
    fn a_withdrawn_sign_off_stays_on_the_record() {
        let (mut s, boxes) = signed("redact");
        let sheet = build(&s, &boxes);
        let e = withdraw(&s, &sheet, "bob", None, "  ").unwrap_err();
        assert!(e.contains("say why"), "{e}");
        put(
            &mut s,
            vec![
                (KEY_SECOND.to_owned(), Verdict::Confirm.id().to_owned()),
                (KEY_SECOND_BY.to_owned(), "cat".to_owned()),
            ],
        );
        for (n, reason) in ["wrong slide", "wrong again"].into_iter().enumerate() {
            let sheet = build(&s, &boxes);
            let at = Some("2026-12-31T10:00:00Z".to_owned());
            let (pairs, ended, status) = withdraw(&s, &sheet, "bob", at, reason).unwrap();
            assert_eq!(status, Some(SENT_BACK_STATUS));
            s.metadata.retain(|kv| !ended.contains(&kv.key));
            put(&mut s, pairs);
            let sheet = build(&s, &boxes);
            assert_eq!(sheet.signed_off, None);
            // The answers stay, and it can be signed off as it is.
            assert_eq!(sheet.outcome().answered, 1);
            assert_eq!(sheet.withdrawn.len(), n + 1);
            assert_eq!(sheet.withdrawn[n].reason, reason);
            assert_eq!(sheet.withdrawn[n].signed_by.as_deref(), Some("ann"));
            assert!(withdraw(&s, &sheet, "bob", None, "x").is_err());
            put(&mut s, sign_off(&sheet, "ann", None, None).unwrap().1);
            assert_eq!(build(&s, &boxes).withdrawn.len(), n + 1);
        }
        let first = &withdrawals(&s)[0];
        assert_eq!(
            first.text(),
            "Signed off by ann, confirmed by cat, withdrawn by bob on 2026-12-31."
        );
        assert_eq!(withdrawals(&s)[1].confirmed_by, None);
    }

    #[test]
    fn a_slide_with_a_withdrawn_sign_off_is_not_signed_off_with_the_clean_ones() {
        let mut s = slide(json!({"findings": [], "regions": []}), &[]);
        let sheet = build(&s, &json!({}));
        assert!(clean(&sheet));
        put(&mut s, sign_off(&sheet, "ann", None, None).unwrap().1);
        let sheet = build(&s, &json!({}));
        let (pairs, ended, _) = withdraw(&s, &sheet, "ann", None, "too fast").unwrap();
        s.metadata.retain(|kv| !ended.contains(&kv.key));
        put(&mut s, pairs);
        let sheet = build(&s, &json!({}));
        assert!(!clean(&sheet));
        assert!(not_clean_reason(&sheet).contains("withdrawn"));
        assert!(sign_off(&sheet, "ann", None, None).is_ok());
    }

    #[test]
    fn a_box_read_less_exactly_is_the_same_box() {
        let (s, mut boxes) = signed("redact");
        boxes["features"][0]["geometry"]["coordinates"] =
            json!([[[0.01, 0], [10, 0], [10, 9.98], [0, 10], [0.01, 0]]]);
        assert_eq!(build(&s, &boxes).sign_again, None);
        assert_eq!(copy_plan(&s, &boxes).unwrap().redact.len(), 1);
    }

    #[test]
    fn a_moved_or_deleted_box_needs_a_new_sign_off() {
        let (mut s, boxes) = signed("redact");
        let mut moved = boxes.clone();
        moved["features"][0]["geometry"]["coordinates"] =
            json!([[[50, 50], [60, 50], [60, 60], [50, 60], [50, 50]]]);
        for now in [moved, json!({"type": "FeatureCollection", "features": []})] {
            let e = copy_plan(&s, &now).unwrap_err();
            assert!(e.contains("Sign it off again"), "{e}");
        }
        // Signed off before what was signed was kept.
        s.metadata.retain(|kv| kv.key != KEY_SIGNED_PLAN);
        let e = copy_plan(&s, &boxes).unwrap_err();
        assert!(e.contains("before Patina kept"), "{e}");
    }

    #[test]
    fn an_answer_on_a_copy_starts_its_second_check_afresh() {
        let (mut s, boxes) = signed("redact");
        put(
            &mut s,
            [
                (crate::work::KEY_COPY_PROFILE, "p"),
                (KEY_COPY_SIGN_OFF, SIGN_OFF_CARRIED),
                (KEY_COPY_BLACKOUTS, "1"),
                (KEY_SECOND, "confirmed"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into(),
        );
        let sheet = build(&s, &boxes);
        let (pairs, ended, status) =
            write_of_answer(&s, &sheet, "mark:phi-0", Some(Answer::PenMark)).unwrap();
        assert_eq!((ended.len(), status), (0, None));
        put(&mut s, pairs);
        assert!(blackouts_unchecked(&s));
    }

    fn slide(report: Value, answers: &[(&str, &str)]) -> Slide {
        let mut s = Slide {
            id: "1".into(),
            name: "S.svs".into(),
            ..Default::default()
        };
        s.metadata.push(KeyValue {
            key: KEY_PHI_REPORT.into(),
            value: report.to_string(),
            source: SOURCE_PHI.into(),
        });
        if !answers.is_empty() {
            let m: BTreeMap<&str, &str> = answers.iter().copied().collect();
            s.metadata.push(KeyValue {
                key: KEY_ITEMS.into(),
                value: serde_json::to_string(&m).unwrap(),
                source: review::SOURCE.into(),
            });
        }
        s
    }

    fn report() -> Value {
        json!({
            "checked_at": "2026-12-14T10:00:00Z",
            "findings": [
                {"location": "tiff/ifd[0]/tag 270/aperio/Date", "kind": "date", "severity": "high", "excerpt": "12/0*/2*", "repeats": 3},
                {"location": "tiff/ifd[0]/tag 270/aperio/Rack", "kind": "unclassified", "severity": "low", "excerpt": "1*"},
                {"location": "image/label/text[0]", "kind": "label-text", "severity": "medium", "excerpt": "J. S****"},
                {"location": "image/label/barcode[0]", "kind": "barcode", "severity": "medium", "excerpt": "S2*-0****"},
                {"location": "image/macro", "kind": "macro-image", "severity": "medium"},
                {"location": "image/overview/text[0]", "kind": "slide-writing", "severity": "high", "excerpt": "S2*"},
                {"location": "image/overview/ink[0]", "kind": "pen-mark", "severity": "medium"},
            ],
            "regions": [
                {"image": "label", "kind": "text", "bbox": [0, 0, 10, 10], "excerpt": "J. S****"},
                {"image": "slide", "kind": "text", "bbox": [0, 0, 10, 10], "excerpt": "S2*"},
                {"image": "slide", "kind": "ink", "bbox": [20, 20, 30, 30], "excerpt": ""},
            ]
        })
    }

    fn features() -> Value {
        json!({"type": "FeatureCollection", "features": [
            {"type": "Feature", "id": "phi-0", "properties": {"classification": {"name": "Candidate"}, "phi": {"kind": "text"}}},
            {"type": "Feature", "id": "a7", "properties": {"name": "dark ink (pilot_detect)", "classification": {"name": "Candidate"}}},
            {"type": "Feature", "id": "a8", "properties": {"classification": {"name": "Redact"}}},
        ]})
    }

    #[test]
    fn what_was_found_is_said_without_its_values() {
        let mut r = report();
        let more = json!([
            {"location": "name", "kind": "accession", "severity": "high", "excerpt": "S2*-0****"},
            {"location": "tiff/ifd[1]/tag 306", "kind": "date", "severity": "high"},
            {"location": "path/2", "kind": "site:Ward names", "severity": "high"},
            {"location": "image/overview", "kind": "overview-unread", "severity": "medium"},
        ]);
        let list = r["findings"].as_array_mut().unwrap();
        list.extend(more.as_array().unwrap().iter().cloned());
        assert_eq!(
            found(&slide(r, &[])),
            [
                "a date, in the file's metadata",
                "a field that no rule knows, in the file's metadata",
                "writing on the label image",
                "a barcode on the label image",
                "the macro image, which may show writing",
                "possible writing on the slide",
                "a pen mark on the slide",
                "what looks like an accession number, in the file name",
                "something that may identify a person, in a folder name",
                "ink on the slide could not be ruled out: look over all of it",
            ]
        );
        assert!(found(&Slide::default()).is_empty());
    }

    #[test]
    fn builds_one_item_per_finding_in_section_order() {
        let sheet = build(&slide(report(), &[]), &features());
        let keys: Vec<&str> = sheet.items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "field:tiff/ifd[0]/tag 270/aperio/Date",
                "field:tiff/ifd[0]/tag 270/aperio/Rack",
                "image:label",
                "image:macro",
                "mark:phi-0",
                "mark:phi-1",
                "mark:a7",
            ]
        );
        let date = &sheet.items[0];
        assert_eq!(date.title, "Date");
        assert!(date.details.contains("in 3 places"));
        let label = sheet.item("image:label").unwrap();
        assert_eq!(label.section, Section::Label);
        assert!(label.reason.contains("barcode"));
        assert_eq!(label.excerpt.as_deref(), Some("J. S**** · S2*-0****"));
        assert!(
            sheet
                .item("image:macro")
                .unwrap()
                .choices
                .contains(&Answer::Crop)
        );
        assert!(!label.choices.contains(&Answer::Crop));
        assert_eq!(
            sheet.item("mark:a7").unwrap().excerpt.as_deref(),
            Some("dark ink (pilot_detect)")
        );
        assert_eq!(sheet.item("mark:phi-1").unwrap().number(&sheet), "4.2");
        assert_eq!(sheet.outcome().answered, 0);
    }

    #[test]
    fn a_slide_that_could_not_be_searched_for_ink_is_a_question() {
        let r = json!({
            "checked_at": "2026-12-22T10:00:00Z",
            "findings": [{"location": "image/overview", "kind": "overview-unread", "severity": "medium"}],
            "regions": []
        });
        let none = json!({"type": "FeatureCollection", "features": []});
        let sheet = build(&slide(r.clone(), &[]), &none);
        let item = sheet.item("mark:slide").unwrap();
        assert_eq!(item.section, Section::Marks);
        assert!(!item.choices.contains(&Answer::Redact));
        assert!(sign_off(&sheet, "alex", None, None).is_err());
        let sheet = build(&slide(r, &[("mark:slide", "keep")]), &none);
        assert_eq!(sheet.decision(), Decision::Clear);
        assert!(sign_off(&sheet, "alex", None, None).is_ok());
    }

    #[test]
    fn sign_off_needs_every_answer_and_no_unsure() {
        let s = slide(
            report(),
            &[("field:tiff/ifd[0]/tag 270/aperio/Date", "strip")],
        );
        let sheet = build(&s, &features());
        let err = sign_off(&sheet, "alex", None, None).unwrap_err();
        assert!(err.contains("6 items still need an answer"), "{err}");

        let all = [
            ("field:tiff/ifd[0]/tag 270/aperio/Date", "strip"),
            ("field:tiff/ifd[0]/tag 270/aperio/Rack", "keep"),
            ("image:label", "drop"),
            ("image:macro", "crop"),
            ("mark:phi-0", "redact"),
            ("mark:phi-1", "pen_mark"),
            ("mark:a7", "unsure"),
        ];
        let sheet = build(&slide(report(), &all), &features());
        assert!(
            sign_off(&sheet, "alex", None, None)
                .unwrap_err()
                .contains("unsure")
        );
        assert_eq!(sheet.decision(), Decision::Unsure);

        let mut all = all;
        all[6].1 = "dismiss";
        let s = slide(report(), &all);
        let sheet = build(&s, &features());
        let o = sheet.outcome();
        assert!(o.contains_phi);
        assert_eq!(
            o.summary,
            "Contains PHI. A de-identified copy will strip 1 metadata field, drop the label, crop the macro to tissue and redact 1 region."
        );
        let (status, pairs) = sign_off(&sheet, "alex", Some("t".into()), None).unwrap();
        assert_eq!(status, "contains_phi");
        assert!(pairs.contains(&(review::KEY_DECISION.into(), "text".into())));
        assert!(pairs.contains(&(KEY_COPY.into(), "needed".into())));
        assert_eq!(redacted_marks(&s), ["phi-0"]);
    }

    /// N5: a TCGA slide's Aperio header gave eight questions, one per
    /// field. Fields of one kind are now one question, and its answer
    /// covers each field in the copy plan.
    #[test]
    fn fields_of_one_kind_are_one_question() {
        let at = |k: &str| format!("tiff/ifd[0]/tag 270/aperio/{k}");
        let f = |k: &str, kind: &str, x: &str| json!({"location": at(k), "kind": kind, "severity": "high", "excerpt": x, "repeats": 2});
        let r = json!({"findings": [
            f("Date", "date", "1*/2*/0*"),
            f("Time", "date", "0*:5*:1*"),
            f("ScanScope ID", "device", "SS1***"),
            f("DSR ID", "device", "AP1***"),
            f("User", "person", "b4*******"),
            f("Filename", "identifier", "6***"),
            f("ImageID", "identifier", "6***"),
            f("Title", "aperio-field", "TCGA-**"),
            {"location": at("Rack"), "kind": "unclassified", "severity": "low", "excerpt": "1*"},
            {"location": at("Slot"), "kind": "unclassified", "severity": "low", "excerpt": "2*"},
        ]});
        let sheet = build(&slide(r.clone(), &[]), &json!({}));
        let titles: Vec<&str> = sheet.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Date and Time",
                "ScanScope ID and DSR ID",
                "User",
                "Filename and ImageID",
                "Title",
                "Rack",
                "Slot"
            ]
        );
        let dates = &sheet.items[0];
        assert_eq!(dates.key, format!("field:{}", at("Date")));
        assert_eq!(dates.also, [at("Time")]);
        assert_eq!(dates.excerpt.as_deref(), Some("1*/2*/0* · 0*:5*:1*"));

        let mut values = BTreeMap::new();
        values.insert(at("Date"), "12/29/09".to_owned());
        values.insert(at("Time"), "09:59:15".to_owned());
        let mut shown = sheet.clone();
        shown.reveal(&values);
        assert_eq!(shown.items[0].value.as_deref(), Some("12/29/09 · 09:59:15"));

        // Strip the dates and the scanner, keep the rest.
        let date_key = format!("field:{}", at("Date"));
        let scanner_key = format!("field:{}", at("ScanScope ID"));
        let mut answers: Vec<(&str, &str)> = sheet
            .items
            .iter()
            .map(|i| (i.key.as_str(), "keep"))
            .collect();
        for a in &mut answers {
            if a.0 == date_key || a.0 == scanner_key {
                a.1 = "strip";
            }
        }
        let mut s = slide(r, &answers);
        let sheet = build(&s, &json!({}));
        let o = sheet.outcome();
        assert_eq!(o.total, 7);
        assert_eq!(
            o.summary,
            "Contains PHI. A de-identified copy will strip 4 metadata fields."
        );
        let (_, pairs) = sign_off(&sheet, "alex", None, None).unwrap();
        for (key, value) in pairs {
            s.metadata.push(KeyValue {
                key,
                value,
                source: review::SOURCE.into(),
            });
        }
        let plan = copy_plan(&s, &json!({})).unwrap();
        let mut strip = plan.strip.clone();
        strip.sort();
        assert_eq!(
            strip,
            [at("DSR ID"), at("Date"), at("ScanScope ID"), at("Time")]
        );
        assert!(plan.keep.contains(&at("ImageID")));
    }

    #[test]
    fn all_kept_certifies_and_unchecked_refuses() {
        let r = json!({"findings": [{"location": "name", "kind": "date", "severity": "high", "excerpt": "2*"}]});
        let sheet = build(&slide(r.clone(), &[("field:name", "keep")]), &json!({}));
        assert_eq!(sheet.items[0].title, "File name");
        let (status, pairs) = sign_off(&sheet, "alex", None, None).unwrap();
        assert_eq!(status, "deidentified");
        assert!(pairs.contains(&(review::KEY_DECISION.into(), "clear".into())));

        // Nothing found: a person still signs off, and certifies.
        let empty = build(&slide(json!({"findings": []}), &[]), &json!({}));
        assert_eq!(
            sign_off(&empty, "alex", None, None).unwrap().0,
            "deidentified"
        );

        // An agent that saw writing the check missed is not talked over.
        assert!(
            empty
                .outcome()
                .summary
                .starts_with("The check found nothing. ")
        );
        let mut flagged = empty.clone();
        flagged.agent_tier = Some(Tier::Text);
        assert!(
            flagged
                .outcome()
                .summary
                .contains("an agent flagged this slide")
        );

        // Nor is an item without an answer called clean.
        let open = build(&slide(r, &[]), &json!({}));
        assert_eq!(
            open.outcome().summary,
            "Not decided yet: 1 item still to answer."
        );

        let unchecked = build(&Slide::default(), &json!({}));
        assert!(!unchecked.checked);
        assert!(sign_off(&unchecked, "alex", None, None).is_err());
    }

    #[test]
    fn field_titles_are_readable() {
        assert_eq!(
            field_title("tiff/ifd[0]/tag 306"),
            "Scan date and time (TIFF tag 306)"
        );
        assert_eq!(
            field_title("tiff/ifd[0]/tag 65427"),
            "Slide label text (Hamamatsu tag 65427)"
        );
        assert_eq!(
            field_title("tiff/ifd[1]/tag 40001"),
            "Vendor private tag 40001"
        );
        assert_eq!(
            field_title("tiff/ifd[0]/tag 65449/kv/S/N"),
            "S/N (Scanner properties)"
        );
        assert_eq!(field_title("tiff/ifd[0]/tag 270/aperio/S/N"), "S/N");
        let om = "tiff/ifd[0]/tag 270/xml/OME/StructuredAnnotations/XMLAnnotation/Value/OriginalMetadata";
        assert_eq!(field_title(&format!("{om}[S/N]")), "S/N");
        assert_eq!(
            field_title(&format!("{om}[TIFF tag 306]")),
            "Scan date and time (TIFF tag 306)"
        );
        assert_eq!(field_title("dicom/(0010,0010)"), "(0010,0010)");
        assert!(field_note("tiff/ifd[1]/tag 40001").is_some());
        assert!(field_note("tiff/ifd[0]/tag 306").is_none());
    }

    #[test]
    fn answer_checks_item_and_choice() {
        let sheet = build(&slide(report(), &[]), &features());
        let none = BTreeMap::new();
        assert!(answer(&sheet, &none, "image:label", Some(Answer::Crop)).is_err());
        assert!(answer(&sheet, &none, "nope", Some(Answer::Keep)).is_err());
        let a = answer(&sheet, &none, "image:macro", Some(Answer::Crop)).unwrap();
        let (k, v) = answers_pair(&a);
        assert_eq!(k, KEY_ITEMS);
        assert_eq!(v, r#"{"image:macro":"crop"}"#);
        let cleared = answer(&sheet, &a, "image:macro", None).unwrap();
        assert!(cleared.is_empty());
    }

    #[test]
    fn agents_suggest_and_a_person_accepts() {
        let mut s = slide(report(), &[]);
        let sheet = build(&s, &features());
        let date = "field:tiff/ifd[0]/tag 270/aperio/Date".to_owned();
        let ink = "mark:phi-1".to_owned();
        // A wrong choice or a missing item is refused.
        assert!(
            suggest(
                &sheet,
                &BTreeMap::new(),
                &[(date.clone(), Some(Answer::Redact), String::new())],
                "bot"
            )
            .is_err()
        );
        assert!(
            suggest(
                &sheet,
                &BTreeMap::new(),
                &[("field:nope".into(), Some(Answer::Keep), String::new())],
                "bot"
            )
            .is_err()
        );
        let sug = suggest(
            &sheet,
            &BTreeMap::new(),
            &[
                (date.clone(), Some(Answer::Strip), "a scan date".into()),
                (
                    ink.clone(),
                    Some(Answer::PenMark),
                    "a ring around tumour".into(),
                ),
            ],
            "bot",
        )
        .unwrap();
        s.metadata.push(crate::project::KeyValue {
            key: KEY_SUGGESTIONS.into(),
            value: suggestions_pair(&sug).1,
            source: review::SOURCE.into(),
        });
        let sheet = build(&s, &features());
        let item = sheet.item(&ink).unwrap();
        assert_eq!(item.suggestion.as_ref().unwrap().answer, Answer::PenMark);
        assert_eq!(item.answer, None, "a suggestion is not an answer");
        assert_eq!(sheet.outcome().suggested, 2);
        assert!(
            sheet.to_json()["items"]
                .to_string()
                .contains("a ring around tumour")
        );

        // The person already answered the date otherwise: that answer stays.
        let given = BTreeMap::from([(date.clone(), Answer::Keep)]);
        let (all, n) = accept_suggestions(&sheet, &given, None);
        assert_eq!(n, 1);
        assert_eq!(all[&date], Answer::Keep);
        assert_eq!(all[&ink], Answer::PenMark);
        let (some, n) =
            accept_suggestions(&sheet, &BTreeMap::new(), Some(std::slice::from_ref(&date)));
        assert_eq!((n, some.len()), (1, 1));

        // Clearing one.
        let fewer = suggest(&sheet, &sug, &[(ink.clone(), None, String::new())], "bot").unwrap();
        assert!(!fewer.contains_key(&ink));
    }

    #[test]
    fn only_slides_with_nothing_found_are_clean() {
        let empty = build(&slide(json!({"findings": []}), &[]), &json!({}));
        assert!(clean(&empty));
        let found = build(&slide(report(), &[]), &features());
        assert!(!clean(&found));
        assert!(!clean(&build(&Slide::default(), &json!({}))));
        // What an agent saw takes a slide out of bulk sign-off too.
        for (tier, ok) in [("none", true), ("pen", false), ("look", false)] {
            let mut s = slide(json!({"findings": []}), &[]);
            s.metadata.push(crate::project::KeyValue {
                key: crate::review_triage::KEY_TRIAGE.into(),
                value: json!({"tier": tier, "why": "w", "agent": "a", "model": "m"}).to_string(),
                source: review::SOURCE.into(),
            });
            let sheet = build(&s, &json!({}));
            assert_eq!(clean(&sheet), ok, "{tier}");
            assert_eq!(not_clean_reason(&sheet).is_empty(), ok, "{tier}");
        }
        let mut signed = slide(json!({"findings": []}), &[]);
        signed.metadata.push(crate::project::KeyValue {
            key: KEY_OUTCOME.into(),
            value: "deidentified".into(),
            source: review::SOURCE.into(),
        });
        let sheet = build(&signed, &json!({}));
        assert!(!clean(&sheet));
        assert!(suggest(&sheet, &BTreeMap::new(), &[], "bot").is_err());
    }

    /// #734: a copy's answers and sign-off are told apart from a person's.
    #[test]
    fn a_copy_says_which_answers_nobody_gave_on_it() {
        let (date, rack) = (
            "field:tiff/ifd[0]/tag 270/aperio/Date",
            "field:tiff/ifd[0]/tag 270/aperio/Rack",
        );
        let put = |s: &mut Slide, pairs: Pairs| {
            for (key, value) in pairs {
                s.metadata.retain(|kv| kv.key != key);
                s.metadata.push(KeyValue {
                    key,
                    value,
                    source: review::SOURCE.into(),
                });
            }
        };
        let pairs = |p: &[(&str, &str)]| -> Pairs {
            p.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        let mut s = slide(report(), &[(date, "keep"), (rack, "keep")]);
        let copied = [
            (KEY_OUTCOME, "deidentified"),
            (crate::work::KEY_COPY_PROFILE, "p"),
            (review::KEY_BY, "bob"),
            (review::KEY_AT, "2026-12-28T10:00:00Z"),
        ];
        put(&mut s, pairs(&copied));

        // A copy made before this was kept claims nothing for a person.
        let old = build(&s, &features());
        assert_eq!(
            old.item(date).unwrap().answer_from,
            Some(AnswerFrom::Unrecorded)
        );
        assert_eq!(old.signed_off.as_ref().unwrap().by, None);
        assert_eq!(
            old.filled_in_by().unwrap(),
            "2 not recorded by whom, none answered here."
        );

        let from = BTreeMap::from([
            (date.to_owned(), AnswerFrom::Original),
            (rack.to_owned(), AnswerFrom::Patina),
        ]);
        put(&mut s, vec![answers_from_pair(&from)]);
        let signer = [
            (KEY_COPY_SIGN_OFF, SIGN_OFF_CARRIED),
            (KEY_COPY_SIGNED_BY, "ann"),
            (KEY_COPY_SIGNED_AT, "2026-12-27T10:00:00Z"),
        ];
        put(&mut s, pairs(&signer));
        let sheet = build(&s, &features());
        assert_eq!(
            sheet.item(rack).unwrap().answer_from,
            Some(AnswerFrom::Patina)
        );
        assert_eq!(
            sheet.copy.as_ref().unwrap().text(),
            "Copied from a slide signed off by ann on 2026-12-27. Copy made by bob on 2026-12-28."
        );
        assert_eq!(sheet.outcome().not_by_person, 2);
        assert_eq!(
            Sheet::progress(sheet.section(Section::Metadata)),
            "2 of 2 filled in"
        );
        assert_eq!(
            sheet.filled_in_by().unwrap(),
            "1 from the original slide, 1 by Patina, none answered here."
        );

        // Answered here, even the same way, it is that person's.
        let given = person_answers(&s, &answers(&s), &[rack]);
        put(&mut s, given);
        let sheet = build(&s, &features());
        assert_eq!(sheet.item(rack).unwrap().answer_from, None);
        assert_eq!(
            Sheet::progress(sheet.section(Section::Metadata)),
            "2 of 2 filled in"
        );
        assert_eq!(
            sheet.filled_in_by().unwrap(),
            "1 from the original slide, 1 answered here."
        );

        // And so is the sign-off, once a person signs the copy itself.
        let mut done = sheet;
        for i in &mut done.items {
            i.answer.get_or_insert(Answer::Dismiss);
        }
        let (_, signed) = sign_off(&done, "cyd", None, None).unwrap();
        put(&mut s, signed);
        let sheet = build(&s, &features());
        assert_eq!(sheet.signed_off.unwrap().by.as_deref(), Some("cyd"));
        assert!(sheet.copy.unwrap().signed_itself);
    }

    /// #773: a second check covers the whole sheet, and a copy's is by
    /// anyone but its maker.
    #[test]
    fn a_second_check_waits_for_every_answer() {
        let mut copy = slide(
            report(),
            &[("field:tiff/ifd[0]/tag 270/aperio/Date", "keep")],
        );
        for (k, v) in [
            (KEY_OUTCOME, "deidentified"),
            (crate::work::KEY_COPY_PROFILE, "p"),
            (KEY_COPY_SIGNED_BY, "ann"),
            (review::KEY_BY, "bob"),
        ] {
            copy.metadata.push(KeyValue {
                key: k.into(),
                value: v.into(),
                source: review::SOURCE.into(),
            });
        }
        let mut sheet = build(&copy, &features());
        let left = sheet.outcome().total - sheet.outcome().answered;
        assert!(left > 1);
        let check = |sheet: &Sheet, by: &str, v: Verdict| {
            second_check(&copy, sheet, by, None, v, Some("why".into())).map(|_| ())
        };
        let why = check(&sheet, "cyd", Verdict::Confirm).unwrap_err();
        assert!(
            why.contains(&format!("{left} questions still need an answer")),
            "{why}"
        );
        // Sending it back needs no answers.
        check(&sheet, "cyd", Verdict::SendBack).unwrap();

        for i in &mut sheet.items {
            i.answer.get_or_insert(Answer::Dismiss);
        }
        // The original's signer may check a copy that bob made.
        for by in ["cyd", "ann"] {
            check(&sheet, by, Verdict::Confirm).unwrap();
        }
        let why = check(&sheet, "bob", Verdict::Confirm).unwrap_err();
        assert!(why.contains("made the copy"), "{why}");
        sheet.items[0].answer = Some(Answer::Unsure);
        let why = check(&sheet, "cyd", Verdict::Confirm).unwrap_err();
        assert!(why.contains("1 question is answered unsure"), "{why}");

        // #1222: an out-of-date copy is not to be shared, whatever a check
        // of it says.
        let mut old = copy.clone();
        old.metadata.push(KeyValue {
            key: KEY_COPY_OUT_OF_DATE.into(),
            value: COPY_REPLACED.into(),
            source: review::SOURCE.into(),
        });
        for v in [Verdict::Confirm, Verdict::SendBack] {
            let why = second_check(&old, &sheet, "cyd", None, v, Some("why".into())).unwrap_err();
            assert!(why.contains("out of date"), "{why}");
            assert!(why.contains("A newer copy was made"), "{why}");
        }
    }
}
