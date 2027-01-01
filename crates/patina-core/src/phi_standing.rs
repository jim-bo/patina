//! Where a slide stands with patient information (PHI): what the check
//! found, what people decided, and whether it is the original or the
//! de-identified copy. Slide lists and figures say it in these words.

use serde::{Deserialize, Serialize};

use crate::project::{KEY_PHI_CHECK, SOURCE_PHI, Slide};
use crate::{review, review_sheet, setup, work};

/// Where a slide stands, from the most to the least worrying.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum PhiStanding {
    /// A person found PHI in it: this one is kept in.
    ContainsPhi,
    /// A de-identified copy was made from it; the copy is the one to share.
    Original,
    /// A de-identified copy that a newer one replaced, or whose sign-off no
    /// longer stands.
    OutOfDateCopy,
    /// The check found something, and nobody has signed the slide off.
    Flagged,
    /// A de-identified copy whose blackouts wait for a second person.
    BlackoutsUnchecked,
    NotChecked,
    /// The check found nothing, and nobody has signed the slide off.
    NothingFound,
    /// From a public dataset, released by its publisher.
    PublicSource,
    /// Signed off as it is, or a signed-off copy.
    Deidentified,
}

impl PhiStanding {
    /// From the slide's own pairs, and from the PHI state the project keeps
    /// beside it (`ProjectStore::phi_states`) where that is at hand.
    pub fn of(slide: &Slide, state: Option<&str>) -> Self {
        let state = state.unwrap_or_default();
        let outcome = review::pair(slide, review_sheet::KEY_OUTCOME).unwrap_or_default();
        let check = slide
            .metadata
            .iter()
            .find(|kv| kv.source == SOURCE_PHI && kv.key == KEY_PHI_CHECK)
            .map_or("", |kv| kv.value.as_str());
        let any = |what: &str| [state, outcome].contains(&what);
        if any("contains_phi") {
            Self::ContainsPhi
        } else if review_sheet::copy_out_of_date(slide).is_some() {
            Self::OutOfDateCopy
        } else if !work::is_copy(slide)
            && review::pair(slide, review_sheet::KEY_COPY_SLIDE).is_some_and(|c| !c.is_empty())
        {
            // Its sign-off ended, so its copy isn't one to share either.
            let found = [state, check].contains(&"flagged");
            let ended = found || !review_sheet::withdrawals(slide).is_empty();
            if outcome.is_empty() && ended {
                Self::Flagged
            } else {
                Self::Original
            }
        } else if review_sheet::blackouts_unchecked(slide) {
            Self::BlackoutsUnchecked
        } else if any("deidentified") {
            Self::Deidentified
        } else if [state, check].contains(&"flagged") {
            Self::Flagged
        } else if [state, check].contains(&"no_findings") {
            Self::NothingFound
        } else if state == setup::PUBLIC_SOURCE {
            Self::PublicSource
        } else {
            Self::NotChecked
        }
    }

    /// As a column of a slide list says it.
    pub fn label(self) -> &'static str {
        match self {
            Self::ContainsPhi => "contains PHI",
            Self::Original => "original of a copy",
            Self::OutOfDateCopy => "out of date, don't share",
            Self::Flagged => "flagged",
            Self::BlackoutsUnchecked => "check blackouts",
            Self::NotChecked => "not checked",
            Self::NothingFound => "nothing flagged",
            Self::PublicSource => "public dataset",
            Self::Deidentified => "de-identified",
        }
    }

    /// As the chip on a slide's picture says it. A slide nobody checked and
    /// one from a public dataset have none. `web-shell/src/lib/phi.js` has the
    /// same words for the browser, which its test compares with these.
    pub fn chip(self) -> Option<&'static str> {
        match self {
            Self::ContainsPhi => Some("PHI"),
            Self::Original => Some("original"),
            Self::OutOfDateCopy => Some("out of date, don't share"),
            Self::Flagged => Some("PHI?"),
            Self::BlackoutsUnchecked => Some("check blackouts"),
            Self::Deidentified => Some("de-identified"),
            Self::NothingFound => Some("checked"),
            Self::NotChecked | Self::PublicSource => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;

    fn slide(pairs: &[(&str, &str, &str)]) -> Slide {
        let kv = |(source, key, value): &(&str, &str, &str)| KeyValue {
            key: (*key).into(),
            value: (*value).into(),
            source: (*source).into(),
        };
        Slide {
            metadata: pairs.iter().map(kv).collect(),
            ..Default::default()
        }
    }

    const FLAGGED: (&str, &str, &str) = (SOURCE_PHI, KEY_PHI_CHECK, "flagged");
    const CLEAN: (&str, &str, &str) = (SOURCE_PHI, KEY_PHI_CHECK, "no_findings");
    fn said<'a>(key: &'a str, value: &'a str) -> (&'a str, &'a str, &'a str) {
        (review::SOURCE, key, value)
    }

    #[test]
    fn a_signed_off_copy_and_its_original_are_told_apart() {
        let copy = [
            FLAGGED,
            said(review_sheet::KEY_OUTCOME, "deidentified"),
            said(work::KEY_COPY_PROFILE, "default"),
        ];
        let of = |pairs: &[_]| PhiStanding::of(&slide(pairs), None);
        assert_eq!(of(&copy), PhiStanding::Deidentified);
        let made = said(review_sheet::KEY_COPY_SLIDE, "9");
        assert_eq!(of(&[CLEAN, made]), PhiStanding::Original);
        // Its sign-off was taken back: "share the copy" would be wrong.
        assert_eq!(of(&[FLAGGED, made]), PhiStanding::Flagged);
        let found = said(review_sheet::KEY_OUTCOME, "contains_phi");
        assert_eq!(of(&[CLEAN, made, found]), PhiStanding::ContainsPhi);
    }

    #[test]
    fn a_blackout_waits_for_its_second_check() {
        let mut copy = vec![
            said(review_sheet::KEY_OUTCOME, "deidentified"),
            said(work::KEY_COPY_PROFILE, "default"),
            said(review_sheet::KEY_COPY_BLACKOUTS, "2"),
        ];
        let of = |pairs: &[_]| PhiStanding::of(&slide(pairs), Some("deidentified"));
        assert_eq!(of(&copy), PhiStanding::BlackoutsUnchecked);
        copy.push(said(review_sheet::KEY_SECOND, "confirmed"));
        assert_eq!(of(&copy), PhiStanding::Deidentified);
    }

    /// #1143: a copy that was replaced, or whose sign-off ended, looked as
    /// good as the new one.
    #[test]
    fn an_out_of_date_copy_says_so() {
        for why in [review_sheet::COPY_REPLACED, review_sheet::COPY_ENDED] {
            let copy = slide(&[
                said(review_sheet::KEY_OUTCOME, "deidentified"),
                said(work::KEY_COPY_PROFILE, "default"),
                said(review_sheet::KEY_COPY_BLACKOUTS, "2"),
                said(review_sheet::KEY_COPY_OUT_OF_DATE, why),
            ]);
            let of = PhiStanding::of(&copy, Some("deidentified"));
            assert_eq!(of, PhiStanding::OutOfDateCopy);
        }
    }

    #[test]
    fn a_slide_nobody_signed_off_goes_by_the_check() {
        let of = |pairs: &[_], state| PhiStanding::of(&slide(pairs), state);
        assert_eq!(of(&[FLAGGED], None), PhiStanding::Flagged);
        assert_eq!(of(&[CLEAN], None), PhiStanding::NothingFound);
        assert_eq!(of(&[CLEAN], Some("flagged")), PhiStanding::Flagged);
        assert_eq!(of(&[], None), PhiStanding::NotChecked);
        assert_eq!(of(&[], Some("public_source")), PhiStanding::PublicSource);
    }
}
