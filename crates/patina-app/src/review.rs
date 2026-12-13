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
//! `review`, and the queue order is a pair too. Each slide the queue opens
//! gets the `Redact` and `Candidate` classes if it lacks them. Every action is a command,
//! so the panel, shortcuts, `--automation` and MCP agents share one path.
//! See `docs/review.md`.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use patina_api::{
    Command, Extension, Key, Menu, Modifiers, Registry, ReviewSession, Value, Viewer, json,
};
use patina_core::Action as Permission;
use patina_core::project::{ProjectId, ProjectStore, Slide, SlideFilter, SlideQuery};

use crate::loader::block_on;

/// The metadata source review pairs are recorded under.
pub const SOURCE: &str = "review";
pub const KEY_DECISION: &str = "review.decision";
pub const KEY_NOTE: &str = "review.note";
pub const KEY_BY: &str = "review.by";
pub const KEY_AT: &str = "review.at";
pub const KEY_ORDER: &str = "review.order";
/// The tag a queue uses when none is given.
pub const DEFAULT_TAG: &str = "needs-review";
/// Annotations of this class are exported as redaction regions.
pub const REDACT_CLASS: &str = "Redact";
/// The class given to imported candidate regions that have none.
pub const CANDIDATE_CLASS: &str = "Candidate";

/// The answers a reviewer can give, in panel and shortcut order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Decision {
    /// Marker ink only (circling, dots, arrows): nothing to redact.
    PenMark,
    /// Writing that must be redacted; draw `Redact` regions over it.
    Text,
    /// Nothing written on the slide.
    Clear,
    /// Needs a second look.
    Unsure,
}

impl Decision {
    pub const ALL: [Decision; 4] = [
        Decision::PenMark,
        Decision::Text,
        Decision::Clear,
        Decision::Unsure,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Decision::PenMark => "pen-mark",
            Decision::Text => "text",
            Decision::Clear => "clear",
            Decision::Unsure => "unsure",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Decision::PenMark => "Pen mark only",
            Decision::Text => "Text: redact",
            Decision::Clear => "Clear",
            Decision::Unsure => "Unsure",
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Decision::PenMark => "review.mark-pen",
            Decision::Text => "review.mark-text",
            Decision::Clear => "review.mark-clear",
            Decision::Unsure => "review.mark-unsure",
        }
    }

    /// The shortcut key, with [`SHORTCUT_MODIFIERS`].
    pub fn key(self) -> Key {
        match self {
            Decision::PenMark => Key::Num1,
            Decision::Text => Key::Num2,
            Decision::Clear => Key::Num3,
            Decision::Unsure => Key::Num4,
        }
    }

    pub fn parse(s: &str) -> Option<Decision> {
        Decision::ALL.into_iter().find(|d| d.id() == s)
    }
}

/// The modifier for every review shortcut: Alt (Option on a Mac), so the
/// bare digits stay with channel toggles and the letters with tools.
pub const SHORTCUT_MODIFIERS: Modifiers = Modifiers::ALT;

/// A review pair (from the `review` source only, so a person's own
/// `review.*` pairs never count as decisions).
pub fn pair<'a>(slide: &'a Slide, key: &str) -> Option<&'a str> {
    slide
        .metadata
        .iter()
        .find(|kv| kv.source == SOURCE && kv.key == key)
        .map(|kv| kv.value.as_str())
}

pub fn decision(slide: &Slide) -> Option<Decision> {
    pair(slide, KEY_DECISION).and_then(Decision::parse)
}

fn order(slide: &Slide) -> Option<u64> {
    pair(slide, KEY_ORDER).and_then(|v| v.parse().ok())
}

/// The queue: slides with `tag`, by their recorded order, then name.
pub fn queue<'a>(slides: &'a [Slide], tag: &str) -> Vec<&'a Slide> {
    let mut q: Vec<&Slide> = slides
        .iter()
        .filter(|s| s.tags.iter().any(|t| t == tag))
        .collect();
    q.sort_by(|a, b| {
        (order(a).unwrap_or(u64::MAX), &a.name, &a.id).cmp(&(
            order(b).unwrap_or(u64::MAX),
            &b.name,
            &b.id,
        ))
    });
    q
}

/// Counts and position, as `review.status` returns them and the panel
/// shows them.
pub fn summary(queue: &[&Slide], open: Option<&str>, review: &ReviewSession) -> Value {
    let mut counts: BTreeMap<&str, usize> = Decision::ALL.iter().map(|d| (d.id(), 0)).collect();
    for s in queue {
        if let Some(d) = decision(s) {
            *counts.entry(d.id()).or_default() += 1;
        }
    }
    let decided: usize = counts.values().sum();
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

/// Index of the next slide after `from` (wrapping) with no decision.
fn next_undecided(queue: &[&Slide], from: Option<usize>) -> Option<usize> {
    let n = queue.len();
    let start = from.map_or(0, |i| i + 1);
    (0..n)
        .map(|k| (start + k) % n)
        .find(|&i| decision(queue[i]).is_none())
}

type Ctx = (Arc<dyn ProjectStore>, ProjectId);

fn project(v: &dyn Viewer) -> Result<Ctx, String> {
    v.project().ok_or_else(|| "no project is open".to_owned())
}

fn running(v: &dyn Viewer) -> Result<ReviewSession, String> {
    v.review()
        .ok_or_else(|| "no review is running (Tools > Start review)".to_owned())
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

/// Colours of the classes a review slide is given, if it lacks them.
const REVIEW_CLASSES: [(&str, [u8; 3]); 2] = [
    (REDACT_CLASS, [230, 40, 40]),
    (CANDIDATE_CLASS, [240, 180, 0]),
];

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
    let mut kept: Vec<&Slide> = Vec::new();
    let mut new: Vec<&Slide> = Vec::new();
    for s in &slides {
        if order(s).is_some() && !reshuffle {
            kept.push(s);
        } else {
            new.push(s);
        }
    }
    kept.sort_by_key(|s| (order(s), s.name.clone()));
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
    for (i, s) in kept.iter().chain(new.iter()).enumerate() {
        let want = format!("{:06}", i + 1);
        if pair(s, KEY_ORDER) != Some(want.as_str()) {
            block_on(ctx.0.set_metadata(
                &ctx.1,
                std::slice::from_ref(&s.id),
                SOURCE,
                &[(KEY_ORDER.to_owned(), want)],
            ))
            .map_err(e)?;
        }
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
    let mut pairs = vec![
        (KEY_DECISION.to_owned(), d.id().to_owned()),
        (KEY_BY.to_owned(), v.actor()),
    ];
    if let Some(t) = v.now() {
        pairs.push((KEY_AT.to_owned(), t));
    }
    if let Some(n) = note {
        pairs.push((KEY_NOTE.to_owned(), n));
    }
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

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// Every queue slide's decision as CSV, one row per slide in queue order.
pub fn decisions_csv(queue: &[&Slide]) -> String {
    let mut out = String::from("order,slide_id,slide,uri,decision,note,decided_by,decided_at\n");
    for (i, s) in queue.iter().enumerate() {
        let row = [
            (i + 1).to_string(),
            s.id.clone(),
            s.name.clone(),
            s.uri.clone(),
            decision(s).map_or(String::new(), |d| d.id().to_owned()),
            pair(s, KEY_NOTE).unwrap_or_default().to_owned(),
            pair(s, KEY_BY).unwrap_or_default().to_owned(),
            pair(s, KEY_AT).unwrap_or_default().to_owned(),
        ];
        out += &row
            .iter()
            .map(|f| csv_field(f))
            .collect::<Vec<_>>()
            .join(",");
        out.push('\n');
    }
    out
}

fn class_of(f: &Value) -> Option<&str> {
    f["properties"]["classification"]["name"].as_str()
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
        for mut f in fc["features"].as_array().cloned().unwrap_or_default() {
            if !class_of(&f).is_some_and(|c| c.eq_ignore_ascii_case(REDACT_CLASS)) {
                continue;
            }
            f["properties"]["slide"] = json!(s.name);
            f["properties"]["slide_id"] = json!(s.id);
            out.push(f);
        }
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

/// File-name stems to look for a slide's candidates under: the whole name,
/// then without its last extension, then without all of them.
fn stems(name: &str) -> Vec<String> {
    let mut out = vec![name.to_owned()];
    if let Some((a, _)) = name.rsplit_once('.') {
        out.push(a.to_owned());
    }
    if let Some((a, _)) = name.split_once('.') {
        out.push(a.to_owned());
    }
    out.dedup();
    out
}

fn import_candidates(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let (ctx, review, slides) = current(v)?;
    let dir = std::path::PathBuf::from(args["dir"].as_str().ok_or("a folder is required")?);
    let open = v.open_project_slide_id();
    let (mut slides_done, mut features, mut missing, mut skipped) = (0, 0, Vec::new(), Vec::new());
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
        let list = match &new["type"] {
            Value::String(t) if t == "FeatureCollection" => {
                new["features"].as_array().cloned().unwrap_or_default()
            }
            Value::String(t) if t == "Feature" => vec![new.clone()],
            _ => return Err(format!("{}: not GeoJSON features", file.display())),
        };
        let mut parsed = Vec::new();
        for mut f in list {
            if class_of(&f).is_none() {
                f["properties"]["classification"] = json!({"name": CANDIDATE_CLASS});
            }
            // Review classes keep their own colours when the file gives none.
            let class = f["properties"]["classification"].clone();
            if class.get("color").is_none()
                && class.get("colorRGB").is_none()
                && let Some((_, rgb)) = REVIEW_CLASSES
                    .iter()
                    .find(|(n, _)| Some(*n) == class_of(&f))
            {
                f["properties"]["classification"]["color"] = json!(rgb);
            }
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
            // reclassified (to Redact, say) are no longer candidates and stay.
            let old: Vec<String> = anns
                .all()
                .iter()
                .filter(|a| a.class.as_deref() == Some(CANDIDATE_CLASS))
                .map(|a| a.id.clone())
                .collect();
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
        let mut all = saved.features["features"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        all.retain(|f| class_of(f) != Some(CANDIDATE_CLASS));
        for (f, _) in parsed {
            all.push(f);
            features += 1;
        }
        block_on(ctx.0.save_annotations(
            &ctx.1,
            &s.id,
            json!({"type": "FeatureCollection", "features": all}),
            saved.revision,
        ))
        .map_err(e)?;
        slides_done += 1;
    }
    v.project_changed();
    Ok(json!({
        "slides": slides_done,
        "features": features,
        "missing": missing,
        "skipped_open": skipped,
    }))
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
                Menu::Tools,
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
            Command::new("review.stop", "Stop review", Menu::Tools, |v| {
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
                Menu::Tools,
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
                Menu::Tools,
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
                Command::new(d.command(), d.label(), Menu::Tools, move |v| {
                    if let Err(err) = decide(v, d, None, None, true) {
                        v.notify(err);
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
                    Menu::Tools,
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
                Menu::Tools,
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
        r.add(
            Command::with_args(
                "review.import-candidates",
                "Import candidate regions",
                Menu::Tools,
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
    fn queue_keeps_tagged_slides_in_recorded_order() {
        let slides = vec![
            slide("1", "b", &["needs-review"], &[(KEY_ORDER, "000002")]),
            slide("2", "a", &["needs-review"], &[(KEY_ORDER, "000001")]),
            slide("3", "c", &["other"], &[]),
            slide("4", "0", &["needs-review"], &[]),
        ];
        let q: Vec<&str> = queue(&slides, "needs-review")
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(q, ["2", "1", "4"]);
    }

    #[test]
    fn only_review_source_pairs_count() {
        let mut s = slide("1", "a", &["needs-review"], &[]);
        s.metadata.push(KeyValue {
            key: KEY_DECISION.into(),
            value: "clear".into(),
            source: "user".into(),
        });
        assert_eq!(decision(&s), None);
        s.metadata.push(KeyValue {
            key: KEY_DECISION.into(),
            value: "text".into(),
            source: SOURCE.into(),
        });
        assert_eq!(decision(&s), Some(Decision::Text));
    }

    #[test]
    fn next_undecided_wraps_and_skips_decided() {
        let slides = vec![
            slide(
                "1",
                "a",
                &["q"],
                &[(KEY_ORDER, "1"), (KEY_DECISION, "clear")],
            ),
            slide("2", "b", &["q"], &[(KEY_ORDER, "2")]),
            slide(
                "3",
                "c",
                &["q"],
                &[(KEY_ORDER, "3"), (KEY_DECISION, "text")],
            ),
        ];
        let q = queue(&slides, "q");
        assert_eq!(next_undecided(&q, Some(2)), Some(1));
        assert_eq!(next_undecided(&q, Some(1)), Some(1));
        assert_eq!(next_undecided(&q, None), Some(1));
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

    #[test]
    fn csv_quotes_fields() {
        let slides = vec![slide(
            "1",
            "a,b",
            &["q"],
            &[(KEY_DECISION, "text"), (KEY_NOTE, "says \"OK\"")],
        )];
        let q = queue(&slides, "q");
        let csv = decisions_csv(&q);
        assert!(csv.contains("\"a,b\""), "{csv}");
        assert!(csv.contains("\"says \"\"OK\"\"\""), "{csv}");
        assert!(csv.lines().nth(1).unwrap().contains(",text,"));
    }

    #[test]
    fn stems_try_names_without_extensions() {
        assert_eq!(
            stems("CASE_1_hne.ome.tiff"),
            ["CASE_1_hne.ome.tiff", "CASE_1_hne.ome", "CASE_1_hne"]
        );
        assert_eq!(stems("plain"), ["plain"]);
    }
}
