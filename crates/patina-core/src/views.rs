//! Channel views: named sets of channels with their colours, such as
//! "Immune 1" (CD45RO, CD20, CD3e, PD-1), shown together with one tap.
//!
//! A view names its channels by marker, not by index, so one view fits
//! every slide of a panel whatever the files call their channels
//! (`CD45` finds `05_CD45_Argo555L`). Views are kept with a slide's display
//! settings. [`minerva_views`] reads them from a Minerva story, the viewer
//! the Human Tumor Atlas Network publishes many multiplex datasets with:
//! its channel groups are exactly this.

use serde::{Deserialize, Serialize};

use crate::ChannelDisplay;

/// A named set of channels shown together.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChannelView {
    pub name: String,
    pub channels: Vec<ViewChannel>,
    /// Where the view came from, such as a Minerva story's address; empty
    /// for one made in Patina.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// The publisher's name for the group, when a mapping renamed it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub published: String,
    /// Where the name comes from, for people.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
}

/// One channel of a view: its marker and colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ViewChannel {
    /// Marker name, such as `CD45` or `Hoechst`.
    pub marker: String,
    pub color: [u8; 3],
}

/// A name reduced for comparing: ASCII letters and digits, lower case.
/// Greek letters and punctuation drop out, so `α-SMA` is `sma` and `Ki-67`
/// is `ki67`.
pub(crate) fn key(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Whether a channel called `name` is `marker`. The whole name may match,
/// or one of its parts split at `_` or spaces (files often add a cycle
/// number and a fluorophore: `05_CD45_Argo555L`). Autofluorescence also
/// matches `AF` channels (`AF1`). Two spellings of one marker in the shared
/// list match too (`CD3` and `14_CD3e_Argo686`).
pub fn is_marker(name: &str, marker: &str) -> bool {
    let m = key(marker);
    if m.is_empty() {
        return false;
    }
    if key(name) == m {
        return true;
    }
    if let Some(id) = crate::mapping::marker_id(marker)
        && crate::mapping::marker_id(name) == Some(id)
    {
        return true;
    }
    name.split(['_', ' ']).map(key).any(|part| {
        part == m
            || (m == "autofluorescence"
                && part
                    .strip_prefix("af")
                    .is_some_and(|d| d.chars().all(|c| c.is_ascii_digit())))
    })
}

impl ChannelView {
    /// The view's channels on a slide whose channels are called `names`:
    /// (channel index, colour) for each marker found, in the view's order.
    /// A marker no channel matches is left out.
    pub fn resolve<S: AsRef<str>>(&self, names: &[S]) -> Vec<(usize, [u8; 3])> {
        let mut out: Vec<(usize, [u8; 3])> = Vec::new();
        for c in &self.channels {
            // The channel spelled just so, before another spelling of it.
            let exact = names.iter().position(|n| n.as_ref() == c.marker);
            if let Some(i) =
                exact.or_else(|| names.iter().position(|n| is_marker(n.as_ref(), &c.marker)))
                && !out.iter().any(|(j, _)| *j == i)
            {
                out.push((i, c.color));
            }
        }
        out
    }

    /// The markers no channel matches.
    pub fn missing<S: AsRef<str>>(&self, names: &[S]) -> Vec<String> {
        self.channels
            .iter()
            .filter(|c| !names.iter().any(|n| is_marker(n.as_ref(), &c.marker)))
            .map(|c| c.marker.clone())
            .collect()
    }

    /// Whether the view means anything on these channels: at least two of
    /// its markers are there (one alone is usually just the nuclear stain).
    pub fn fits<S: AsRef<str>>(&self, names: &[S]) -> bool {
        let n = self.resolve(names).len();
        n > 0 && n >= self.channels.len().min(2)
    }

    /// Show the view: its channels on in its colours, every other channel
    /// off. Ranges and gamma stay as they are. False when none of its
    /// markers is on the slide (nothing changes then).
    pub fn apply<S: AsRef<str>>(&self, names: &[S], displays: &mut [ChannelDisplay]) -> bool {
        let picks = self.resolve(names);
        if picks.is_empty() {
            return false;
        }
        for (i, d) in displays.iter_mut().enumerate() {
            match picks.iter().find(|(j, _)| *j == i) {
                Some((_, color)) => {
                    d.visible = true;
                    d.color = *color;
                }
                None => d.visible = false,
            }
        }
        true
    }

    /// A view of what is on screen now: the visible channels and colours.
    pub fn from_displays<S: AsRef<str>>(
        name: &str,
        names: &[S],
        displays: &[ChannelDisplay],
    ) -> Self {
        ChannelView {
            name: name.to_string(),
            channels: displays
                .iter()
                .zip(names)
                .filter(|(d, _)| d.visible)
                .map(|(d, n)| ViewChannel {
                    marker: n.as_ref().to_string(),
                    color: d.color,
                })
                .collect(),
            ..Default::default()
        }
    }
}

/// `rrggbb` as a colour.
fn hex_color(s: &str) -> Option<[u8; 3]> {
    let s = s.trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let b = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok();
    Some([b(0)?, b(2)?, b(4)?])
}

/// The channel groups of a Minerva story as views. `text` is the story's
/// `exhibit.json`, or its `index.html`, which carries the same exhibit
/// inline. Groups that are not channels (an H&E group drawn from RGB
/// images) come through too; [`ChannelView::fits`] tells which apply to a
/// slide. `source` is kept on each view.
pub fn minerva_views(text: &str, source: &str) -> Result<Vec<ChannelView>, String> {
    let at = text
        .find("\"Groups\"")
        .ok_or("no channel groups (\"Groups\") in the Minerva story")?;
    let rest = &text[at + "\"Groups\"".len()..];
    let rest = rest
        .trim_start()
        .strip_prefix(':')
        .ok_or("malformed \"Groups\"")?;
    let mut de =
        serde_json::Deserializer::from_str(rest.trim_start()).into_iter::<serde_json::Value>();
    let groups = match de.next() {
        Some(Ok(serde_json::Value::Array(a))) => a,
        Some(Err(e)) => return Err(format!("Minerva groups: {e}")),
        _ => return Err("Minerva \"Groups\" is not a list".into()),
    };
    let mut out = Vec::new();
    for g in groups {
        let name = g["Name"].as_str().unwrap_or_default().trim().to_string();
        let markers = g["Channels"].as_array().cloned().unwrap_or_default();
        let colors = g["Colors"].as_array().cloned().unwrap_or_default();
        let channels: Vec<ViewChannel> = markers
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let marker = m.as_str()?.trim().to_string();
                let color = colors
                    .get(i)
                    .and_then(|c| c.as_str())
                    .and_then(hex_color)
                    .unwrap_or([255, 255, 255]);
                (!marker.is_empty()).then_some(ViewChannel { marker, color })
            })
            .collect();
        if name.is_empty() || channels.is_empty() {
            continue;
        }
        out.push(ChannelView {
            name,
            channels,
            source: source.to_string(),
            ..Default::default()
        });
    }
    if out.is_empty() {
        return Err("the Minerva story has no channel groups".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ORION CRC33_01's Minerva story, cut to two groups and H&E.
    const STORY: &str = r#"<script>window.viewer = MinervaStory.default.build_page({
exhibit: {"Images": [], "Groups": [{"Name": "Overview", "Path": "x", "Colors": ["ffffff", "ffff00", "ff00ff", "00ff00", "ff0000"], "Channels": ["Hoechst", "CD31", "CD45", "Pan-CK", "\u03b1-SMA"]}, {"Name": "Immune 2", "Path": "y", "Colors": ["ffffff", "00ff00", "ff00ff", "ffff00", "007fff"], "Channels": ["Hoechst", "CD68", "PD-L1", "CD163", "Ki67"]}, {"Name": "Autofluorescence", "Path": "z", "Colors": ["ffffff", "7fd1ff"], "Channels": ["Hoechst", "Autofluorescence"]}, {"Name": "H&E", "Path": "he", "Colors": ["6000A0", "D030D0"], "Channels": ["Hematoxylin", "Eosin"]}], "Masks": []},
id: "minerva-browser"});</script>"#;

    /// ORION's channel names as the OME-TIFF has them.
    const ORION: [&str; 19] = [
        "01_Hoechst",
        "AF1",
        "04_CD31_Argo515",
        "05_CD45_Argo555L",
        "06_CD68_Argo535",
        "07_Blank_Argo550",
        "08_CD4_Argo572",
        "09_FOXP3_Argo584",
        "10_CD8a_Argo602",
        "11_CD45RO_Argo624",
        "12_CD20_Argo660L",
        "13_PD-L1_Argo662",
        "14_CD3e_Argo686",
        "15_CD163_Argo706",
        "16_E-Cadherin_Argo730",
        "17_PD-1_Argo760",
        "18_Ki-67_Argo795",
        "19_Pan-CK_Argo845",
        "20_SMA_Argo875",
    ];

    #[test]
    fn reads_minerva_groups_from_the_story_page() {
        let v = minerva_views(STORY, "https://example.test/story").unwrap();
        let names: Vec<&str> = v.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["Overview", "Immune 2", "Autofluorescence", "H&E"]);
        assert_eq!(
            v[0].channels[1],
            ViewChannel {
                marker: "CD31".into(),
                color: [255, 255, 0]
            }
        );
        assert_eq!(v[0].channels[4].marker, "α-SMA");
        assert_eq!(v[1].channels[4].color, [0, 127, 255]);
        assert_eq!(v[0].source, "https://example.test/story");
        assert!(minerva_views("<html></html>", "").is_err());
    }

    #[test]
    fn markers_find_orion_channels() {
        let v = minerva_views(STORY, "").unwrap();
        let picks: Vec<usize> = v[0].resolve(&ORION).iter().map(|p| p.0).collect();
        assert_eq!(picks, [0, 2, 3, 17, 18]);
        let picks: Vec<usize> = v[1].resolve(&ORION).iter().map(|p| p.0).collect();
        assert_eq!(picks, [0, 4, 11, 13, 16]);
        assert_eq!(
            v[2].resolve(&ORION).iter().map(|p| p.0).collect::<Vec<_>>(),
            [0, 1]
        );
        assert!(v[0].missing(&ORION).is_empty());
        // H&E is no view of these channels.
        assert!(!v[3].fits(&ORION));
        assert!(v[0].fits(&ORION));
        // Near misses stay misses.
        assert!(!is_marker("05_CD45_Argo555L", "CD4"));
        assert!(!is_marker("11_CD45RO_Argo624", "CD45"));
        assert!(!is_marker("08_CD4_Argo572", "CD45"));
    }

    #[test]
    fn applying_a_view_shows_only_its_channels_in_its_colours() {
        let v = minerva_views(STORY, "").unwrap();
        let mut d = vec![
            ChannelDisplay {
                color: [1, 2, 3],
                min: 10.0,
                max: 900.0,
                gamma: 1.0,
                visible: true
            };
            ORION.len()
        ];
        assert!(v[1].apply(&ORION, &mut d));
        let on: Vec<usize> = (0..d.len()).filter(|&i| d[i].visible).collect();
        assert_eq!(on, [0, 4, 11, 13, 16]);
        assert_eq!(d[4].color, [0, 255, 0]);
        assert_eq!((d[4].min, d[4].max), (10.0, 900.0));
        assert_eq!(d[5].color, [1, 2, 3]);
        // A view with nothing on the slide changes nothing.
        let before = d.clone();
        assert!(!v[3].apply(&ORION, &mut d));
        assert_eq!(d, before);
        let back = ChannelView::from_displays("Mine", &ORION, &d);
        assert_eq!(back.channels.len(), 5);
        assert_eq!(back.channels[1].marker, "06_CD68_Argo535");
    }
}
