//! Changes to a figure from JSON arguments, shared by the desktop app's
//! `figure.*` commands and the server's figure routes, so both take the
//! same arguments and refuse the same mistakes.
//!
//! Every function here works on a [`Figure`] alone. Where a panel comes
//! from (the viewer, a server slide) is the caller's business.

use crate::Issue;
use serde_json::{Value, json};

use crate::render::Rendered;
use crate::{
    Corner, Deficiency, Display, Figure, Letters, Mark, PRESETS, Panel, check, export::Format,
    legend, preset,
};

/// A colour argument: `#rrggbb` or one of a few names. `None` when absent.
pub fn color_arg(v: &Value) -> Result<Option<[u8; 3]>, String> {
    let Some(s) = v.as_str() else {
        return Ok(None);
    };
    let s = s.trim().trim_start_matches('#');
    let named = match s {
        "black" => Some([0, 0, 0]),
        "white" => Some([255, 255, 255]),
        "yellow" => Some([255, 221, 0]),
        "cyan" => Some([0, 220, 255]),
        "magenta" => Some([255, 0, 255]),
        _ => None,
    };
    if named.is_some() {
        return Ok(named);
    }
    if s.len() != 6 || !s.is_ascii() {
        return Err(format!(
            "colour is #rrggbb or black, white, yellow, cyan, magenta, not {s}"
        ));
    }
    let p = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| e.to_string());
    Ok(Some([p(0)?, p(2)?, p(4)?]))
}

/// A rectangle argument, `[x, y, width, height]` in level-0 pixels.
pub fn rect_arg(v: &Value, what: &str) -> Result<Option<[f64; 4]>, String> {
    let Some(a) = v.as_array() else {
        return Ok(None);
    };
    let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
    if n.len() != 4 || n[2] <= 0.0 || n[3] <= 0.0 {
        return Err(format!(
            "{what} is [x, y, width, height] in level-0 pixels, width and height above 0"
        ));
    }
    Ok(Some([n[0], n[1], n[2], n[3]]))
}

/// The panel `args.panel` names (letter or id), or the last panel.
pub fn panel_index(fig: &Figure, args: &Value) -> Result<usize, String> {
    match args["panel"].as_str() {
        Some(k) => fig.find(k).ok_or_else(|| format!("no panel {k}")),
        None => fig
            .panels
            .len()
            .checked_sub(1)
            .ok_or_else(|| "the figure has no panels".into()),
    }
}

/// Page settings: name, preset or width_mm, columns, gutter_mm, dpi,
/// font_pt, letter_pt, letters.
pub fn set(fig: &mut Figure, args: &Value) -> Result<(), String> {
    if let Some(n) = args["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        fig.name = n.to_owned();
    }
    if let Some(p) = args["preset"].as_str() {
        fig.width_mm = preset(p)
            .ok_or_else(|| {
                let ids: Vec<&str> = PRESETS.iter().map(|p| p.id).collect();
                format!("preset is one of {}", ids.join(", "))
            })?
            .width_mm;
    }
    if let Some(w) = args["width_mm"].as_f64() {
        if !(20.0..=500.0).contains(&w) {
            return Err("width_mm is between 20 and 500".into());
        }
        fig.width_mm = w;
    }
    if let Some(c) = args["columns"].as_u64() {
        fig.columns = c.clamp(1, 8) as u32;
    }
    if let Some(g) = args["gutter_mm"].as_f64() {
        fig.gutter_mm = g.clamp(0.0, 20.0);
    }
    if let Some(d) = args["dpi"].as_f64() {
        if !(72.0..=1200.0).contains(&d) {
            return Err("dpi is between 72 and 1200".into());
        }
        fig.dpi = d;
    }
    if let Some(p) = args["font_pt"].as_f64() {
        fig.font_pt = p.clamp(4.0, 24.0);
    }
    if let Some(p) = args["letter_pt"].as_f64() {
        fig.letter_pt = p.clamp(4.0, 36.0);
    }
    if let Some(l) = args["letters"].as_str() {
        fig.letters = Letters::parse(l)?;
    }
    Ok(())
}

/// Start a panel from a slide region: caption and group from `args`.
pub fn new_panel(
    fig: &Figure,
    slide: crate::SlideRef,
    region: [f64; 4],
    display: Display,
    args: &Value,
) -> Panel {
    let mut p = Panel::new(fig.next_id(), slide, region, display);
    p.caption = args["caption"].as_str().unwrap_or("").to_owned();
    p.group = args["group"]
        .as_str()
        .filter(|g| !g.is_empty())
        .map(str::to_owned);
    p
}

/// Add a magnified inset of `region` on panel `parent`, right after the
/// parent and any insets it already has. Caption and colour from `args`.
/// Returns the new panel's index.
pub fn add_inset(
    fig: &mut Figure,
    parent: usize,
    region: [f64; 4],
    args: &Value,
) -> Result<usize, String> {
    let base = fig
        .panels
        .get(parent)
        .cloned()
        .ok_or_else(|| format!("no panel {}", parent + 1))?;
    let mut p = Panel::new(
        fig.next_id(),
        base.slide.clone(),
        region,
        base.display.clone(),
    );
    p.inset_of = Some(base.id.clone());
    p.caption = args["caption"].as_str().unwrap_or("").to_owned();
    p.color = color_arg(&args["color"])?;
    p.group = base.group.clone();
    let mut at = parent + 1;
    while at < fig.panels.len() && fig.panels[at].inset_of.as_deref() == Some(base.id.as_str()) {
        at += 1;
    }
    fig.panels.insert(at, p);
    Ok(at)
}

/// Change one panel: caption, show_caption, channel_key, group, scale_bar,
/// scale_bar_um, scale_bar_position, color, region.
pub fn edit_panel(fig: &mut Figure, i: usize, args: &Value) -> Result<(), String> {
    let p = fig.panels.get_mut(i).ok_or("no such panel")?;
    if let Some(c) = args["caption"].as_str() {
        p.caption = c.to_owned();
    }
    if let Some(b) = args["show_caption"].as_bool() {
        p.show_caption = b;
    }
    if let Some(b) = args["channel_key"].as_bool() {
        p.channel_key = b;
    }
    if let Some(g) = args.get("group") {
        p.group = g.as_str().filter(|g| !g.is_empty()).map(str::to_owned);
    }
    if let Some(b) = args["scale_bar"].as_bool() {
        p.scale_bar.show = b;
    }
    if let Some(v) = args.get("scale_bar_um") {
        p.scale_bar.length_um = v.as_f64().filter(|l| *l > 0.0);
    }
    if let Some(s) = args["scale_bar_position"].as_str() {
        p.scale_bar.position = Corner::parse(s)?;
    }
    if args.get("color").is_some() {
        p.color = color_arg(&args["color"])?;
    }
    if let Some(r) = rect_arg(&args["region"], "region")? {
        p.region = r;
    }
    Ok(())
}

/// Remove a panel; its insets become plain panels.
pub fn remove(fig: &mut Figure, i: usize) -> Result<Panel, String> {
    if i >= fig.panels.len() {
        return Err("no such panel".into());
    }
    let gone = fig.panels.remove(i);
    for p in &mut fig.panels {
        if p.inset_of.as_deref() == Some(gone.id.as_str()) {
            p.inset_of = None;
        }
    }
    Ok(gone)
}

/// Move a panel `to` a position (from 1) or `by` a number of places.
pub fn move_panel(fig: &mut Figure, i: usize, args: &Value) -> Result<(), String> {
    let n = fig.panels.len();
    if i >= n {
        return Err("no such panel".into());
    }
    let to = match (args["to"].as_u64(), args["by"].as_i64()) {
        (Some(t), _) => (t.max(1) as usize - 1).min(n - 1),
        (None, Some(b)) => (i as i64 + b).clamp(0, n as i64 - 1) as usize,
        _ => return Err("pass to (a position from 1) or by (-1 earlier, 1 later)".into()),
    };
    let p = fig.panels.remove(i);
    fig.panels.insert(to, p);
    Ok(())
}

/// Add a mark (arrow, box or text) to a panel, or clear its marks.
pub fn mark(fig: &mut Figure, i: usize, args: &Value) -> Result<(), String> {
    let color = color_arg(&args["color"])?;
    let p = fig.panels.get_mut(i).ok_or("no such panel")?;
    if args["clear"].as_bool() == Some(true) {
        p.marks.clear();
        return Ok(());
    }
    let default = if p.display.is_rgb() {
        [0, 0, 0]
    } else {
        [255, 255, 255]
    };
    let color = color.unwrap_or(default);
    let m = if let Some(a) = args["arrow"].as_array() {
        let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
        if n.len() != 4 {
            return Err("arrow is [x0, y0, x1, y1] in level-0 pixels, pointing at x1, y1".into());
        }
        Mark::Arrow {
            from: [n[0], n[1]],
            to: [n[2], n[3]],
            color,
        }
    } else if let Some(r) = rect_arg(&args["box"], "box")? {
        Mark::Box { rect: r, color }
    } else if let Some(t) = args["text"].as_str() {
        let at: Vec<f64> = args["at"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        if at.len() != 2 {
            return Err("text needs at: [x, y] in level-0 pixels".into());
        }
        Mark::Text {
            at: [at[0], at[1]],
            text: t.to_owned(),
            color,
        }
    } else {
        return Err("pass arrow, box or text (with at), or clear".into());
    };
    p.marks.push(m);
    Ok(())
}

/// The `simulate` argument: a colour-vision deficiency to preview.
pub fn simulate_arg(v: &Value) -> Result<Option<Deficiency>, String> {
    v.as_str().map(Deficiency::parse).transpose()
}

/// The figure as an agent or a person reads it: page settings, each panel
/// with its letter and where it sits on the page, the issues found without
/// reading pixels, and a draft legend.
pub fn summary(fig: &Figure, phi: Vec<Issue>) -> Value {
    let lay = crate::layout(fig);
    let issues = [phi, check::check(fig)].concat();
    let panels: Vec<Value> = fig
        .panels
        .iter()
        .enumerate()
        .zip(&lay.panels)
        .map(|((i, p), placed)| {
            json!({
                "id": p.id,
                "letter": fig.letter(i),
                "slide": p.slide.name,
                "slide_id": p.slide.id,
                "region": p.region,
                "caption": p.caption,
                "inset_of": p.inset_of,
                "group": p.group,
                "scale_bar": p.scale_bar.show,
                "kind": if p.display.is_rgb() { "brightfield" } else { "channels" },
                "channels": p.display.visible().iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
                "marks": p.marks.len(),
                "placed_mm": [placed.x, placed.y, placed.w, placed.h],
            })
        })
        .collect();
    json!({
        "name": fig.name,
        "width_mm": lay.width_mm,
        "height_mm": (lay.height_mm * 100.0).round() / 100.0,
        "columns": fig.columns,
        "gutter_mm": fig.gutter_mm,
        "dpi": fig.dpi,
        "font_pt": fig.font_pt,
        "letter_pt": fig.letter_pt,
        "letters": fig.letters,
        "panels": panels,
        "issues": issues,
        "legend": legend::legend(fig, None),
    })
}

/// What an export records beside the file: the figure itself, how each
/// panel came out, the issues and the legend and methods text. Enough to
/// make the figure again and to audit it.
pub fn sidecar(
    fig: &Figure,
    r: &Rendered,
    format: Format,
    simulate: Option<Deficiency>,
    file: Option<String>,
    phi: Vec<Issue>,
) -> Value {
    let mut iss = [phi, check::check(fig)].concat();
    if (r.dpi - fig.dpi).abs() > 1e-6 {
        // Enlargement is judged again at the resolution rendered.
        iss.retain(|i| i.code != "upsampled");
    }
    iss.extend(check::check_rendered(fig, r));
    json!({
        "figure": fig,
        "file": file,
        "format": format.extension(),
        "width_px": r.width,
        "height_px": r.height,
        "width_mm": r.layout.width_mm,
        "height_mm": (r.layout.height_mm * 100.0).round() / 100.0,
        "dpi": r.dpi,
        "simulate": simulate.map(Deficiency::name),
        "panels": r.info,
        "issues": iss,
        "legend": legend::legend(fig, Some(r)),
        "methods": legend::methods(fig, Some(r)),
    })
}

/// A figure from a figure file or an export's sidecar.
pub fn parse(v: Value) -> Result<Figure, String> {
    let v = if v.get("figure").is_some() {
        v["figure"].clone()
    } else {
        v
    };
    serde_json::from_value(v).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::he;

    fn fig() -> Figure {
        let mut f = Figure::new("F");
        f.panels.push(he("p1", [0.0, 0.0, 1000.0, 1000.0]));
        f
    }

    #[test]
    fn insets_follow_their_parent_and_removing_a_parent_frees_them() {
        let mut f = fig();
        f.panels.push(he("p2", [0.0, 0.0, 10.0, 10.0]));
        let at = add_inset(
            &mut f,
            0,
            [10.0, 10.0, 100.0, 100.0],
            &json!({"color": "yellow"}),
        )
        .unwrap();
        assert_eq!(at, 1);
        assert_eq!(f.panels[1].inset_of.as_deref(), Some("p1"));
        assert_eq!(f.panels[1].color, Some([255, 221, 0]));
        let at2 = add_inset(&mut f, 0, [20.0, 20.0, 50.0, 50.0], &json!({})).unwrap();
        assert_eq!(at2, 2);
        remove(&mut f, 0).unwrap();
        assert!(f.panels.iter().all(|p| p.inset_of.is_none()));
    }

    #[test]
    fn arguments_are_checked() {
        let mut f = fig();
        assert!(set(&mut f, &json!({"preset": "huge"})).is_err());
        assert!(set(&mut f, &json!({"dpi": 10})).is_err());
        set(
            &mut f,
            &json!({"preset": "single", "columns": 3, "letters": "upper"}),
        )
        .unwrap();
        assert_eq!(f.width_mm, 89.0);
        assert_eq!(f.columns, 3);
        assert!(color_arg(&json!("#12345")).is_err());
        assert!(color_arg(&json!("#ééé")).is_err());
        assert_eq!(color_arg(&json!("#ff0080")).unwrap(), Some([255, 0, 128]));
        assert!(rect_arg(&json!([0, 0, 0, 5]), "region").is_err());
        assert!(mark(&mut f, 0, &json!({})).is_err());
        mark(&mut f, 0, &json!({"arrow": [0, 0, 10, 10]})).unwrap();
        assert_eq!(f.panels[0].marks.len(), 1);
        edit_panel(
            &mut f,
            0,
            &json!({"caption": "H&E", "scale_bar_position": "top-left"}),
        )
        .unwrap();
        assert_eq!(f.panels[0].caption, "H&E");
        assert!(panel_index(&f, &json!({"panel": "z"})).is_err());
        assert_eq!(panel_index(&f, &json!({"panel": "A"})).unwrap(), 0);
        let s = summary(&f, Vec::new());
        assert_eq!(s["panels"][0]["letter"], "A");
        assert_eq!(parse(json!({"figure": f.clone()})).unwrap(), f);
    }
}
