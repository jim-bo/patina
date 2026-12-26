//! A study's findings as one HTML page and as tables.

use std::fmt::Write;

use patina_stats::survival::{Followed, Hazard, kaplan_meier};

use crate::measure::Case;
use crate::recipe::{Findings, Recipe, line};
use crate::study::{Difference, Tried, short, split};

const GROUPS: [&str; 2] = ["Low risk", "High risk"];

/// What happened to the patients on the way.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Counts {
    pub in_table: usize,
    /// Patients that couldn't be measured, and why.
    pub failed: Vec<(String, String)>,
    pub without_expression: usize,
    /// Patients whose outline leaves out slices within the tumour.
    pub skipped: Vec<(String, usize)>,
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A p-value or false-discovery rate, to print.
pub fn chance(p: Option<f64>) -> String {
    match p {
        None => "–".to_owned(),
        Some(p) if p < 0.0001 => "&lt;0.0001".to_owned(),
        Some(p) if p < 0.001 => format!("{p:.4}"),
        Some(p) => format!("{p:.3}"),
    }
}

fn hazard(h: Option<Hazard>) -> String {
    h.map_or("–".to_owned(), |h| {
        format!("{:.2} ({:.2} to {:.2})", h.ratio, h.low, h.high)
    })
}

/// The page.
pub fn page(recipe: &Recipe, counts: &Counts, found: &Findings) -> String {
    let mut out = String::new();
    let main = &found.tried[0];
    let name = escape(&recipe.name);
    let _ = write!(
        out,
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{name}</title><style>{STYLE}</style></head><body><main>\
         <h1>{name}</h1><p>{}</p>",
        escape(&recipe.about)
    );
    let _ = write!(
        out,
        "<h2>Overall survival</h2><p>{} patients in two groups by {} features of the outlined \
         tumour on CT. Hazard ratio, high against low risk: <b>{}</b>. Log-rank p = <b>{}</b>. \
         The group in which people died more often is called high risk, so the names say nothing \
         that was known beforehand.</p>",
        found.groups.len(),
        found.features.len(),
        hazard(main.hazard),
        chance(main.p)
    );
    out += &curves(&split(&found.groups, &found.patients.followed, 2));
    out += "<h2>Other ways to group the same patients</h2><p>A finding that rests on the tumour, \
            and not on one choice of method, should show in most of these rows. Agreement is the \
            adjusted Rand index with this study's groups: 1 for the same groups, about 0 for \
            chance.</p>";
    out += &tried_table(&found.tried);
    out += "<h2>What else differs between the groups</h2><h3>The patients</h3>";
    out += &differences(&found.clinical);
    out += "<h3>The tumour on CT</h3>";
    out += &differences(&found.tumour);
    if !found.marker_scores.is_empty() {
        out += "<h3>Immune cells, by marker genes</h3><p>Mean log2(1 + expression) of the genes \
                that mark each cell type (Danaher et al. 2017).</p>";
        out += &differences(&found.marker_scores);
    }
    if !found.shares.is_empty() {
        out += "<h3>Immune cells, by share</h3><p>Estimated share of each type among the immune \
                cells, by CIBERSORT's regression (Newman et al. 2015).</p>";
        out += &differences(&found.shares);
    }
    out += "<h2>Patients and method</h2><ul>";
    let _ = write!(out, "<li>{} patients in the table.</li>", counts.in_table);
    if counts.without_expression > 0 {
        let n = counts.without_expression;
        let _ = write!(out, "<li>{n} left out: no gene expression.</li>");
    }
    for (patient, why) in &counts.failed {
        let _ = write!(
            out,
            "<li>{} left out: {}.</li>",
            escape(patient),
            escape(why)
        );
    }
    if !counts.skipped.is_empty() {
        let each: Vec<String> = counts
            .skipped
            .iter()
            .map(|(p, n)| format!("{} ({n})", escape(p)))
            .collect();
        let _ = write!(
            out,
            "<li>Slices between the first and the last outlined one that have no outline, so the \
             tumour is in pieces or was measured too small: {}.</li>",
            each.join(", ")
        );
    }
    let list: Vec<String> = found.features.iter().map(|f| escape(f)).collect();
    let _ = write!(
        out,
        "<li><details><summary>The {} features that made the groups</summary>{}</details></li>\
         <li>q is the false-discovery rate among the rows of the same table.</li>",
        list.len(),
        list.join(", ")
    );
    for note in &recipe.notes {
        let _ = write!(out, "<li>{}</li>", escape(note));
    }
    out += "</ul>";
    if !recipe.sources.is_empty() {
        out += "<h2>Sources</h2><ul>";
        for source in &recipe.sources {
            let _ = write!(out, "<li>{}</li>", escape(source));
        }
        out += "</ul>";
    }
    out += "<p class=\"small\">Made with Patina. For research only: no part of this page is a \
            diagnosis or a prognosis for a patient.</p></main></body></html>\n";
    out
}

fn tried_table(all: &[Tried]) -> String {
    let mut out = "<div class=\"wide\"><table><thead><tr><th>Grouping</th><th>Patients, by rising \
                   risk</th><th>Silhouette</th><th>Log-rank p</th><th>Hazard ratio (95% \
                   CI)</th><th>Agreement</th></tr></thead><tbody>"
        .to_owned();
    let two = |v: Option<f64>| v.map_or("–".to_owned(), |v| format!("{v:.2}"));
    for t in all {
        let sizes: Vec<String> = t.sizes.iter().map(usize::to_string).collect();
        let _ = write!(
            out,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            escape(&t.what),
            sizes.join(" / "),
            two(t.silhouette),
            chance(t.p),
            hazard(t.hazard),
            two(t.agreement)
        );
    }
    out + "</tbody></table></div>"
}

fn differences(all: &[Difference]) -> String {
    let mut out = format!(
        "<div class=\"wide\"><table><thead><tr><th></th><th>{}</th><th>{}</th><th>p</th>\
         <th>q</th></tr></thead><tbody>",
        GROUPS[0], GROUPS[1]
    );
    for d in all {
        let _ = write!(
            out,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            escape(&d.what),
            escape(&d.low),
            escape(&d.high),
            chance(d.p),
            chance(d.q)
        );
    }
    out + "</tbody></table></div>"
}

/// Kaplan-Meier curves, a tick for each patient last seen alive, and how many
/// were still followed at each year.
fn curves(groups: &[Vec<Followed>]) -> String {
    const YEAR: f64 = 365.25;
    let (left, top, width, height) = (92.0, 12.0, 560.0, 260.0);
    let last = groups.iter().flatten().map(|f| f.0).fold(YEAR, f64::max);
    let years = (last / YEAR).ceil();
    let x = |days: f64| left + days / (years * YEAR) * width;
    let y = |alive: f64| top + (1.0 - alive) * height;
    let mut out = "<div class=\"wide\"><svg viewBox=\"0 0 730 372\" role=\"img\" aria-label=\"Kaplan-Meier curves of \
                   overall survival in the two groups\">"
        .to_owned();
    for share in [0, 25, 50, 75, 100] {
        let at = y(f64::from(share) / 100.0);
        let _ = write!(
            out,
            "<line class=\"grid\" x1=\"{left}\" x2=\"{}\" y1=\"{at}\" y2=\"{at}\"/>\
             <text x=\"{}\" y=\"{}\" text-anchor=\"end\">{share}%</text>",
            left + width,
            left - 8.0,
            at + 4.0
        );
    }
    let foot = top + height;
    let _ = write!(
        out,
        "<text x=\"{}\" y=\"{}\" text-anchor=\"middle\">Years after surgery</text>\
         <text x=\"0\" y=\"{}\">At risk</text>",
        left + width / 2.0,
        foot + 38.0,
        foot + 38.0
    );
    for (g, people) in groups.iter().enumerate() {
        let steps = kaplan_meier(people);
        let alive_at = |t: f64| {
            let before = steps.iter().take_while(|s| s.time <= t);
            before.last().map_or(1.0, |s| s.alive)
        };
        let mut path = format!("M{:.1} {:.1}", x(0.0), y(1.0));
        for s in &steps {
            let _ = write!(path, "H{:.1}V{:.1}", x(s.time), y(s.alive));
        }
        let end = people.iter().map(|f| f.0).fold(0.0, f64::max);
        let _ = write!(path, "H{:.1}", x(end));
        let _ = write!(out, "<path class=\"line g{g}\" d=\"{path}\"/>");
        for (time, _) in people.iter().filter(|f| !f.1) {
            let (x, y) = (x(*time), y(alive_at(*time)));
            let _ = write!(
                out,
                "<line class=\"tick g{g}\" x1=\"{x:.1}\" x2=\"{x:.1}\" y1=\"{:.1}\" y2=\"{:.1}\"/>",
                y - 4.0,
                y + 4.0
            );
        }
        let row = foot + 58.0 + 20.0 * g as f64;
        let _ = write!(
            out,
            "<rect class=\"key g{g}\" x=\"0\" y=\"{}\" width=\"10\" height=\"10\"/>\
             <text x=\"15\" y=\"{row}\">{}</text>",
            row - 9.0,
            GROUPS[g]
        );
        for year in 0..=years as usize {
            let t = year as f64 * YEAR;
            let left = people.iter().filter(|f| f.0 >= t).count();
            let _ = write!(
                out,
                "<text x=\"{:.1}\" y=\"{row}\" text-anchor=\"middle\">{left}</text>",
                x(t)
            );
            if g == 0 {
                let _ = write!(
                    out,
                    "<text x=\"{:.1}\" y=\"{}\" text-anchor=\"middle\">{year}</text>",
                    x(t),
                    foot + 18.0
                );
            }
        }
    }
    // What the pointer reads off: both curves at each year.
    for year in 0..years as usize {
        let t = year as f64 * YEAR;
        let mut say = format!("{year} years after surgery");
        for (g, people) in groups.iter().enumerate() {
            let steps = kaplan_meier(people);
            let alive = steps.iter().take_while(|s| s.time <= t).last();
            let alive = alive.map_or(1.0, |s| s.alive) * 100.0;
            let _ = write!(say, "\n{}: {alive:.0}% alive", GROUPS[g]);
        }
        let half = width / years / 2.0;
        let _ = write!(
            out,
            "<rect class=\"hover\" x=\"{:.1}\" y=\"{top}\" width=\"{:.1}\" \
             height=\"{height}\"><title>{say}</title></rect>",
            x(t) - half,
            2.0 * half
        );
    }
    out + "</svg></div><p class=\"small\">A tick marks a patient last known alive then.</p>"
}

const STYLE: &str = ":root{color-scheme:light dark;--back:#fff;--ink:#191919;--soft:#666;\
    --rule:#ddd;--g0:#257de0;--g1:#f47230}\
    @media(prefers-color-scheme:dark){:root{--back:#191919;--ink:#efefef;--soft:#9c9c9c;\
    --rule:#3a3a3a;--g0:#338ced;--g1:#e76624}}\
    body{margin:0;background:var(--back);color:var(--ink);font:16px/1.5 system-ui,sans-serif}\
    main{max-width:760px;margin:0 auto;padding:24px 16px 48px}h1{font-size:26px;line-height:1.25}\
    h2{font-size:20px;margin-top:36px}h3{font-size:16px;margin-top:24px}\
    .wide{overflow-x:auto}table{border-collapse:collapse;width:100%;font-size:14px;\
    font-variant-numeric:tabular-nums}th,td{text-align:left;vertical-align:top;\
    padding:6px 12px 6px 0;border-bottom:1px solid var(--rule)}th{color:var(--soft);\
    font-weight:500}td{overflow-wrap:break-word}.small{font-size:13px;color:var(--soft)}\
    svg{width:100%;min-width:600px;height:auto}svg text{fill:var(--soft);font:12px system-ui,sans-serif}\
    .grid{stroke:var(--rule)}.line{fill:none;stroke-width:2;stroke-linejoin:round}\
    .tick{stroke-width:1.5}.line.g0,.tick.g0{stroke:var(--g0)}.line.g1,.tick.g1{stroke:var(--g1)}\
    .key.g0{fill:var(--g0)}.key.g1{fill:var(--g1)}.hover{fill:transparent}\
    .hover:hover{fill:var(--soft);fill-opacity:.12}";

/// Each patient's group, follow-up and tumour volume.
pub fn groups_csv(found: &Findings, volume: &[f64]) -> String {
    let mut out = line(["patient", "group", "days", "died", "tumour_volume_mm3"].into_iter());
    let cases: &[Case] = &found.patients.cases;
    for (p, case) in cases.iter().enumerate() {
        let (days, died) = found.patients.followed[p];
        let row = [
            case.patient.clone(),
            GROUPS[found.groups[p]].to_lowercase(),
            days.to_string(),
            u8::from(died).to_string(),
            short(volume[p]),
        ];
        out += &line(row.iter().map(String::as_str));
    }
    out
}

/// Every comparison of the two groups.
pub fn differences_csv(found: &Findings) -> String {
    let mut out = line(["table", "variable", "low_risk", "high_risk", "p", "q"].into_iter());
    for (table, rows) in [
        ("patients", &found.clinical),
        ("tumour", &found.tumour),
        ("marker scores", &found.marker_scores),
        ("shares", &found.shares),
    ] {
        for d in rows {
            let of = |v: Option<f64>| v.map_or(String::new(), |v| v.to_string());
            let row = [
                table.into(),
                d.what.clone(),
                d.low.clone(),
                d.high.clone(),
                of(d.p),
                of(d.q),
            ];
            out += &line(row.iter().map(String::as_str));
        }
    }
    out
}
