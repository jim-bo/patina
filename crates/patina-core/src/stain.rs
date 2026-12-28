//! The two stains of a brightfield slide, for cell measurements: which
//! colours to separate, and what to call what is measured.

use serde_json::{Value, json};

use crate::project::Slide;

/// The metadata key a slide's stain is kept under.
pub const STAIN_KEY: &str = "Stain";

/// What a brightfield slide is stained with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stain {
    /// Haematoxylin and eosin.
    #[default]
    He,
    /// Immunohistochemistry: haematoxylin and brown DAB.
    HDab,
}

impl Stain {
    pub const ALL: [Self; 2] = [Self::He, Self::HDab];

    /// As parameters and run records name it.
    pub fn id(self) -> &'static str {
        match self {
            Self::He => "H&E",
            Self::HDab => "H-DAB",
        }
    }

    /// For a menu.
    pub fn label(self) -> &'static str {
        match self {
            Self::He => "H&E",
            Self::HDab => "IHC: haematoxylin and DAB",
        }
    }

    /// What each stain's optical density is called in measurements.
    pub fn channels(self) -> Vec<String> {
        let second = match self {
            Self::He => "Eosin OD",
            Self::HDab => "DAB OD",
        };
        vec!["Hematoxylin OD".into(), second.into()]
    }

    /// The colours of the two stains, as QuPath's defaults have them
    /// (optical density per red, green and blue).
    pub fn vectors(self) -> [[f64; 3]; 2] {
        match self {
            Self::He => [[0.651, 0.701, 0.290], [0.216, 0.801, 0.558]],
            Self::HDab => [[0.650, 0.704, 0.286], [0.268, 0.570, 0.776]],
        }
    }

    /// The `stain` of analysis parameters; `None` when they name none.
    pub fn from_params(params: &Value) -> Result<Option<Self>, String> {
        match &params["stain"] {
            Value::Null => Ok(None),
            Value::String(s) => Self::ALL
                .into_iter()
                .find(|x| x.id().eq_ignore_ascii_case(s))
                .or_else(|| Self::of_text(s))
                .map(Some)
                .ok_or_else(|| format!("stain: use H&E or H-DAB, not {s}")),
            x => Err(format!("stain: use H&E or H-DAB, not {x}")),
        }
    }

    /// From a slide's own words, such as `H&E` or `IHC: Ki-67`; `None` for
    /// any other stain.
    pub fn of_text(s: &str) -> Option<Self> {
        let s = s.trim().to_lowercase();
        if s.starts_with("ihc") || s.contains("dab") || s.contains("immunohistochem") {
            return Some(Self::HDab);
        }
        let he = ["h&e", "he", "h and e", "hematoxylin", "haematoxylin"];
        let he = he[..3].contains(&s.as_str()) || he.iter().skip(3).any(|x| s.starts_with(x));
        (he || s.starts_with("h&e")).then_some(Self::He)
    }

    /// From the slide's metadata.
    pub fn of_slide(slide: &Slide) -> Option<Self> {
        Self::of_text(slide.value(STAIN_KEY)?)
    }
}

/// Say in analysis `params` what the slide is stained with, when it is known
/// and they don't say.
pub fn fill(params: &mut Value, stain: Option<Stain>) {
    if params.is_null() {
        *params = json!({});
    }
    if let (Some(s), Some(p)) = (stain, params.as_object_mut())
        && p.get("stain").is_none_or(Value::is_null)
    {
        p.insert("stain".into(), json!(s.id()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;

    #[test]
    fn stains_are_read_from_a_slides_own_words() {
        for (text, want) in [
            ("H&E", Some(Stain::He)),
            ("Hematoxylin and eosin", Some(Stain::He)),
            ("IHC: Ki-67", Some(Stain::HDab)),
            ("H-DAB", Some(Stain::HDab)),
            ("PAS", None),
            ("40-channel IF", None),
            ("HER2 FISH", None),
        ] {
            assert_eq!(Stain::of_text(text), want, "{text}");
        }
        let kv = |v: &str, source: &str| KeyValue {
            key: "Stain".into(),
            value: v.into(),
            source: source.into(),
        };
        let slide = Slide {
            metadata: vec![kv("H&E", "catalog:x"), kv("IHC: p16", crate::SOURCE_USER)],
            ..Default::default()
        };
        assert_eq!(Stain::of_slide(&slide), Some(Stain::HDab));
        assert_eq!(Stain::of_slide(&Slide::default()), None);
    }

    #[test]
    fn a_stain_given_is_kept() {
        let mut p = json!({ "stain": "H&E" });
        fill(&mut p, Some(Stain::HDab));
        assert_eq!(p["stain"], "H&E");
        let mut p = Value::Null;
        fill(&mut p, Some(Stain::HDab));
        assert_eq!(Stain::from_params(&p), Ok(Some(Stain::HDab)));
        assert_eq!(Stain::from_params(&json!({})), Ok(None));
        assert!(Stain::from_params(&json!({ "stain": "PAS" })).is_err());
    }
}
