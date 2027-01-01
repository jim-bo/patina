//! Review queues: work through a project's slides that carry one tag, one
//! at a time, and record a decision on each.
//!
//! Built for checking slides flagged by a de-identification pipeline for
//! writing (is it text that must be redacted, or a pathologist's marker
//! circling tissue?), but nothing here is specific to that: the queue is a
//! tag, and the decisions are four fixed answers plus a note.
//!
//! Everything is kept in the project, so a review can stop and resume and
//! scripts can read it: decisions are slide key-value pairs from the source
//! `review`, and the queue order is a pair too. The queue and its pairs are
//! defined in [`patina_core::review`], which the server's review routes use
//! as well. Each slide the queue opens gets the `Redact` and `Candidate`
//! classes if it lacks them. Every action is a command, so the panel,
//! shortcuts, `--automation` and MCP agents share one path. See
//! `docs/review.md`.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use patina_api::{
    Command, Extension, Key, Menu, Modifiers, Registry, ReviewSession, Value, Viewer, json,
};
use patina_core::Action as Permission;
use patina_core::project::{ProjectId, ProjectStore, Slide, SlideFilter, SlideQuery};
use patina_core::review::{self as core, candidate_features, plan_order, stems};
pub use patina_core::review::{
    CANDIDATE_CLASS, DEFAULT_TAG, Decision, KEY_NOTE, KEY_ORDER, REDACT_CLASS, REVIEW_CLASSES,
    SOURCE, decision, decisions_csv, next_undecided, pair, queue,
};
use patina_core::review_sheet as sheet;

use crate::loader::block_on;

/// The viewer's command and shortcut for each decision.
pub trait DecisionKeys {
    fn command(self) -> &'static str;
    /// The shortcut key, with [`SHORTCUT_MODIFIERS`].
    fn key(self) -> Key;
}

impl DecisionKeys for Decision {
    fn command(self) -> &'static str {
        match self {
            Decision::PenMark => "review.mark-pen",
            Decision::Text => "review.mark-text",
            Decision::Clear => "review.mark-clear",
            Decision::Unsure => "review.mark-unsure",
        }
    }

    fn key(self) -> Key {
        match self {
            Decision::PenMark => Key::Num1,
            Decision::Text => Key::Num2,
            Decision::Clear => Key::Num3,
            Decision::Unsure => Key::Num4,
        }
    }
}

/// The modifier for every review shortcut: Alt (Option on a Mac), so the
/// bare digits stay with channel toggles and the letters with tools.
pub const SHORTCUT_MODIFIERS: Modifiers = Modifiers::ALT;

/// Counts and position, as `review.status` returns them and the panel
/// shows them.
pub fn summary(queue: &[&Slide], open: Option<&str>, review: &ReviewSession) -> Value {
    let (counts, decided) = core::counts(queue);
    let position = open.and_then(|o| queue.iter().position(|s| s.id == o));
    let current = position.map(|i| {
        let s = queue[i];
        let mut c = json!({
            "id": s.id,
            "decision": decision(s).map(Decision::id),
            "note": pair(s, KEY_NOTE),
        });
        if !review.blind {
            c["name"] = json!(s.name);
        }
        c
    });
    json!({
        "tag": review.tag,
        "blind": review.blind,
        "total": queue.len(),
        "decided": decided,
        "remaining": queue.len() - decided,
        "counts": counts,
        "position": position.map(|i| i + 1),
        "current": current,
    })
}

type Ctx = (Arc<dyn ProjectStore>, ProjectId);

fn project(v: &dyn Viewer) -> Result<Ctx, String> {
    v.project().ok_or_else(|| "no project is open".to_owned())
}

fn running(v: &dyn Viewer) -> Result<ReviewSession, String> {
    v.review()
        .ok_or_else(|| "no review is running (Review > Start review)".to_owned())
}

fn e(err: patina_core::PatinaError) -> String {
    err.to_string()
}

fn tagged(ctx: &Ctx, tag: &str) -> Result<Vec<Slide>, String> {
    let q = SlideQuery {
        filter: SlideFilter {
            tags: vec![tag.to_owned()],
            ..Default::default()
        },
        ..Default::default()
    };
    block_on(ctx.0.query_slides(&ctx.1, &q)).map_err(e)
}

/// The running queue, read fresh from the project.
fn current(v: &dyn Viewer) -> Result<(Ctx, ReviewSession, Vec<Slide>), String> {
    let review = running(v)?;
    let ctx = project(v)?;
    let slides = tagged(&ctx, &review.tag)?;
    Ok((ctx, review, slides))
}

fn status(v: &dyn Viewer) -> Result<Value, String> {
    let (_, review, slides) = current(v)?;
    let q = queue(&slides, &review.tag);
    Ok(summary(&q, v.open_project_slide_id().as_deref(), &review))
}

fn open_at(v: &mut dyn Viewer, id: &str) -> Result<Value, String> {
    v.open_project_slide(id)?;
    // So the reviewer can draw Redact regions straight away.
    if let Some(a) = v.annotations_mut() {
        for (name, color) in REVIEW_CLASSES {
            if !a.classes().iter().any(|c| c.name == name) {
                a.set_class_color(name, color);
            }
        }
    }
    status(v)
}

/// Open the first undecided slide in queue order, or the first slide when
/// every one is decided.
fn first(v: &mut dyn Viewer) -> Result<Value, String> {
    let (_, review, slides) = current(v)?;
    let q = queue(&slides, &review.tag);
    let i = next_undecided(&q, None).unwrap_or(0);
    let id = q
        .get(i)
        .map(|s| s.id.clone())
        .ok_or_else(|| format!("no slides are tagged {}", review.tag))?;
    open_at(v, &id)
}

/// Move through the queue: `step` of +1 or -1, or to the next undecided.
fn go(v: &mut dyn Viewer, step: Option<isize>) -> Result<Value, String> {
    let (_, review, slides) = current(v)?;
    let q = queue(&slides, &review.tag);
    if q.is_empty() {
        return Err(format!("no slides are tagged {}", review.tag));
    }
    let here = v
        .open_project_slide_id()
        .and_then(|o| q.iter().position(|s| s.id == o));
    let target = match step {
        Some(d) => {
            let n = q.len() as isize;
            here.map_or(0, |i| (i as isize + d).rem_euclid(n) as usize)
        }
        None => match next_undecided(&q, here) {
            Some(i) => i,
            None => {
                v.notify(format!("Review complete: all {} slides decided", q.len()));
                return status(v);
            }
        },
    };
    let id = q[target].id.clone();
    open_at(v, &id)
}

/// Shuffle key for a blind review: stable for one seed and slide.
fn shuffle_key(seed: u64, id: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut h);
    id.hash(&mut h);
    h.finish()
}

fn start(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let tag = args["tag"].as_str().unwrap_or(DEFAULT_TAG).to_owned();
    let blind = args["blind"].as_bool().unwrap_or(false);
    let reshuffle = args["reshuffle"].as_bool().unwrap_or(false);
    let slides = tagged(&ctx, &tag)?;
    if slides.is_empty() {
        return Err(format!("no slides in the project are tagged {tag}"));
    }
    // Slides already ordered keep their place; new ones go after them, by
    // name or, for a blind review, shuffled.
    let plan = plan_order(&slides, reshuffle, |new| {
        if blind {
            let seed = args["seed"].as_u64().unwrap_or_else(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos() as u64)
            });
            new.sort_by_key(|s| shuffle_key(seed, &s.id));
        } else {
            new.sort_by(|a, b| a.name.cmp(&b.name));
        }
    });
    for (id, want) in plan {
        block_on(ctx.0.set_metadata(
            &ctx.1,
            std::slice::from_ref(&id),
            SOURCE,
            &[(KEY_ORDER.to_owned(), want)],
        ))
        .map_err(e)?;
    }
    v.set_review(Some(ReviewSession { tag, blind }));
    v.project_changed();
    first(v)
}

/// Record a decision on a slide (the open one by default) and, unless
/// `advance` is false, open the next undecided slide.
fn decide(
    v: &mut dyn Viewer,
    d: Decision,
    slide: Option<String>,
    note: Option<String>,
    advance: bool,
) -> Result<Value, String> {
    let (ctx, review, slides) = current(v)?;
    let id = slide
        .or_else(|| v.open_project_slide_id())
        .ok_or("open a slide from the queue first")?;
    let s = slides
        .iter()
        .find(|s| s.id == id || s.name == id)
        .ok_or_else(|| format!("that slide is not tagged {}", review.tag))?;
    let pairs = core::decision_pairs(d, &v.actor(), v.now(), note);
    block_on(
        ctx.0
            .set_metadata(&ctx.1, std::slice::from_ref(&s.id), SOURCE, &pairs),
    )
    .map_err(e)?;
    v.project_changed();
    if advance && v.open_project_slide_id().as_deref() == Some(s.id.as_str()) {
        go(v, None)
    } else {
        status(v)
    }
}

/// The `Redact` regions of every queue slide as one FeatureCollection, each
/// feature naming its slide in `properties.slide` and `properties.slide_id`.
fn redactions(v: &dyn Viewer, ctx: &Ctx, queue: &[&Slide]) -> Result<Value, String> {
    let open = v.open_project_slide_id();
    let mut out = Vec::new();
    for s in queue {
        // The open slide's latest edits may not be saved yet.
        let fc = match (open.as_deref() == Some(s.id.as_str()), v.annotations()) {
            (true, Some(a)) => patina_core::geojson::export(a),
            _ => {
                block_on(ctx.0.load_annotations(&ctx.1, &s.id))
                    .map_err(e)?
                    .features
            }
        };
        out.extend(core::slide_redactions(s, &fc));
    }
    Ok(json!({"type": "FeatureCollection", "features": out}))
}

fn export(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let (ctx, review, slides) = current(v)?;
    let q = queue(&slides, &review.tag);
    let path = args["path"]
        .as_str()
        .ok_or("a path for the CSV is required")?;
    std::fs::write(path, decisions_csv(&q)).map_err(|err| format!("{path}: {err}"))?;
    let mut out = json!({"slides": q.len(), "path": path});
    if let Some(gj) = args["redactions"].as_str() {
        let fc = redactions(v, &ctx, &q)?;
        let n = fc["features"].as_array().map_or(0, Vec::len);
        let text = serde_json::to_string_pretty(&fc).map_err(|err| err.to_string())?;
        std::fs::write(gj, text).map_err(|err| format!("{gj}: {err}"))?;
        out["redactions"] = json!(n);
        out["redactions_path"] = json!(gj);
    }
    Ok(out)
}

fn import_candidates(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let (ctx, review, slides) = current(v)?;
    let dir = std::path::PathBuf::from(args["dir"].as_str().ok_or("a folder is required")?);
    let open = v.open_project_slide_id();
    let (mut slides_done, mut features, mut kept) = (0, 0, 0);
    let (mut missing, mut skipped) = (Vec::new(), Vec::new());
    for s in queue(&slides, &review.tag) {
        let Some(file) = stems(&s.name)
            .into_iter()
            .map(|st| dir.join(format!("{st}.geojson")))
            .find(|p| p.is_file())
        else {
            missing.push(s.name.clone());
            continue;
        };
        let text =
            std::fs::read_to_string(&file).map_err(|err| format!("{}: {err}", file.display()))?;
        let new: Value =
            serde_json::from_str(&text).map_err(|err| format!("{}: {err}", file.display()))?;
        let list = candidate_features(&new).map_err(|err| format!("{}: {err}", file.display()))?;
        let mut parsed = Vec::new();
        for f in list {
            // Check each feature parses as a Patina annotation.
            let a = patina_core::geojson::from_feature(&f)
                .map_err(|err| format!("{}: {err}", file.display()))?;
            parsed.push((f, a));
        }
        if open.as_deref() == Some(s.id.as_str()) {
            // The open slide's annotations live in the viewer; add them there so the
            // reviewer sees them at once and they are saved with the slide's edits.
            let Some(anns) = v.annotations_mut() else {
                skipped.push(s.name.clone());
                continue;
            };
            // Importing again replaces the earlier candidate boxes; boxes the reviewer
            // reclassified (to Redact, say) are no longer candidates and stay, and so
            // do locked ones.
            let (locked, old): (Vec<_>, Vec<_>) = anns
                .all()
                .iter()
                .filter(|a| a.class.as_deref() == Some(CANDIDATE_CLASS))
                .partition(|a| a.locked);
            kept += locked.len();
            let old: Vec<String> = old.into_iter().map(|a| a.id.clone()).collect();
            if !old.is_empty() {
                anns.remove(&old, true);
            }
            for (_, (a, class)) in parsed {
                if let Some(c) = class
                    && !anns
                        .classes()
                        .iter()
                        .any(|k| k.name == c.name && k.color == c.color)
                {
                    anns.set_class_color(&c.name, c.color);
                }
                anns.add(a);
                features += 1;
            }
            slides_done += 1;
            continue;
        }
        let saved = block_on(ctx.0.load_annotations(&ctx.1, &s.id)).map_err(e)?;
        features += parsed.len();
        kept += core::locked_candidates(&saved.features);
        let all = core::replace_candidates(
            &saved.features,
            parsed.into_iter().map(|(f, _)| f).collect(),
        );
        block_on(ctx.0.save_annotations(&ctx.1, &s.id, all, saved.revision)).map_err(e)?;
        slides_done += 1;
    }
    v.project_changed();
    Ok(json!({
        "slides": slides_done,
        "features": features,
        "kept_locked": kept,
        "missing": missing,
        "skipped_open": skipped,
    }))
}

// ---- the PHI decision sheet (patina_core::review_sheet) ----

/// The open slide's (or `slide`'s) annotations as GeoJSON features, from
/// the viewer when it is open (its latest edits may not be saved yet).
fn features_of(v: &dyn Viewer, ctx: &Ctx, slide: &str) -> Result<Value, String> {
    if v.open_project_slide_id().as_deref() == Some(slide)
        && let Some(a) = v.annotations()
    {
        return Ok(patina_core::geojson::export(a));
    }
    Ok(block_on(ctx.0.load_annotations(&ctx.1, &slide.to_owned()))
        .map_err(e)?
        .features)
}

/// A project slide by id or name, or the open one.
fn slide_arg(v: &dyn Viewer, ctx: &Ctx, arg: &Value) -> Result<Slide, String> {
    let want = arg
        .as_str()
        .map(str::to_owned)
        .or_else(|| v.open_project_slide_id())
        .ok_or("open a project slide first")?;
    // By its id (the open slide, a case's slides): one record to read.
    if let Ok(s) = block_on(ctx.0.get_slide(&ctx.1, &want)) {
        return Ok(s);
    }
    let all = block_on(ctx.0.query_slides(&ctx.1, &SlideQuery::default())).map_err(e)?;
    let mut hits = all.into_iter().filter(|s| s.id == want || s.name == want);
    let s = hits.next().ok_or_else(|| format!("no slide {want}"))?;
    if s.id != want && hits.next().is_some() {
        return Err(format!("several slides are named {want}; use the slide id"));
    }
    Ok(s)
}

fn sheet_of(v: &dyn Viewer, args: &Value) -> Result<(Ctx, Slide, sheet::Sheet), String> {
    let ctx = project(v)?;
    let s = slide_arg(v, &ctx, &args["slide"])?;
    let features = features_of(v, &ctx, &s.id)?;
    // Out of date by the rules of the store that checks the slide: a
    // server's own, not this app's.
    let built = sheet::build_under(&s, &features, ctx.0.phi_rules().as_ref());
    Ok((ctx, s, built))
}

fn sheet_reply(v: &dyn Viewer, s: &Slide, built: &sheet::Sheet) -> Value {
    let mut out = built.to_json();
    patina_core::review_triage::add_to_sheet(&mut out, s);
    out["slide"] = json!({"id": s.id});
    if !v.review().is_some_and(|r| r.blind) {
        out["slide"]["name"] = json!(s.name);
    }
    out
}

/// The open slide's decision sheet, as `review.sheet` gives it; null
/// without one.
pub fn open_sheet(v: &dyn Viewer) -> Value {
    sheet_of(v, &Value::Null).map_or(Value::Null, |(_, s, built)| sheet_reply(v, &s, &built))
}

fn person_only(v: &dyn Viewer, what: &str) -> Result<(), String> {
    if v.by_person() {
        Ok(())
    } else {
        Err(format!(
            "{what} is a person's to do in the viewer; agents and scripts may read the sheet (review.sheet)"
        ))
    }
}

fn answer_item(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    person_only(v, "answering the PHI decision sheet")?;
    let key = args["key"].as_str().ok_or("key names the item")?;
    let a = match &args["answer"] {
        Value::Null => None,
        x => Some(x.as_str().and_then(sheet::Answer::parse).ok_or_else(|| {
            format!(
                "answer is one of {}, or null to clear it",
                sheet::Answer::ALL.map(sheet::Answer::id).join(", ")
            )
        })?),
    };
    // The store reads the boxes from saved annotations.
    v.save_open_annotations();
    let (ctx, s, built) = sheet_of(v, args)?;
    // Checked here first for a plain message; the store checks again.
    let (pairs, _, ends) = sheet::write_of_answer(&s, &built, key, a)?;
    if !block_on(ctx.0.answer_phi(&ctx.1, &s.id, key, a)).map_err(e)? {
        if ends.is_some() {
            return Err("this project can't take back a sign-off, so its answers stay".into());
        }
        block_on(
            ctx.0
                .set_metadata(&ctx.1, std::slice::from_ref(&s.id), SOURCE, &pairs),
        )
        .map_err(e)?;
    }
    if ends.is_some() {
        // The copies made from it changed too.
        v.project_changed();
    } else {
        v.slides_changed(std::slice::from_ref(&s.id));
    }
    if ends.is_some() {
        v.notify(format!(
            "The sign-off of {} ended because an answer changed. Sign it off again",
            s.name
        ));
        recount(v)?;
    }
    let (_, s, built) = sheet_of(v, &json!({"slide": s.id}))?;
    Ok(sheet_reply(v, &s, &built))
}

/// Review mode counts the slides again: one is not signed off any more, or
/// has its copy now.
fn recount(v: &mut dyn Viewer) -> Result<(), String> {
    if v.in_work_mode() {
        v.work_mode("position", &json!({ "refresh": true }))?;
    }
    Ok(())
}

/// An agent's (or anyone's) suggested answers on the sheet: kept as
/// suggestions the person accepts or overrules, never as answers.
fn suggest_items(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let list = args["suggestions"]
        .as_array()
        .ok_or("suggestions is a list of {key, answer, why}")?;
    let mut given = Vec::with_capacity(list.len());
    for x in list {
        let key = x["key"].as_str().ok_or("each suggestion needs a key")?;
        let a = match &x["answer"] {
            Value::Null => None,
            a => Some(a.as_str().and_then(sheet::Answer::parse).ok_or_else(|| {
                format!(
                    "answer is one of {}, or null",
                    sheet::Answer::ALL.map(sheet::Answer::id).join(", ")
                )
            })?),
        };
        given.push((
            key.to_owned(),
            a,
            x["why"].as_str().unwrap_or_default().to_owned(),
        ));
    }
    let (ctx, s, built) = sheet_of(v, args)?;
    let new = sheet::suggest(&built, &sheet::suggestions(&s), &given, &v.actor())?;
    block_on(ctx.0.set_metadata(
        &ctx.1,
        std::slice::from_ref(&s.id),
        SOURCE,
        &[sheet::suggestions_pair(&new)],
    ))
    .map_err(e)?;
    v.slides_changed(std::slice::from_ref(&s.id));
    let (_, s, built) = sheet_of(v, &json!({"slide": s.id}))?;
    Ok(sheet_reply(v, &s, &built))
}

/// An agent's (or anyone's) triage: how risky slides look and why, and a
/// line on their case. Kept beside the sheet; it answers and signs nothing.
fn triage(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    use patina_core::review_triage as triage;
    let req: triage::Request =
        serde_json::from_value(args.clone()).map_err(|e| format!("triage: {e}"))?;
    let author = req.author(&v.actor(), patina_core::time::now_rfc3339())?;
    let ctx = project(v)?;
    let all = block_on(ctx.0.query_slides(&ctx.1, &SlideQuery::default())).map_err(e)?;
    let mut found = Vec::with_capacity(req.slides.len());
    for x in &req.slides {
        let s = match all.iter().find(|s| s.id == x.slide) {
            Some(s) => s,
            None => {
                let mut named = all.iter().filter(|s| s.name == x.slide);
                let s = named
                    .next()
                    .ok_or_else(|| format!("no slide {}", x.slide))?;
                if named.next().is_some() {
                    return Err(format!(
                        "several slides are named {}; use the slide id",
                        x.slide
                    ));
                }
                s
            }
        };
        found.push(s.clone());
    }
    let case: Vec<Slide> = all
        .into_iter()
        .filter(|s| req.case.as_deref() == Some(patina_core::work::case_of(s).as_str()))
        .collect();
    let pairs = req.pairs(&author, &found, &case)?;
    for (id, pairs) in &pairs {
        block_on(
            ctx.0
                .set_metadata(&ctx.1, std::slice::from_ref(id), SOURCE, pairs),
        )
        .map_err(e)?;
    }
    v.slides_changed(&pairs.keys().cloned().collect::<Vec<_>>());
    Ok(json!({ "slides": found.len(), "case": req.case }))
}

/// The person takes the suggested answers on unanswered items (or those
/// named in `keys`) as their own.
fn accept_suggestions(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    person_only(v, "accepting suggested answers")?;
    let keys: Option<Vec<String>> = args["keys"].as_array().map(|a| {
        a.iter()
            .filter_map(|k| k.as_str().map(str::to_owned))
            .collect()
    });
    let (ctx, s, built) = sheet_of(v, args)?;
    if built.signed_off.is_some() {
        return Err("this slide is signed off already".into());
    }
    let had = sheet::answers(&s);
    let (new, n) = sheet::accept_suggestions(&built, &had, keys.as_deref());
    let mut kept = false;
    for (key, a) in new.iter().filter(|(k, a)| had.get(*k) != Some(*a)) {
        kept = block_on(ctx.0.answer_phi(&ctx.1, &s.id, key, Some(*a))).map_err(e)?;
        if !kept {
            break;
        }
    }
    if n > 0 && !kept {
        block_on(ctx.0.set_metadata(
            &ctx.1,
            std::slice::from_ref(&s.id),
            SOURCE,
            &sheet::person_answers(&s, &new, &[]),
        ))
        .map_err(e)?;
    }
    if n > 0 {
        v.slides_changed(std::slice::from_ref(&s.id));
    }
    let (_, s, built) = sheet_of(v, &json!({"slide": s.id}))?;
    let mut out = sheet_reply(v, &s, &built);
    out["accepted"] = json!(n);
    Ok(out)
}

/// Sign off, together, the slides whose check found nothing: the named
/// ones, or every slide of the open project.
fn sign_off_clean(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    person_only(v, "signing off PHI reviews")?;
    let ctx = project(v)?;
    let all = block_on(ctx.0.query_slides(&ctx.1, &SlideQuery::default())).map_err(e)?;
    let ids: Vec<String> = match args["slides"].as_array() {
        Some(a) => a
            .iter()
            .map(|x| {
                let want = x.as_str().ok_or("slides lists slide ids or names")?;
                all.iter()
                    .find(|s| s.id == want)
                    .or_else(|| all.iter().find(|s| s.name == want))
                    .map(|s| s.id.clone())
                    .ok_or_else(|| format!("no slide {want}"))
            })
            .collect::<Result<_, String>>()?,
        None => all.iter().map(|s| s.id.clone()).collect(),
    };
    let note = args["note"]
        .as_str()
        .filter(|n| !n.trim().is_empty())
        .map(str::to_owned);
    let out = block_on(ctx.0.sign_off_clean_phi(&ctx.1, &ids, note)).map_err(e)?;
    v.project_changed();
    let n = out["signed"].as_u64().unwrap_or(0);
    if n > 0 {
        signed(v, None);
    }
    v.notify(format!(
        "Signed off {n} slide{} with nothing found",
        if n == 1 { "" } else { "s" }
    ));
    Ok(out)
}

/// After a sign-off, a second look or a second check: while a tag queue
/// runs, its next undecided slide; in review mode, the sheet as it stands
/// and whatever the mode opened next (`mode`); else the sheet. `advance`
/// false stays on the slide; left out, the queue moves on and the mode
/// follows its setting.
fn after_slide_done(
    v: &mut dyn Viewer,
    slide: &str,
    what: &str,
    advance: Option<bool>,
) -> Result<Value, String> {
    if v.review().is_some() && advance.unwrap_or(true) {
        return go(v, None);
    }
    // The sheet first: moving on may open another project.
    let (_, s, built) = sheet_of(v, &json!({"slide": slide}))?;
    let mut out = sheet_reply(v, &s, &built);
    if v.in_work_mode() {
        let mut a = json!({ "slide": slide, "what": what });
        if let Some(b) = advance {
            a["advance"] = json!(b);
        }
        out["mode"] = v.work_mode("after-done", &a)?;
    }
    Ok(out)
}

fn sign_off(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    person_only(v, "signing off a PHI review")?;
    let (ctx, s, built) = sheet_of(v, args)?;
    let note = args["note"]
        .as_str()
        .filter(|n| !n.trim().is_empty())
        .map(str::to_owned);
    // A check made under older rules runs again first; the answers given
    // so far stay. (The store refuses too.)
    if let Some(why) = &built.outdated {
        return Err(format!(
            "{} was {why}: check it again (Check again, or phi.check) before signing off; your answers so far are kept",
            s.name
        ));
    }
    // Checked here first for a plain message; the store checks again.
    sheet::sign_off(&built, &v.actor(), v.now(), note.clone())?;
    // The store reads the boxes from saved annotations.
    v.save_open_annotations();
    let state = block_on(ctx.0.sign_off_phi(&ctx.1, &s.id, note)).map_err(e)?;
    v.slides_changed(std::slice::from_ref(&s.id));
    signed(v, Some(&s));
    // Review mode's bar says what happened and where it went next.
    if !v.in_work_mode() {
        v.notify(format!(
            "Signed off: {}",
            if state == "contains_phi" {
                "contains PHI, needs a de-identified copy"
            } else {
                "de-identified as it stands"
            }
        ));
    }
    let mut out = after_slide_done(v, &s.id, "Signed off", args["advance"].as_bool())?;
    out["phi"] = json!(state);
    Ok(out)
}

/// Send the slide for a second look: the slide-level decision `unsure`,
/// with the note; the PHI status stays as it is.
fn second_look(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    person_only(v, "sending a slide for a second look")?;
    let ctx = project(v)?;
    let s = slide_arg(v, &ctx, &args["slide"])?;
    let note = args["note"]
        .as_str()
        .filter(|n| !n.trim().is_empty())
        .map(str::to_owned);
    let pairs = core::decision_pairs(Decision::Unsure, &v.actor(), v.now(), note);
    block_on(
        ctx.0
            .set_metadata(&ctx.1, std::slice::from_ref(&s.id), SOURCE, &pairs),
    )
    .map_err(e)?;
    v.slides_changed(std::slice::from_ref(&s.id));
    if !v.in_work_mode() {
        v.notify(format!(
            "Sent {} for a second look; its answers so far are kept",
            s.name
        ));
    }
    after_slide_done(
        v,
        &s.id,
        "Sent for a second look:",
        args["advance"].as_bool(),
    )
}

/// A second check of someone else's sign-off: confirm it, or send the
/// slide back with a note.
fn second_check(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    person_only(v, "a second check")?;
    let verdict = args["verdict"]
        .as_str()
        .and_then(sheet::Verdict::parse)
        .ok_or("verdict is confirm or send_back")?;
    let ctx = project(v)?;
    let s = slide_arg(v, &ctx, &args["slide"])?;
    let features = features_of(v, &ctx, &s.id)?;
    let built = sheet::build_under(&s, &features, ctx.0.phi_rules().as_ref());
    let note = args["note"]
        .as_str()
        .filter(|n| !n.trim().is_empty())
        .map(str::to_owned);
    // Checked here first for a plain message; the store checks again.
    sheet::second_check(&s, &built, &v.actor(), v.now(), verdict, note.clone())?;
    let status = block_on(ctx.0.second_check_phi(&ctx.1, &s.id, verdict, note)).map_err(e)?;
    // Sent back, the copies made from it changed too.
    v.project_changed();
    if !v.in_work_mode() {
        v.notify(match verdict {
            sheet::Verdict::Confirm => {
                format!("Second check done: {} stands as signed off", s.name)
            }
            sheet::Verdict::SendBack => format!("Sent {} back to its reviewer", s.name),
        });
    }
    let what = match verdict {
        sheet::Verdict::Confirm => "Confirmed",
        sheet::Verdict::SendBack => "Sent back",
    };
    let mut out = after_slide_done(v, &s.id, what, args["advance"].as_bool())?;
    out["second_check"] = json!(verdict.id());
    out["phi"] = json!(status);
    Ok(out)
}

/// A slide was signed off (or several, with none named): Undo leaves that
/// alone and says how it is withdrawn.
pub fn signed(v: &mut dyn Viewer, slide: Option<&Slide>) {
    let what = slide.map_or_else(|| "the slides".to_owned(), |s| called(v, s));
    v.remember_final(
        format!("Sign off {what} (can't be undone)"),
        format!(
            "Undo doesn't take back a sign-off. To withdraw it, open the decision sheet of {}, press Withdraw sign-off and give a reason",
            if slide.is_some() { &what } else { "each slide" }
        ),
    );
}

/// The slide's name, unless the review hides it.
fn called(v: &dyn Viewer, s: &Slide) -> String {
    if v.review().is_some_and(|r| r.blind) {
        "the slide".to_owned()
    } else {
        s.name.clone()
    }
}

/// Withdraw a slide's sign-off, with the reason. Stays on the slide: what
/// comes next is a new decision on it.
fn withdraw(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    person_only(v, "withdrawing a sign-off")?;
    let reason = args["reason"].as_str().unwrap_or_default();
    let (ctx, s, built) = sheet_of(v, args)?;
    // Checked here first for a plain message; the store checks again.
    sheet::withdraw(&s, &built, &v.actor(), v.now(), reason)?;
    let status = block_on(ctx.0.withdraw_phi(&ctx.1, &s.id, reason)).map_err(e)?;
    // The copies made from it changed too.
    v.project_changed();
    let name = called(v, &s);
    v.remember_final(
        format!("Withdraw the sign-off of {name} (can't be undone)"),
        format!("Undo doesn't bring back a withdrawn sign-off. Sign {name} off again on its decision sheet"),
    );
    v.notify(format!(
        "Sign-off withdrawn: {name} waits for a new decision"
    ));
    recount(v)?;
    let (_, s, built) = sheet_of(v, &json!({"slide": s.id}))?;
    let mut out = sheet_reply(v, &s, &built);
    out["phi"] = json!(status);
    Ok(out)
}

/// Why a streamed slide gets no de-identified copy, as the sheet and the
/// copy command say it.
pub fn streamed_copy_reason(name: &str) -> String {
    format!(
        "{name} is streamed from elsewhere, not a file here, so Patina can't write a de-identified copy of it; its copy step shows Not here and the run can finish. To make one, download the slide and add the file to the project."
    )
}

/// Make a de-identified copy of a signed-off slide from its answers and
/// add it to the project.
fn make_copy(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let s = slide_arg(v, &ctx, &args["slide"])?;
    // On a server the address is the server's own; it decides there.
    if v.project_server_url().is_none() && patina_core::project::is_streamed(&s.uri) {
        return Err(streamed_copy_reason(&s.name));
    }
    // Checked here first for a plain message; the store checks again.
    let features = block_on(ctx.0.load_annotations(&ctx.1, &s.id))
        .map_err(e)?
        .features;
    sheet::copy_plan(&s, &features)?;
    let made = block_on(ctx.0.make_deid_copy(&ctx.1, &s.id)).map_err(e)?;
    v.project_changed();
    recount(v)?;
    let name = made["name"].as_str().unwrap_or("the copy").to_owned();
    let r = &made["report"];
    let mut what = vec![];
    if let Some(n) = r["fields_dropped"]
        .as_array()
        .map(Vec::len)
        .filter(|n| *n > 0)
    {
        what.push(format!("{n} field{}", if n == 1 { "" } else { "s" }));
    }
    if let Some(n) = r["images_dropped"]
        .as_array()
        .map(Vec::len)
        .filter(|n| *n > 0)
    {
        what.push(format!("{n} image{}", if n == 1 { "" } else { "s" }));
    }
    if let Some(n) = r["tiles_redacted"].as_u64().filter(|n| *n > 0) {
        what.push(format!("{n} tiles redacted"));
    }
    let mut said = format!(
        "Made de-identified copy {name}{}",
        if what.is_empty() {
            String::new()
        } else {
            format!(" (left out {})", what.join(", "))
        }
    );
    if r["blackouts"].as_u64().is_some_and(|n| n > 0) {
        said.push_str(". Someone else needs to check it before it is shared");
    }
    v.notify(said);
    Ok(made)
}

/// Keep the reviewer's note on the slide without deciding anything.
fn save_note(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let s = slide_arg(v, &ctx, &args["slide"])?;
    let note = args["note"].as_str().unwrap_or("").trim().to_owned();
    block_on(ctx.0.set_metadata(
        &ctx.1,
        std::slice::from_ref(&s.id),
        SOURCE,
        &[(KEY_NOTE.to_owned(), note.clone())],
    ))
    .map_err(e)?;
    v.slides_changed(std::slice::from_ref(&s.id));
    Ok(json!({ "slide": s.id, "note": note }))
}

/// Zoom to a mark's box and select it.
fn show_item(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let (_, _, built) = sheet_of(v, &json!({}))?;
    let key = args["key"].as_str().ok_or("key names the item")?;
    let item = built
        .item(key)
        .ok_or_else(|| format!("no item {key:?} on the open slide's sheet"))?;
    let id = item
        .annotation
        .clone()
        .ok_or("only marks on the slide have a place to show")?;
    let anns = v.annotations_mut().ok_or("no annotations are open")?;
    let b = anns
        .get(&id)
        .map(|a| a.shape.bounds())
        .ok_or_else(|| format!("the box {id} is not on the slide any more"))?;
    anns.select(std::slice::from_ref(&id));
    let mut vp = v.viewport().ok_or("no slide is open")?;
    let (w, h) = ((b[2] - b[0]).max(1.0), (b[3] - b[1]).max(1.0));
    // The box at about a third of a typical canvas.
    vp.zoom = (300.0 / w.max(h)).min(patina_core::viewport::MAX_ZOOM);
    v.set_viewport(vp);
    v.look_at(patina_core::viewport::Vec2::new(
        (b[0] + b[2]) / 2.0,
        (b[1] + b[3]) / 2.0,
    ));
    Ok(json!({"key": key, "annotation": id, "bounds": b}))
}

pub struct ReviewCommands;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

impl Extension for ReviewCommands {
    fn name(&self) -> &'static str {
        "review"
    }

    fn register(&self, r: &mut Registry) {
        let m = SHORTCUT_MODIFIERS;
        r.add(
            Command::with_args(
                "review.start",
                "Start review",
                Menu::Review,
                obj(
                    json!({
                        "tag": {"type": "string", "description": "Slides with this tag form the queue (default needs-review)"},
                        "blind": {"type": "boolean", "description": "Hide slide names; new slides are queued in shuffled order"},
                        "seed": {"type": "integer", "description": "Seed for the blind shuffle, to repeat an order"},
                        "reshuffle": {"type": "boolean", "description": "Re-order every slide, not only ones without a place"}
                    }),
                    &[],
                ),
                start,
            )
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Start or resume a review queue of the project's slides with one tag (default needs-review): fixes the queue order, shows the review panel and opens the first undecided slide. Returns the queue status."),
        );
        r.add(
            Command::new("review.stop", "Stop review", Menu::Review, |v| {
                v.set_review(None)
            })
            .needs_project()
            .describe(
                "Hide the review panel. Decisions stay in the project; Start review resumes.",
            ),
        );
        r.add(
            Command::with_args(
                "review.status",
                "Review status",
                Menu::Review,
                json!({"type": "object"}),
                |v, _| status(v),
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("The running review: queue size, decided and remaining counts, counts per decision, and the open slide's position, decision and note (names left out in a blind review)."),
        );
        r.add(
            Command::with_args(
                "review.decide",
                "Record review decision",
                Menu::Review,
                obj(
                    json!({
                        "decision": {"enum": Decision::ALL.map(Decision::id)},
                        "note": {"type": "string"},
                        "slide": {"type": "string", "description": "Slide id or name; defaults to the open slide"},
                        "advance": {"type": "boolean", "description": "Open the next undecided slide afterwards (default true)"}
                    }),
                    &["decision"],
                ),
                |v, args| {
                    let d = args["decision"]
                        .as_str()
                        .and_then(Decision::parse)
                        .ok_or("decision is pen-mark, text, clear or unsure")?;
                    decide(
                        v,
                        d,
                        args["slide"].as_str().map(str::to_owned),
                        args["note"].as_str().map(str::to_owned),
                        args["advance"].as_bool().unwrap_or(true),
                    )
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Record a decision on a queue slide: pen-mark (marker ink only, nothing to redact), text (writing to redact; draw Redact regions over it), clear (nothing written) or unsure. Saved as the slide's review.* key-value pairs with who and when."),
        );
        for d in Decision::ALL {
            r.add(
                Command::new(d.command(), d.label(), Menu::Review, move |v| {
                    if let Err(err) = decide(v, d, None, None, true) {
                        v.notify_error(err);
                    }
                })
                .hidden()
                .needs_project()
                .requires(Permission::Annotate)
                .shortcut(m, d.key())
                .describe(
                    "Record this decision on the open queue slide and open the next undecided one.",
                ),
            );
        }
        let nav: [(&'static str, &'static str, Option<isize>, Key, &'static str); 3] = [
            (
                "review.next",
                "Next slide in review",
                Some(1),
                Key::ArrowRight,
                "Open the next slide in the review queue (wrapping).",
            ),
            (
                "review.previous",
                "Previous slide in review",
                Some(-1),
                Key::ArrowLeft,
                "Open the previous slide in the review queue (wrapping).",
            ),
            (
                "review.next-undecided",
                "Next undecided slide",
                None,
                Key::N,
                "Open the next slide in the review queue that has no decision.",
            ),
        ];
        for (id, label, step, key, desc) in nav {
            r.add(
                Command::with_args(
                    id,
                    label,
                    Menu::Review,
                    json!({"type": "object"}),
                    move |v, _| go(v, step),
                )
                .hidden()
                .needs_project()
                .shortcut(m, key)
                .describe(desc),
            );
        }
        r.add(
            Command::with_args(
                "review.export",
                "Export review decisions",
                Menu::Review,
                obj(
                    json!({
                        "path": {"type": "string", "description": "CSV file for the decisions"},
                        "redactions": {"type": "string", "description": "Also write every Redact region as one GeoJSON file"}
                    }),
                    &["path"],
                ),
                export,
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("Write the queue's decisions as CSV (order, slide id, name, path, decision, note, who, when) and, optionally, every annotation of class Redact on queue slides as one GeoJSON FeatureCollection with the slide named in each feature."),
        );
        let slide_prop = json!({"type": "string", "description": "Slide id or name; defaults to the open slide"});
        r.add(
            Command::with_args(
                "review.sheet",
                "PHI decision sheet",
                Menu::Review,
                obj(json!({"slide": slide_prop}), &[]),
                |v, args| {
                    let (_, s, built) = sheet_of(v, args)?;
                    Ok(sheet_reply(v, &s, &built))
                },
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("A slide's PHI decision sheet: every finding of its PHI check as a numbered item (metadata fields, label, macro, marks on the slide) with a plain reason, the masked value, the answers it takes and the answer given; the outcome so far; and any sign-off. Agents may read it; a person answers and signs off in the review panel."),
        );
        r.add(
            Command::with_args(
                "review.answer",
                "Answer a PHI sheet item",
                Menu::Review,
                obj(
                    json!({
                        "key": {"type": "string", "description": "The item's key, as review.sheet lists it"},
                        "answer": {"type": ["string", "null"], "enum": [
                            "strip", "keep", "drop", "crop", "redact", "pen_mark", "dismiss", "unsure", null
                        ]},
                        "slide": slide_prop,
                    }),
                    &["key", "answer"],
                ),
                answer_item,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Answer one item on a slide's PHI decision sheet (null clears it). A person's to do."),
        );
        r.add(
            Command::with_args(
                "review.sign-off",
                "Sign off PHI review",
                Menu::Review,
                obj(
                    json!({
                        "note": {"type": "string"},
                        "slide": slide_prop,
                        "advance": {"type": "boolean", "description": "Move on afterwards: the next undecided queue slide while a tag queue runs, or in review mode the next slide that needs you (default: on, unless review mode's Move on after sign-off is off)"}
                    }),
                    &[],
                ),
                sign_off,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Sign off a slide's PHI review once every item is answered and none is unsure. Sets its PHI status to contains_phi (something must be removed; it needs a de-identified copy) or deidentified (certified as it stands). A person's to do."),
        );
        r.add(
            Command::with_args(
                "review.suggest",
                "Suggest sheet answers",
                Menu::Review,
                obj(
                    json!({
                        "slide": slide_prop,
                        "suggestions": {
                            "type": "array",
                            "description": "{key, answer, why}: key from review.sheet, an answer the item takes, or null to take a suggestion back, and one sentence for the reviewer",
                            "items": {"type": "object", "properties": {
                                "key": {"type": "string"},
                                "answer": {"type": ["string", "null"]},
                                "why": {"type": "string"}
                            }, "required": ["key", "answer"]}
                        }
                    }),
                    &["suggestions"],
                ),
                suggest_items,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Suggest answers to items on a slide's PHI decision sheet, each with a reason, for the person reviewing to accept or overrule. A suggestion is never an answer, and nothing is signed off. For agents triaging a review; refused on a slide not checked yet or signed off."),
        );
        r.add(
            Command::with_args(
                "review.triage",
                "Suggest a triage",
                Menu::Review,
                obj(
                    json!({
                        "slides": {
                            "type": "array",
                            "description": "{slide, tier, why}: none (nothing that could identify anyone), pen (pen marks, no characters), look (not settled) or text (writing, a label, a sticker), and one line for the reviewer",
                            "items": {"type": "object", "properties": {
                                "slide": {"type": "string"},
                                "tier": {"type": "string", "enum": ["none", "pen", "look", "text"]},
                                "why": {"type": "string"}
                            }, "required": ["slide", "tier", "why"]}
                        },
                        "case": {"type": "string", "description": "The case summary is about"},
                        "summary": {"type": "string", "description": "One line on the case"},
                        "case_tier": {"type": "string", "enum": ["none", "pen", "look", "text"], "description": "Only to rate the case higher than its slides"},
                        "agent": {"type": "string", "description": "The agent's name"},
                        "model": {"type": "string", "description": "The model it runs on"},
                        "prompt_version": {"type": "string"}
                    }),
                    &["agent", "model"],
                ),
                triage,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Record how risky slides look before a person reviews them, with a reason, and a line on their case. Shown on the decision sheet and in review mode's case bar. It answers nothing, changes no PHI status and signs nothing off; refused on a slide already signed off."),
        );
        r.add(
            Command::with_args(
                "review.accept-suggestions",
                "Accept suggested answers",
                Menu::Review,
                obj(
                    json!({
                        "slide": slide_prop,
                        "keys": {"type": "array", "items": {"type": "string"}, "description": "Only these items; default every unanswered item with a suggestion"}
                    }),
                    &[],
                ),
                accept_suggestions,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Take the suggested answers on a slide's sheet as your own, for unanswered items (answers you gave stay). A person's to do; signing off is still separate."),
        );
        r.add(
            Command::with_args(
                "review.sign-off-clean",
                "Sign off slides with nothing found",
                Menu::Review,
                obj(
                    json!({
                        "slides": {"type": "array", "items": {"type": "string"}, "description": "Slide ids or names; default every slide of the open project"},
                        "note": {"type": "string"}
                    }),
                    &[],
                ),
                sign_off_clean,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Sign off, together, the slides whose PHI check found nothing (an empty decision sheet), each as deidentified, as signing each off would. Slides with any finding, not checked, checked under older rules or signed off already are skipped with a reason. A person's to do."),
        );
        r.add(
            Command::with_args(
                "review.second-look",
                "Send for a second look",
                Menu::Review,
                obj(json!({"note": {"type": "string"}, "slide": slide_prop, "advance": {"type": "boolean", "description": "Move on afterwards (default: the queue's or review mode's setting)"}}), &[]),
                second_look,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Record the slide-level decision unsure, with a note for whoever looks next. The PHI status is unchanged."),
        );
        r.add(
            Command::with_args(
                "review.second-check",
                "Second check",
                Menu::Review,
                obj(
                    json!({
                        "verdict": {"type": "string", "enum": ["confirm", "send_back"]},
                        "note": {"type": "string", "description": "Why it goes back (needed to send back)"},
                        "slide": slide_prop,
                        "advance": {"type": "boolean", "description": "In review mode, move on afterwards (default: its setting)"}
                    }),
                    &["verdict"],
                ),
                second_check,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Second-check a slide someone else signed off: confirm it, or send it back to its reviewer with a note (the sign-off is withdrawn and the PHI status returns to flagged). A person only, never the signer."),
        );
        r.add(
            Command::with_args(
                "review.withdraw",
                "Withdraw PHI sign-off",
                Menu::Review,
                obj(
                    json!({
                        "reason": {"type": "string", "description": "Why; it stays on the slide's record"},
                        "slide": slide_prop
                    }),
                    &["reason"],
                ),
                withdraw,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Withdraw a slide's PHI sign-off, your own or someone else's, with a reason. The answers stay, the slide waits for a new sign-off (PHI status flagged), and its record keeps both steps. Anyone who may sign off may do this; a person's to do."),
        );
        r.add(
            Command::with_args(
                "review.make-copy",
                "Make de-identified copy",
                Menu::Review,
                obj(json!({"slide": slide_prop}), &[]),
                make_copy,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Make a de-identified copy of a signed-off slide (the open one by default) from its reviewer's answers: fields answered strip and anything outside the allowlist left out, label and macro left out unless kept, Redact regions blacked out. The copy is checked again, added to the project as a new slide named deid-<id> with PHI status deidentified, and the original is only read."),
        );
        r.add(
            Command::with_args(
                "review.note",
                "Save review note",
                Menu::Review,
                obj(json!({"note": {"type": "string"}, "slide": slide_prop}), &["note"]),
                save_note,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Keep a note on the slide for whoever reviews it next (the pair review.note), without deciding anything. The panel saves the note when you leave the box."),
        );
        r.add(
            Command::with_args(
                "review.show-item",
                "Show a PHI sheet mark",
                Menu::Review,
                obj(json!({"key": {"type": "string"}}), &["key"]),
                show_item,
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("Zoom to a mark on the open slide's PHI decision sheet and select its box."),
        );
        r.add(
            Command::with_args(
                "review.import-candidates",
                "Import candidate regions",
                Menu::Review,
                obj(
                    json!({"dir": {"type": "string", "description": "Folder of <slide name>.geojson files"}}),
                    &["dir"],
                ),
                import_candidates,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Add regions a detector flagged to each queue slide's saved annotations, from <slide name>.geojson in a folder (the name with or without its extensions). Features without a class get Candidate. The open slide's boxes go into its live annotations; importing again replaces earlier Candidate boxes, and boxes the reviewer reclassified stay."),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::project::KeyValue;
    use patina_core::review::KEY_DECISION;

    fn slide(id: &str, name: &str, tags: &[&str], pairs: &[(&str, &str)]) -> Slide {
        Slide {
            id: id.into(),
            name: name.into(),
            uri: format!("/slides/{name}"),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            metadata: pairs
                .iter()
                .map(|(k, v)| KeyValue {
                    key: (*k).into(),
                    value: (*v).into(),
                    source: SOURCE.into(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn summary_counts_and_hides_names_when_blind() {
        let slides = vec![
            slide(
                "1",
                "secret-name",
                &["q"],
                &[(KEY_ORDER, "1"), (KEY_DECISION, "pen-mark")],
            ),
            slide("2", "b", &["q"], &[(KEY_ORDER, "2")]),
        ];
        let q = queue(&slides, "q");
        let review = ReviewSession {
            tag: "q".into(),
            blind: true,
        };
        let s = summary(&q, Some("1"), &review);
        assert_eq!(s["decided"], 1);
        assert_eq!(s["remaining"], 1);
        assert_eq!(s["counts"]["pen-mark"], 1);
        assert_eq!(s["position"], 1);
        assert!(s["current"].get("name").is_none(), "{s}");
        assert!(!s.to_string().contains("secret-name"));
    }
}
