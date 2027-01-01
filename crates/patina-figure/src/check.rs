//! Checking a figure against published guidance on image figures.
//!
//! Each issue names the rule it comes from. Sources: Jambor et al. 2021
//! (PLoS Biol 19:e3001161) for scale bars, insets, colour and legends;
//! Schmied et al. 2024 (Nat Methods 21:170, QUAREP-LiMi checklists) for the
//! same plus identical display settings for compared images; Nature's final
//! artwork guide for widths, text sizes and 300 dpi.

use serde::Serialize;

use crate::color::{Family, family};
use crate::{Display, Figure, SlideRef, preset_of_width};
use patina_core::phi_standing::PhiStanding;

/// How much an issue matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Worth a look; often fine.
    Info,
    /// Likely to be flagged by a journal or a reviewer.
    Warning,
    /// The figure is wrong as it stands.
    Error,
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Issue {
    pub level: Level,
    /// A stable code, such as `no-scale-bar`.
    pub code: &'static str,
    /// The panel's letter, when the issue is about one panel, or those of
    /// the panels that show the slide it is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panel: Option<String>,
    pub message: String,
}

/// Slides that may show patient information, one issue for each slide with
/// the letters of its panels. `standing` is `None` for a slide nothing is
/// known about.
pub fn check_phi(fig: &Figure, standing: impl Fn(&SlideRef) -> Option<PhiStanding>) -> Vec<Issue> {
    let mut slides: Vec<(&SlideRef, Vec<String>)> = Vec::new();
    for (i, p) in fig.panels.iter().enumerate() {
        let letter = fig.letter(i);
        match slides.iter_mut().find(|(s, _)| *s == &p.slide) {
            Some((_, letters)) => letters.push(letter),
            None => slides.push((&p.slide, vec![letter])),
        }
    }
    let of = |(slide, letters): (&SlideRef, Vec<String>)| {
        let (level, code, message) = match standing(slide).unwrap_or(PhiStanding::NotChecked) {
            PhiStanding::ContainsPhi => (
                Level::Error,
                "contains-phi",
                "This slide contains patient information (PHI). Use its de-identified copy.",
            ),
            PhiStanding::Original => (
                Level::Warning,
                "phi-original",
                "This slide has a de-identified copy. Use the copy.",
            ),
            PhiStanding::OutOfDateCopy => (
                Level::Warning,
                "phi-copy-out-of-date",
                "This de-identified copy is out of date and not to be shared. Use the newest copy of its slide.",
            ),
            PhiStanding::Flagged => (
                Level::Warning,
                "phi-flagged",
                "The PHI check flagged this slide and nobody has signed it off. Review it before you share the figure.",
            ),
            PhiStanding::BlackoutsUnchecked => (
                Level::Warning,
                "phi-blackouts-unchecked",
                "The blackouts in this de-identified copy wait for a second person's check.",
            ),
            PhiStanding::NotChecked => (
                Level::Info,
                "phi-not-checked",
                "This slide has not been checked for patient information (PHI).",
            ),
            PhiStanding::NothingFound => (
                Level::Info,
                "phi-not-reviewed",
                "The PHI check found nothing on this slide, but nobody has signed it off.",
            ),
            PhiStanding::PublicSource | PhiStanding::Deidentified => return None,
        };
        Some(Issue {
            level,
            code,
            panel: Some(letters.join(", ")),
            message: message.into(),
        })
    };
    slides.into_iter().filter_map(of).collect()
}

/// Check `fig`. Issues come out panel by panel, figure-wide ones first.
pub fn check(fig: &Figure) -> Vec<Issue> {
    let mut out = Vec::new();
    let mut add = |level, code, panel: Option<String>, message: String| {
        out.push(Issue {
            level,
            code,
            panel,
            message,
        });
    };

    if fig.panels.is_empty() {
        add(
            Level::Error,
            "empty",
            None,
            "The figure has no panels yet.".into(),
        );
    }
    if fig.dpi < 300.0 {
        add(
            Level::Warning,
            "low-dpi",
            None,
            format!(
                "{} dpi is below the 300 dpi journals ask for photographs.",
                fig.dpi
            ),
        );
    }
    if fig.font_pt < 5.0 {
        add(
            Level::Warning,
            "small-text",
            None,
            format!(
                "{} pt text is below the 5 pt minimum most journals set.",
                fig.font_pt
            ),
        );
    } else if fig.font_pt > 8.0 {
        add(
            Level::Info,
            "large-text",
            None,
            format!(
                "{} pt text is larger than the 5 to 7 pt journals usually use.",
                fig.font_pt
            ),
        );
    }
    if preset_of_width(fig.width_mm).is_none() {
        add(
            Level::Info,
            "custom-width",
            None,
            format!(
                "{} mm is not a standard column width; journals may rescale the figure, and its text with it.",
                fig.width_mm
            ),
        );
    }

    // Compared panels should share display settings.
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    for (i, p) in fig.panels.iter().enumerate() {
        if let Some(g) = p.group.as_deref().filter(|g| !g.trim().is_empty()) {
            match groups.iter_mut().find(|(n, _)| *n == g) {
                Some((_, v)) => v.push(i),
                None => groups.push((g, vec![i])),
            }
        }
    }
    for (g, members) in &groups {
        let first = &fig.panels[members[0]].display;
        let differ: Vec<String> = members[1..]
            .iter()
            .filter(|&&i| !same_settings(first, &fig.panels[i].display))
            .map(|&i| fig.letter(i))
            .collect();
        if !differ.is_empty() {
            add(
                Level::Warning,
                "group-display",
                None,
                format!(
                    "Panels compared in group \"{g}\" use different display settings ({} differ from {}). Compared images should be adjusted identically; use the same settings or say why in the legend.",
                    differ.join(", "),
                    fig.letter(members[0])
                ),
            );
        }
    }

    let lay = crate::layout(fig);
    for (i, p) in fig.panels.iter().enumerate() {
        let letter = Some(fig.letter(i));
        // More figure pixels than scanned pixels: the panel is enlarged.
        let pw = lay.panels[i].pixels(fig.dpi)[2];
        let down = p.region[2] / f64::from(pw.max(1));
        if down < 0.95 {
            add(
                Level::Warning,
                "upsampled",
                letter.clone(),
                format!(
                    "Enlarged {:.1}x beyond the scan's resolution at {} dpi: pixels are invented by interpolation. Choose a larger region, a smaller panel or a lower resolution.",
                    1.0 / down,
                    fig.dpi
                ),
            );
        }
        if p.slide.microns_per_pixel.is_none_or(|m| m <= 0.0) {
            add(
                Level::Warning,
                "no-pixel-size",
                letter.clone(),
                "The slide has no recorded pixel size, so no scale bar can be drawn. State the magnification in the legend.".into(),
            );
        } else if !p.scale_bar.show {
            add(
                Level::Warning,
                "no-scale-bar",
                letter.clone(),
                "No scale bar. Every image panel should have one.".into(),
            );
        }
        if p.caption.trim().is_empty() {
            add(
                Level::Info,
                "no-caption",
                letter.clone(),
                "No caption: say what the panel shows (stain or markers, tissue) so the legend is complete.".into(),
            );
        }
        if let Some(parent) = &p.inset_of {
            match fig.find(parent) {
                None => add(
                    Level::Error,
                    "inset-parent",
                    letter.clone(),
                    format!("Marked as an inset of {parent}, which is not in the figure."),
                ),
                Some(j) => {
                    let q = &fig.panels[j];
                    if q.slide.uri != p.slide.uri {
                        add(
                            Level::Error,
                            "inset-slide",
                            letter.clone(),
                            format!(
                                "An inset of {} but from a different slide, so its box cannot be drawn.",
                                fig.letter(j)
                            ),
                        );
                    } else if !inside(p.region, q.region) {
                        add(
                            Level::Warning,
                            "inset-outside",
                            letter.clone(),
                            format!(
                                "Not inside panel {}: its box is cut off or missing.",
                                fig.letter(j)
                            ),
                        );
                    }
                    if j > i {
                        add(
                            Level::Info,
                            "inset-order",
                            letter.clone(),
                            format!(
                                "Comes before the panel it magnifies ({}); readers expect the overview first.",
                                fig.letter(j)
                            ),
                        );
                    }
                }
            }
        }
        if let Display::Channels { .. } = &p.display {
            let vis: Vec<(String, [u8; 3])> = p.display.visible();
            let fam: Vec<Family> = vis.iter().map(|(_, c)| family(*c)).collect();
            let has = |f| fam.contains(&f);
            if has(Family::Red) && has(Family::Green) {
                add(
                    Level::Warning,
                    "red-green",
                    letter.clone(),
                    "Red and green together are hard to tell apart for about 1 in 12 men (deuteranopia, protanopia). Use magenta and green, or cyan, magenta and yellow.".into(),
                );
            }
            if has(Family::Green) && has(Family::Blue) && vis.len() >= 2 {
                add(
                    Level::Info,
                    "green-blue",
                    letter.clone(),
                    "Green and blue together are hard to separate with tritanopia; check in the preview.".into(),
                );
            }
            if vis.is_empty() {
                add(
                    Level::Error,
                    "no-channels",
                    letter.clone(),
                    "No channel is shown.".into(),
                );
            }
            if vis.len() >= 3 {
                add(
                    Level::Info,
                    "many-channels",
                    letter.clone(),
                    format!(
                        "{} channels in one merge. Consider showing each channel in greyscale beside the merge.",
                        vis.len()
                    ),
                );
            }
            if !p.channel_key && !vis.is_empty() {
                add(
                    Level::Info,
                    "no-channel-key",
                    letter.clone(),
                    "Colours are not labelled on the panel; name each colour in the legend.".into(),
                );
            }
        }
        if let Display::Rgb { adjust } = &p.display
            && !adjust.is_identity()
            && (adjust.gamma - 1.0).abs() > 1e-3
        {
            add(
                Level::Info,
                "gamma",
                letter.clone(),
                format!(
                    "Gamma {:.2} is a non-linear change; report it in the methods.",
                    adjust.gamma
                ),
            );
        }
    }
    out
}

/// Whether two displays are adjusted the same way (channel visibility may
/// differ: a single-channel panel beside a merge is fine).
fn same_settings(a: &Display, b: &Display) -> bool {
    match (a, b) {
        (Display::Rgb { adjust: x }, Display::Rgb { adjust: y }) => x == y,
        (Display::Channels { channels: x, .. }, Display::Channels { channels: y, .. }) => {
            x.len() == y.len()
                && x.iter().zip(y).all(|(c, d)| {
                    (c.min - d.min).abs() < 1e-3
                        && (c.max - d.max).abs() < 1e-3
                        && (c.gamma - d.gamma).abs() < 1e-3
                })
        }
        _ => false,
    }
}

fn inside(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] >= b[0] - 0.5
        && a[1] >= b[1] - 0.5
        && a[0] + a[2] <= b[0] + b[2] + 0.5
        && a[1] + a[3] <= b[1] + b[3] + 0.5
}

/// Issues that need the rendered figure: slides that could not be read,
/// and panels enlarged at a resolution other than the figure's own.
pub fn check_rendered(fig: &Figure, r: &crate::Rendered) -> Vec<Issue> {
    let mut out = Vec::new();
    for (i, info) in r.info.iter().enumerate() {
        let letter = Some(fig.letter(i));
        if let Some(e) = &info.error {
            out.push(Issue {
                level: Level::Error,
                code: "unreadable",
                panel: letter.clone(),
                message: format!("The slide could not be read: {e}"),
            });
        }
        if info.downsample < 0.95 && (r.dpi - fig.dpi).abs() > 0.5 {
            out.push(Issue {
                level: Level::Warning,
                code: "upsampled",
                panel: letter,
                message: format!(
                    "Enlarged {:.1}x beyond the scan's resolution at {} dpi: pixels are invented by interpolation. Choose a larger region, a smaller panel or a lower resolution.",
                    1.0 / info.downsample,
                    r.dpi
                ),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::{Flat, he, multi};
    use crate::render::{Options, render};

    fn codes(v: &[Issue]) -> Vec<&'static str> {
        v.iter().map(|i| i.code).collect()
    }

    #[test]
    fn a_good_figure_has_only_notes() {
        let mut f = Figure::new("F");
        let mut a = he("p1", [0.0, 0.0, 4000.0, 4000.0]);
        a.caption = "H&E, colon".into();
        let mut b = he("p2", [1000.0, 1000.0, 1500.0, 1500.0]);
        b.caption = "H&E, colon, crypts".into();
        b.inset_of = Some("p1".into());
        f.panels = vec![a, b];
        let issues = check(&f);
        assert!(issues.iter().all(|i| i.level == Level::Info), "{issues:?}");
    }

    #[test]
    fn flags_missing_scale_bars_captions_and_low_dpi() {
        let mut f = Figure::new("F");
        f.dpi = 150.0;
        let mut a = he("p1", [0.0, 0.0, 100.0, 100.0]);
        a.scale_bar.show = false;
        let mut b = he("p2", [0.0, 0.0, 100.0, 100.0]);
        b.slide.microns_per_pixel = None;
        f.panels = vec![a, b];
        let c = codes(&check(&f));
        for want in ["low-dpi", "no-scale-bar", "no-pixel-size", "no-caption"] {
            assert!(c.contains(&want), "{want} in {c:?}");
        }
    }

    #[test]
    fn flags_red_green_and_unequal_groups() {
        let mut f = Figure::new("F");
        let mut a = multi("p1");
        if let Display::Channels { channels, .. } = &mut a.display {
            channels[0].color = [255, 0, 0];
            channels[1].color = [0, 255, 0];
        }
        a.group = Some("cd8".into());
        let mut b = multi("p2");
        b.group = Some("cd8".into());
        if let Display::Channels { channels, .. } = &mut b.display {
            channels[1].max = 500.0;
        }
        f.panels = vec![a, b];
        let issues = check(&f);
        let c = codes(&issues);
        assert!(c.contains(&"red-green"), "{c:?}");
        let g = issues
            .iter()
            .find(|i| i.code == "group-display")
            .expect("group issue");
        assert!(g.message.contains("(b differ from a)"), "{}", g.message);
    }

    #[test]
    fn flags_bad_insets() {
        let mut f = Figure::new("F");
        let a = he("p1", [0.0, 0.0, 1000.0, 1000.0]);
        let mut b = he("p2", [900.0, 900.0, 500.0, 500.0]);
        b.inset_of = Some("p1".into());
        let mut c = he("p3", [0.0, 0.0, 10.0, 10.0]);
        c.inset_of = Some("p9".into());
        f.panels = vec![a, b, c];
        let c = codes(&check(&f));
        assert!(
            c.contains(&"inset-outside") && c.contains(&"inset-parent"),
            "{c:?}"
        );
    }

    #[test]
    fn flags_enlarged_panels() {
        let mut f = Figure::new("F");
        f.columns = 1;
        // 100 level-0 px across 183 mm at 300 dpi (2161 px): 21x enlarged.
        f.panels = vec![he("p1", [0.0, 0.0, 100.0, 100.0])];
        let issues: Vec<Issue> = check(&f)
            .into_iter()
            .filter(|i| i.code == "upsampled")
            .collect();
        assert_eq!(issues.len(), 1);
        assert!(issues[0].message.contains("21.6x"), "{}", issues[0].message);
        // Rendering at the figure's own dpi adds nothing more; at another
        // dpi the rendered panels are checked.
        let r = render(&f, &Flat, Options::default());
        assert!(check_rendered(&f, &r).is_empty());
        let r = render(
            &f,
            &Flat,
            Options {
                dpi: Some(600.0),
                ..Default::default()
            },
        );
        assert!(check_rendered(&f, &r)[0].message.contains("43.2x"));
    }
}
