//! What a study found, as one HTML page and as a table.

use std::collections::BTreeMap;
use std::fmt::Write;

use patina_stats::{Confusion, auc, bootstrap_ci, brier, seed_of, share_interval};

use crate::local::{Shares, other_draws};
use crate::run::{Opened, Score, Trained, cut_off};
use crate::split::FEWEST;
use crate::study::{Patients, Recipe, many};

/// Resamples behind an interval.
const REPEATS: usize = 2000;
/// How many of the patients it got most wrong are named.
const WORST: usize = 10;

/// Which model's score.
pub type Pick = fn(&Score) -> Option<f64>;

/// A number with its 95% interval.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measure {
    pub value: f64,
    pub interval: Option<(f64, f64)>,
}

impl Measure {
    fn text(self) -> String {
        match self.interval {
            Some((low, high)) => format!("{:.2} ({low:.2} to {high:.2})", self.value),
            None => format!("{:.2}", self.value),
        }
    }
}

/// The AUROC of `these` patients, each held only against others of the same
/// fold. Folds were scored by different models. Held against each other, they
/// would come out below 0.5 where there is nothing to find: a fold with few
/// positive patients leaves more of them to learn from, which raises all its
/// scores.
fn within(scores: &[Score], by: Pick, these: &[usize]) -> Option<f64> {
    let mut folds: BTreeMap<Option<usize>, Vec<(f64, bool)>> = BTreeMap::new();
    for i in these {
        let s = &scores[*i];
        let mine = folds.entry(s.fold).or_default();
        mine.push((by(s)?, s.positive));
    }
    let (mut won, mut pairs) = (0.0, 0.0);
    for mine in folds.values() {
        let positive = mine.iter().filter(|s| s.1).count();
        let n = (positive * (mine.len() - positive)) as f64;
        won += auc(mine).unwrap_or(0.0) * n;
        pairs += n;
    }
    (pairs > 0.0).then_some(won / pairs)
}

/// How well `by` tells the patients apart. The interval is over patients.
pub fn area(scores: &[Score], by: Pick) -> Option<Measure> {
    let all: Vec<usize> = (0..scores.len()).collect();
    let of = |these: &[usize]| within(scores, by, these);
    Some(Measure {
        value: of(&all)?,
        interval: bootstrap_ci(all.len(), REPEATS, seed_of("area"), 0.95, of),
    })
}

/// How much better the network is than `than`, on the same patients.
pub fn gain(scores: &[Score], than: Pick) -> Option<Measure> {
    let all: Vec<usize> = (0..scores.len()).collect();
    let of = |these: &[usize]| Some(within(scores, NETWORK, these)? - within(scores, than, these)?);
    Some(Measure {
        value: of(&all)?,
        interval: bootstrap_ci(all.len(), REPEATS, seed_of("gain"), 0.95, of),
    })
}

/// Sensitivity and specificity from `cut_off` up.
pub fn at_cut_off(scores: &[Score], cut_off: f64) -> [(usize, usize); 2] {
    let c = Confusion::from_pairs(
        &scores
            .iter()
            .map(|s| (s.attention >= cut_off, s.positive))
            .collect::<Vec<_>>(),
    );
    [(c.tp, c.tp + c.fn_), (c.tn, c.tn + c.fp)]
}

fn share(what: &str, (k, n): (usize, usize)) -> String {
    let between = share_interval(k, n).map_or(String::new(), |(low, high)| {
        format!(" ({:.0}% to {:.0}%)", low * 100.0, high * 100.0)
    });
    let part = k as f64 / n.max(1) as f64 * 100.0;
    format!("<tr><td>{what}</td><td>{k} of {n}</td><td>{part:.0}%{between}</td></tr>")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const NETWORK: Pick = |s| Some(s.attention);
const AVERAGE: Pick = |s| Some(s.average);
const CLINICAL: Pick = |s| s.clinical;

/// The few lines that the command prints.
pub fn summary(what: &str, scores: &[Score]) -> String {
    let mut out = String::new();
    for (name, by) in [
        ("Attention model", NETWORK),
        ("Average of all tiles", AVERAGE),
        ("Clinical columns", CLINICAL),
    ] {
        if let Some(m) = area(scores, by) {
            out += &format!("{what}, {name}: AUROC {}\n", m.text());
        }
    }
    out
}

/// The page. `looks` are all times the test set was opened.
pub fn page(recipe: &Recipe, patients: &Patients, trained: &Trained, looks: &[Opened]) -> String {
    let name = escape(&recipe.name);
    let mut out = format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{name}</title><style>{STYLE}</style></head><body><main><h1>{name}</h1>\
         <p>{}</p><p>Predicts <b>{}</b>: {} against {}.</p>",
        escape(&recipe.about),
        escape(&recipe.outcome.column),
        escape(&recipe.outcome.positive.join(", ")),
        escape(&recipe.outcome.negative.join(", ")),
    );
    let look = looks.last().filter(|l| l.times_trained == trained.times);
    match look {
        Some(l) => {
            out += "<h2>On the test set</h2>";
            out += &result(&l.scores, l.cut_off, &origin(l, trained));
        }
        None if recipe.test.is_some() => {
            out += "<p class=\"note\">The test set has not been opened for this training. What \
                    follows is on the training patients.</p>";
        }
        None => {
            out += "<p class=\"note\">This study has no test set. A result on the training \
                    patients alone is often too good.</p>";
        }
    }
    let _ = write!(
        out,
        "<h2>On the training patients</h2><p>Each was scored by a model that had not seen them or \
         anyone else from their {}.</p>",
        if recipe.hospital.is_some() {
            "hospital"
        } else {
            "fold"
        }
    );
    out += "<p>Their scores were then used to bring the models to one scale and to set the \
                cut-off, so sensitivity, specificity and percentages here are often a little better \
                than on new patients.</p>";
    let origin = format!(
        "This cut-off finds {:.0}% of the positive training patients.",
        trained.sensitivity * 100.0
    );
    out += &result(&trained.scores, trained.cut_off, &origin);
    out += &choices(trained);
    out += &notes(recipe, patients, trained, looks);
    out += "<p class=\"small\">Made with Patina. For research only: no part of this page is a \
            diagnosis or a prediction for the care of a patient.</p></main></body></html>\n";
    out
}

/// Where the cut-off of a look at the test set comes from, and what else it
/// could have been.
fn origin(look: &Opened, trained: &Trained) -> String {
    let least = trained.sensitivity * 100.0;
    if look.known.is_empty() {
        return format!("This cut-off finds {least:.0}% of the positive training patients.");
    }
    let n = look.known.len();
    let mut out = format!(
        "{n} known positive patients of the test set, drawn by chance, set this cut-off, to find \
         {least:.0}% of new ones. They are left out of all results here."
    );
    let share =
        |(right, all): (usize, usize)| format!("{:.0}%", right as f64 / all.max(1) as f64 * 100.0);
    let [found, spared] = at_cut_off(&look.scores, trained.cut_off);
    let _ = write!(
        out,
        "</p><p>With the training patients' cut-off, {}, the sensitivity would have been {} and the \
         specificity {}.",
        digits(trained.cut_off),
        share(found),
        share(spared)
    );
    let all = [&look.known[..], &look.scores].concat();
    if let Some([middle, low, high]) = other_draws(&all, n, trained.sensitivity) {
        let of = |by: fn(Shares) -> f64| {
            let [m, l, h] = [middle, low, high].map(|s| by(s) * 100.0);
            format!("{m:.0}% ({l:.0}% to {h:.0}%)")
        };
        let _ = write!(
            out,
            "</p><p>It depends on who was drawn. Over 1,000 other draws, the sensitivity was {} and \
             the specificity {}: the middle, and the range of 95% of them.",
            of(|s| s.sensitivity),
            of(|s| s.specificity)
        );
    }
    out
}

/// What the cut-off did on the test set, in words.
pub fn at_the_cut_off(look: &Opened) -> String {
    let [(found, positive), (spared, negative)] = at_cut_off(&look.scores, look.cut_off);
    let by = match look.known.len() {
        0 => "the training patients' cut-off".to_owned(),
        n => format!("the cut-off of {n} known patients, who are not tested"),
    };
    format!(
        "Test set, with {by}: {found} of {positive} positive found, {spared} of {negative} negative \
         left alone\n"
    )
}

/// All that is said of a set of scored patients.
fn result(scores: &[Score], cut_off: f64, origin: &str) -> String {
    let positive = scores.iter().filter(|s| s.positive).count();
    let negative = scores.len() - positive;
    let mut out = format!(
        "<p>{}, {positive} positive and {negative} negative.</p>",
        many(scores.len(), "patient")
    );
    if positive.min(negative) < FEWEST {
        let _ = write!(
            out,
            "<p class=\"note\">Fewer than {FEWEST} patients on one side, so this says little.</p>"
        );
    }
    out += "<div class=\"wide\"><table><thead><tr><th>Model</th><th>AUROC (95% CI)</th>\
            <th>Attention model better by</th></tr></thead><tbody>";
    for (name, by, own) in [
        ("Attention model", NETWORK, true),
        ("Average of all tiles, without attention", AVERAGE, false),
        ("Clinical columns only", CLINICAL, false),
    ] {
        let Some(m) = area(scores, by) else { continue };
        let better = (!own).then(|| gain(scores, by)).flatten();
        let better = better.map_or(String::new(), Measure::text);
        let _ = write!(
            out,
            "<tr><td>{name}</td><td>{}</td><td>{better}</td></tr>",
            m.text()
        );
    }
    out += "</tbody></table></div><p class=\"small\">The AUROC is the chance that a positive \
            patient scores higher than a negative one: 0.5 is guessing, 1 is perfect. Training \
            patients are compared within their fold. Where the \
            interval of the last column includes 0, the attention model may be no better.</p>";

    let [found, spared] = at_cut_off(scores, cut_off);
    let _ = write!(
        out,
        "<h3>With a cut-off</h3><p>Scores of {} or more count as positive. {origin}</p><div class=\"wide\"><table><tbody>{}{}\
         </tbody></table></div>",
        digits(cut_off),
        share("Sensitivity: positive patients found", found),
        share("Specificity: negative patients left alone", spared)
    );
    out += &calibration(scores);
    out += &hospitals(scores, cut_off);
    out += &worst(scores);
    out
}

/// A cut-off to find `share` of the positive patients: its value, the
/// specificity it gives, and how far that moves with the patients there
/// happen to be.
fn choice(scores: &[Score], share: f64) -> (f64, Measure) {
    let spared = |cut: f64, among: &mut dyn Iterator<Item = &Score>| {
        let (mut n, mut below) = (0, 0);
        for s in among.filter(|s| !s.positive) {
            n += 1;
            below += usize::from(s.attention < cut);
        }
        (n > 0).then(|| f64::from(below as u32) / f64::from(n as u32))
    };
    let cut = cut_off(scores, share);
    let interval = bootstrap_ci(scores.len(), REPEATS, seed_of("choice"), 0.95, |these| {
        let mine = || these.iter().map(|i| &scores[*i]);
        mine().any(|s| s.positive).then_some(())?;
        spared(cut_off(mine(), share), &mut mine())
    });
    let value = spared(cut, &mut scores.iter()).unwrap_or(0.0);
    (cut, Measure { value, interval })
}

/// A specificity that may be this much higher or lower says little.
const WIDE: f64 = 0.3;

/// The range of the cut-off's specificity, where it is too wide to rely on.
fn unsettled(trained: &Trained) -> Option<(f64, f64)> {
    let range = choice(&trained.scores, trained.sensitivity).1.interval;
    range.filter(|(low, high)| high - low > WIDE)
}

/// A word before the test set is opened, if the cut-off is unlikely to hold.
pub fn caution(trained: &Trained) -> String {
    unsettled(trained).map_or(String::new(), |(low, high)| {
        format!(
            "Note: the cut-off is not settled. With these patients its specificity could be \
             anything from {:.0}% to {:.0}%. See \"Other cut-offs\" in the report before you open \
             the test set.\n",
            low * 100.0,
            high * 100.0
        )
    })
}

/// What other cut-offs would give, for choosing before the test set is
/// opened.
fn choices(trained: &Trained) -> String {
    let mut shares = vec![0.95, 0.9, 0.8, 0.7];
    if !shares.contains(&trained.sensitivity) {
        shares.push(trained.sensitivity);
        shares.sort_by(|a, b| b.total_cmp(a));
    }
    let mut out = "<h3>Other cut-offs</h3><div class=\"wide\"><table><thead><tr>\
                   <th>Positive patients to find</th><th>Cut-off</th>\
                   <th>Specificity (95% CI)</th></tr></thead><tbody>"
        .to_owned();
    for share in shares {
        let (cut, spared) = choice(&trained.scores, share);
        let range = spared.interval.map_or(String::new(), |(low, high)| {
            format!(" ({:.0}% to {:.0}%)", low * 100.0, high * 100.0)
        });
        let _ = write!(
            out,
            "<tr><td>{:.0}%{}</td><td>{}</td><td>{:.0}%{range}</td></tr>",
            share * 100.0,
            if share == trained.sensitivity {
                ", as set"
            } else {
                ""
            },
            digits(cut),
            spared.value * 100.0,
        );
    }
    out += "</tbody></table></div>";
    if let Some((low, high)) = unsettled(trained) {
        let _ = write!(
            out,
            "<p class=\"note\"><b>The cut-off is not settled.</b> With these patients its \
             specificity could be anything from {:.0}% to {:.0}%, because it hangs on the few \
             positive patients who score lowest. Don't expect it to hold on new patients. A lower \
             <code>sensitivity</code> in the study file, chosen before the test set is opened, or \
             more positive patients would settle it.</p>",
            low * 100.0,
            high * 100.0
        );
    }
    out
}

/// Whether a score of 30% means 30%: patients in five groups by score.
fn calibration(scores: &[Score]) -> String {
    let mut by_score: Vec<(f64, bool)> = scores.iter().map(|s| (s.attention, s.positive)).collect();
    by_score.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = "<h3>Are the scores true as percentages?</h3><div class=\"wide\"><table><thead>\
                   <tr><th>Patients by score</th><th>Mean score</th><th>Positive in fact</th></tr>\
                   </thead><tbody>"
        .to_owned();
    let n = by_score.len();
    for g in 0..5 {
        let mine = &by_score[n * g / 5..n * (g + 1) / 5];
        if mine.is_empty() {
            continue;
        }
        let mean = mine.iter().map(|s| s.0).sum::<f64>() / mine.len() as f64;
        let positive = mine.iter().filter(|s| s.1).count();
        let _ = write!(
            out,
            "<tr><td>{} of 5: {}</td><td>{:.0}%</td><td>{:.0}%</td></tr>",
            g + 1,
            many(mine.len(), "patient"),
            mean * 100.0,
            positive as f64 / mine.len() as f64 * 100.0
        );
    }
    out += "</tbody></table></div>";
    if let Some(b) = brier(&by_score) {
        let rate = by_score.iter().filter(|s| s.1).count() as f64 / n as f64;
        let _ = write!(
            out,
            "<p class=\"small\">Brier score {b:.3}, where 0 is perfect and {:.3} is what the same \
             score for everybody would get.</p>",
            rate * (1.0 - rate)
        );
    }
    out
}

fn hospitals(scores: &[Score], cut_off: f64) -> String {
    let mut by: BTreeMap<&str, Vec<Score>> = BTreeMap::new();
    for s in scores {
        if let Some(h) = &s.hospital {
            by.entry(h).or_default().push(s.clone());
        }
    }
    if by.len() < 2 {
        return String::new();
    }
    let mut out = "<h3>By hospital</h3><div class=\"wide\"><table><thead><tr><th>Hospital</th>\
                   <th>Patients</th><th>Positive</th><th>Found</th><th>Negative called positive\
                   </th><th>AUROC</th></tr></thead><tbody>"
        .to_owned();
    for (name, mine) in by {
        let [found, spared] = at_cut_off(&mine, cut_off);
        // Fewer, and it would swing from 0 to 1 by a patient.
        let enough = found.1 >= FEWEST && spared.1 >= FEWEST;
        let area = enough.then(|| area(&mine, NETWORK)).flatten();
        let _ = write!(
            out,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            escape(name),
            mine.len(),
            found.1,
            found.0,
            spared.1 - spared.0,
            area.map_or("–".to_owned(), Measure::text)
        );
    }
    let _ = write!(
        out,
        "</tbody></table></div><p class=\"small\">An AUROC is given from {FEWEST} positive and \
         {FEWEST} negative patients up.</p>"
    );
    out
}

fn worst(scores: &[Score]) -> String {
    let off = |s: &Score| (s.attention - f64::from(u8::from(s.positive))).abs();
    let mut all: Vec<&Score> = scores.iter().collect();
    all.sort_by(|a, b| off(b).total_cmp(&off(a)));
    let mut out = "<h3>Furthest off</h3><div class=\"wide\"><table><thead><tr><th>Patient</th>\
                   <th>Score</th><th>In fact</th></tr></thead><tbody>"
        .to_owned();
    for s in all.into_iter().take(WORST) {
        let _ = write!(
            out,
            "<tr><td>{}</td><td>{:.0}%</td><td>{}</td></tr>",
            escape(&s.patient),
            s.attention * 100.0,
            if s.positive { "positive" } else { "negative" }
        );
    }
    out + "</tbody></table></div>"
}

/// The licence of an encoder that Patina knows.
fn licence(encoder: &str) -> Option<String> {
    let all = patina_analysis::fetch::catalogue().models;
    let offer = all
        .into_iter()
        .find(|m| m.name.eq_ignore_ascii_case(encoder))?;
    Some(offer.licence)
}

/// A score with three decimals, or as many as it takes to tell it from 0.
fn digits(score: f64) -> String {
    let more = if score > 0.0 && score < 0.01 {
        1 - score.log10().floor() as i32
    } else {
        3
    };
    format!("{score:.*}", more.clamp(3, 12) as usize)
}

/// `2026-12-29T01:32:28Z` as `2026-12-29 01:32 UTC`.
fn day(when: &str) -> String {
    match (when.get(..10), when.get(11..16)) {
        (Some(day), Some(time)) => format!("{day} {time} UTC"),
        _ => escape(when),
    }
}

fn notes(recipe: &Recipe, patients: &Patients, trained: &Trained, looks: &[Opened]) -> String {
    let mut all = Vec::new();
    all.push(format!(
        "Patients' places were locked on {}. Trained on {}; the slowest fold \
         took {}.",
        day(&trained.locked),
        day(&trained.trained),
        many((trained.seconds / 60.0).ceil() as usize, "minute")
    ));
    if trained.times > 1 {
        all.push(format!(
            "<b>Trained {} times.</b> Settings chosen by comparing results on the training \
             patients make those results too good.",
            trained.times
        ));
    }
    match looks {
        [] => {}
        [one] => all.push(format!(
            "The test set was opened once, on {}.",
            day(&one.opened)
        )),
        more => {
            let when: Vec<String> = more.iter().map(|l| day(&l.opened)).collect();
            all.push(format!(
                "<b>The test set was opened {} times</b>: {}. Each look makes its result less \
                 trustworthy, because what is tried next may have been chosen by it.",
                more.len(),
                when.join(", ")
            ));
        }
    }
    let encoder = trained.encoder.as_deref();
    let known = encoder.and_then(licence);
    all.push(format!(
        "Embeddings: {}, {} numbers per tile.{}",
        escape(encoder.unwrap_or("made by an encoder their files don't name")),
        trained.dim,
        known.map_or(String::new(), |l| format!(
            " Its licence is {}. Check it before you share a model trained on its output.",
            escape(&l)
        ))
    ));
    all.push(
        match recipe.encoder_saw_slides {
            Some(false) => "The study says that the encoder has not learned from these slides.",
            Some(true) => {
                "<b>The encoder has learned from some of these slides</b>, so the result may be \
                 too good."
            }
            None => "Whether the encoder has learned from these slides is not stated.",
        }
        .to_owned(),
    );
    if recipe.hospital.is_none() {
        all.push(
            "<b>No hospitals were named.</b> A model can tell hospitals apart by their stain and \
             scanner, so the result may be too good."
                .to_owned(),
        );
    }
    let l = &trained.learning;
    all.push(format!(
        "Attention pooling with a gate (Ilse et al. 2018), {} models of {} rounds, up to {} tiles \
         per patient and round, {} numbers inside, learning rate {}, weight decay {}, dropout {}. \
         A test patient's score is the mean of all models, in log-odds.",
        recipe.split.folds, l.rounds, l.tiles, l.hidden, l.rate, l.weight_decay, l.dropout
    ));
    if !trained.clinical.is_empty() {
        all.push(format!(
            "Clinical columns: {}.",
            escape(&trained.clinical.join(", "))
        ));
    }
    let left = &patients.left_out;
    let other: usize = left.outcomes.values().sum();
    if other + left.without_slides.len() > 0 {
        all.push(format!(
            "Left out: {} with no outcome or another one, and {} without a slide.",
            many(other, "patient"),
            left.without_slides.len()
        ));
    }
    let items: String = all.iter().map(|n| format!("<li>{n}</li>")).collect();
    format!("<h2>How it was done</h2><ul>{items}</ul>")
}

/// Every score as CSV: the test patients last, where they have been scored.
pub fn table(trained: &Trained, look: Option<&Opened>) -> String {
    let mut out =
        "patient,set,positive,hospital,attention,average,clinical,above_cut_off\n".to_owned();
    let mut add = |set: &str, scores: &[Score], cut_off: f64| {
        for s in scores {
            let row = [
                cell(&s.patient),
                set.to_owned(),
                s.positive.to_string(),
                cell(s.hospital.as_deref().unwrap_or_default()),
                format!("{:.6}", s.attention),
                format!("{:.6}", s.average),
                s.clinical.map_or(String::new(), |c| format!("{c:.6}")),
                (s.attention >= cut_off).to_string(),
            ];
            out += &(row.join(",") + "\n");
        }
    };
    add("training", &trained.scores, trained.cut_off);
    if let Some(l) = look {
        add("test", &l.scores, l.cut_off);
        add("known", &l.known, l.cut_off);
    }
    out
}

/// A cell of CSV that no spreadsheet takes for a formula.
fn cell(v: &str) -> String {
    let v = match v.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        true => format!("'{v}"),
        false => v.to_owned(),
    };
    match v.contains([',', '"', '\n', '\r']) {
        true => format!("\"{}\"", v.replace('"', "\"\"")),
        false => v,
    }
}

const STYLE: &str = ":root{color-scheme:light dark;--back:#fff;--ink:#191919;--soft:#666;\
    --rule:#ddd;--note:#fff4d6}\
    @media(prefers-color-scheme:dark){:root{--back:#191919;--ink:#efefef;--soft:#9c9c9c;\
    --rule:#3a3a3a;--note:#3d3315}}\
    body{margin:0;background:var(--back);color:var(--ink);font:16px/1.5 system-ui,sans-serif}\
    main{max-width:760px;margin:0 auto;padding:24px 16px 48px}h1{font-size:26px;line-height:1.25}\
    h2{font-size:20px;margin-top:36px}h3{font-size:16px;margin-top:24px}\
    .wide{overflow-x:auto}table{border-collapse:collapse;width:100%;font-size:14px;\
    font-variant-numeric:tabular-nums}th,td{text-align:left;vertical-align:top;\
    padding:6px 12px 6px 0;border-bottom:1px solid var(--rule)}th{color:var(--soft);\
    font-weight:500}td{overflow-wrap:break-word}.small{font-size:13px;color:var(--soft)}\
    .note{background:var(--note);padding:8px 12px;border-radius:6px}";

#[cfg(test)]
mod tests {
    use super::*;

    fn score(attention: f64, positive: bool, fold: Option<usize>) -> Score {
        Score {
            patient: "=P,1".into(),
            positive,
            hospital: None,
            fold,
            attention,
            average: 0.5,
            clinical: None,
        }
    }

    #[test]
    fn patients_are_compared_within_their_fold() {
        // Right in each fold, though the second scores everybody higher.
        let all = [
            score(0.1, false, Some(1)),
            score(0.2, true, Some(1)),
            score(0.7, false, Some(2)),
            score(0.8, true, Some(2)),
        ];
        assert_eq!(area(&all, NETWORK).unwrap().value, 1.0);
        assert_eq!(area(&all, AVERAGE).unwrap().value, 0.5);
        assert_eq!(gain(&all, AVERAGE).unwrap().value, 0.5);
        assert_eq!(area(&all, CLINICAL), None);
        let together = all.map(|s| Score { fold: None, ..s });
        assert_eq!(area(&together, NETWORK).unwrap().value, 0.75);
    }

    #[test]
    fn a_cut_off_that_hangs_on_a_few_patients_is_said_to() {
        // 20 positive patients, 3 of whom score as the negative ones do.
        let unlike = |i: usize| 0.6 + i as f64 / 100.0;
        let mut all: Vec<Score> = (0..17).map(|i| score(unlike(i), true, None)).collect();
        all.extend([0.05, 0.1, 0.15].map(|a| score(a, true, None)));
        all.extend((0..100).map(|i| score(i as f64 / 500.0, false, None)));
        let width = |share| {
            let (low, high) = choice(&all, share).1.interval.unwrap();
            high - low
        };
        assert_eq!(choice(&all, 0.9).0, 0.15);
        assert_eq!(choice(&all, 0.9).1.value, 0.75);
        assert!(width(0.9) > WIDE, "{}", width(0.9));
        assert!(width(0.6) < 0.05, "{}", width(0.6));
    }

    #[test]
    fn a_small_cut_off_is_not_shown_as_0() {
        assert_eq!(digits(0.000_375_6), "0.00038");
        assert_eq!(digits(0.989_1), "0.989");
        assert_eq!(digits(0.0), "0.000");
    }

    #[test]
    fn times_are_readable() {
        assert_eq!(day("2026-12-29T01:32:28Z"), "2026-12-29 01:32 UTC");
        assert_eq!(day("<"), "&lt;");
    }

    #[test]
    fn a_name_is_no_formula_in_the_table() {
        assert_eq!(cell("=P,1"), "\"'=P,1\"");
        assert_eq!(cell("P1"), "P1");
    }
}
