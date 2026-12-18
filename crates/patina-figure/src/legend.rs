//! Draft legend and methods text, from what the figure knows: each panel's
//! caption, slide, colours, scale bar and inset, and how the images were
//! adjusted. Authors edit it; it makes sure nothing is left out.

use crate::color;
use crate::render::{Rendered, scale_bar_um};
use crate::{Display, Figure, format_length};

/// The legend: one sentence or two per panel.
pub fn legend(fig: &Figure, rendered: Option<&Rendered>) -> String {
    let mut parts = Vec::new();
    for (i, p) in fig.panels.iter().enumerate() {
        let mut s = format!("({}) ", fig.letter(i));
        let what = if p.caption.trim().is_empty() {
            p.slide.name.clone()
        } else {
            p.caption.trim().trim_end_matches('.').to_owned()
        };
        s.push_str(&what);
        if let Some(parent) = p.inset_of.as_deref().and_then(|k| fig.find(k)) {
            s.push_str(&format!(
                ", magnified from the {} box in ({})",
                color::name(p.frame_color()),
                fig.letter(parent)
            ));
        }
        s.push('.');
        let vis = p.display.visible();
        if !vis.is_empty() {
            let cols: Vec<String> = vis
                .iter()
                .map(|(n, c)| format!("{n} ({})", color::name(*c)))
                .collect();
            s.push_str(&format!(" {}.", cols.join(", ")));
        }
        let bar = rendered
            .and_then(|r| r.info.get(i))
            .map(|info| info.scale_bar_um)
            .unwrap_or_else(|| {
                if p.scale_bar.show {
                    scale_bar_um(p)
                } else {
                    None
                }
            });
        if let Some(len) = bar {
            s.push_str(&format!(" Scale bar, {}.", format_length(len)));
        }
        parts.push(s);
    }
    let mut out = String::new();
    if !fig.name.trim().is_empty() {
        out.push_str(fig.name.trim().trim_end_matches('.'));
        out.push_str(". ");
    }
    out.push_str(&parts.join(" "));
    out
}

/// A display range bound, to as many digits as matter.
fn round(v: f32) -> String {
    if v.abs() >= 10.0 {
        format!("{}", v.round())
    } else {
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Methods text: slides, resolution, and every display adjustment.
pub fn methods(fig: &Figure, rendered: Option<&Rendered>) -> String {
    let mut lines = Vec::new();
    for (i, p) in fig.panels.iter().enumerate() {
        let mut s = format!("({}) {}", fig.letter(i), p.slide.name);
        if let Some(id) = &p.slide.id {
            s.push_str(&format!(" [{id}]"));
        }
        s.push_str(&format!(
            ", region x {:.0}, y {:.0}, {:.0} x {:.0} pixels at full resolution",
            p.region[0], p.region[1], p.region[2], p.region[3]
        ));
        if let Some(mpp) = p.slide.microns_per_pixel {
            s.push_str(&format!(" ({mpp:.3} µm per pixel)"));
        }
        if let Some(info) = rendered.and_then(|r| r.info.get(i))
            && let Some(um) = info.um_per_pixel
        {
            s.push_str(&format!("; shown at {um:.2} µm per figure pixel"));
        }
        s.push_str("; ");
        match &p.display {
            Display::Rgb { adjust } if adjust.is_identity() => {
                s.push_str("colours as scanned, unadjusted")
            }
            Display::Rgb { adjust } => s.push_str(&format!(
                "brightness {:+.2}, contrast {:.2}, gamma {:.2}, applied to the whole image",
                adjust.brightness, adjust.contrast, adjust.gamma
            )),
            Display::Channels { names, channels } => {
                let ch: Vec<String> = channels
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.visible)
                    .map(|(k, c)| {
                        let mut t = format!(
                            "{} {} display range {}-{}",
                            names.get(k).map_or("channel", String::as_str),
                            color::name(c.color),
                            round(c.min),
                            round(c.max)
                        );
                        if (c.gamma - 1.0).abs() > 1e-3 {
                            t.push_str(&format!(", gamma {:.2}", c.gamma));
                        }
                        t
                    })
                    .collect();
                s.push_str(&format!("linear display ranges: {}", ch.join("; ")));
            }
        }
        s.push('.');
        lines.push(s);
    }
    let dpi = rendered.map_or(fig.dpi, |r| r.dpi);
    lines.push(format!(
        "Figure assembled in Patina {} at {} mm wide and {} dpi; panels were read from the original slides and resampled once, bilinearly, from the nearest finer pyramid level.",
        env!("CARGO_PKG_VERSION"),
        fig.width_mm,
        dpi
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::{he, multi};

    #[test]
    fn legend_names_each_panel_its_colours_scale_and_inset() {
        let mut f = Figure::new("Figure 2");
        let mut a = he("p1", [0.0, 0.0, 4000.0, 4000.0]);
        a.caption = "H&E, colon adenocarcinoma".into();
        let mut b = he("p2", [1000.0, 1000.0, 1000.0, 1000.0]);
        b.caption = "Tumour budding".into();
        b.inset_of = Some("p1".into());
        let mut c = multi("p3");
        c.caption = "Multiplex immunofluorescence".into();
        f.panels = vec![a, b, c];
        let l = legend(&f, None);
        assert!(
            l.starts_with("Figure 2. (a) H&E, colon adenocarcinoma. Scale bar, 200 µm."),
            "{l}"
        );
        assert!(
            l.contains(
                "(b) Tumour budding, magnified from the black box in (a). Scale bar, 100 µm."
            ),
            "{l}"
        );
        assert!(
            l.contains("(c) Multiplex immunofluorescence. DAPI (blue), CD8 (magenta)."),
            "{l}"
        );
    }

    #[test]
    fn methods_report_adjustments() {
        let mut f = Figure::new("F");
        let mut a = he("p1", [0.0, 0.0, 100.0, 100.0]);
        if let Display::Rgb { adjust } = &mut a.display {
            adjust.gamma = 1.2;
        }
        f.panels = vec![a, multi("p2")];
        let m = methods(&f, None);
        assert!(m.contains("gamma 1.20, applied to the whole image"), "{m}");
        assert!(m.contains("DAPI blue display range 0-2000"), "{m}");
        assert!(m.contains("300 dpi"), "{m}");
    }
}
