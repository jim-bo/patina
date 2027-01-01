//! Setting up a study: registering a set of slides with their cases, and
//! each slide's PHI status.
//!
//! Both MCP servers offer these. `patina-server` does it for a server
//! project (`register_slides`, `phi_status`, `set_phi`), and
//! `patina-desktop` does it for the open project, local or on a server
//! (`project_register_slides`, `phi_status`, `phi_set`). The rules, the
//! request and reply shapes and the registering itself live here, over any
//! [`ProjectStore`], so the two cannot drift apart:
//!
//! - at most [`REGISTER_MAX`] slides in one call: a large import is started
//!   by a person (an import plan), not by an agent in one go;
//! - a slide's case is the [`CASE_KEY`] key-value;
//! - an agent may tighten a slide's PHI status ([`PHI_BY_AGENT`]) but never
//!   clear it; `no_findings` comes only from the PHI check and
//!   `deidentified` only from a person who certifies it;
//! - slides from a public dataset's catalog are not checked for PHI unless
//!   asked (`phi_check`): they start `public_source`, which counts as
//!   released, as `no_findings` does.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::access::Action;
use crate::error::{PatinaError, Result};
use crate::project::{Dataset, NewSlide, ProjectId, ProjectStore, SOURCE_USER, SlideRef};

/// The most slides one register call takes, so a mistaken folder cannot
/// pull thousands of files into a project in one go. Large imports are
/// the import plan's job, started by a person.
pub const REGISTER_MAX: usize = 200;

/// The key-value key that names a slide's case, until cases are records
/// (bulk import decided project > case > slides). The catalog writes the
/// same key.
pub const CASE_KEY: &str = "Case";

/// A slide's PHI states (docs/reference/phi-checks.md). Slides start
/// `unknown`, or [`PUBLIC_SOURCE`] when they come from a public dataset.
pub const PHI_STATES: [&str; 6] = [
    "unknown",
    "flagged",
    "no_findings",
    "contains_phi",
    "deidentified",
    PUBLIC_SOURCE,
];

/// The PHI state of a slide added from a public dataset's catalog without a
/// check: its publisher released it, so it is treated as released. Set only
/// when the slide is added, never by hand; the PHI check, if run, can still
/// flag it.
pub const PUBLIC_SOURCE: &str = "public_source";

/// Whether `uri` names a slide in a bucket, a public repository or on the web, which is where
/// public datasets are streamed from. Only such slides can be marked
/// [`PUBLIC_SOURCE`]: a file on this computer or the server is never one.
pub fn public_uri(uri: &str) -> bool {
    let u = uri.trim().to_ascii_lowercase();
    [
        "s3://",
        "gs://",
        "hf://",
        "crdc://",
        "aspera://",
        "synapse://",
        "https://",
        "http://",
    ]
    .iter()
    .any(|p| u.starts_with(p))
}

/// The catalog dataset a new slide is marked as coming from, if it may be
/// marked [`PUBLIC_SOURCE`] (see [`NewSlide::public_source`]).
pub fn marks_public(slide: &NewSlide) -> Option<&str> {
    slide
        .public_source
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty() && public_uri(&slide.uri))
}

/// PHI states an agent or script may set: it may tighten, never clear.
/// (`unknown` is left out too: from `contains_phi` it would open the slide
/// to an agentic check.)
pub const PHI_BY_AGENT: [&str; 2] = ["flagged", "contains_phi"];

/// The permission needed to set `state` by hand, or why nobody may.
/// `flagged` and `contains_phi` need the right to annotate; moving a slide
/// back to `unknown` (to be checked again) needs the right to organise.
pub fn phi_by_hand(state: &str) -> std::result::Result<Action, String> {
    match state {
        "flagged" | "contains_phi" => Ok(Action::Annotate),
        "unknown" => Ok(Action::Organise),
        "no_findings" | "deidentified" => Err(format!(
            "{state} is set by the PHI check or a certifier, not by hand"
        )),
        PUBLIC_SOURCE => Err(format!(
            "{PUBLIC_SOURCE} is set when slides are added from a public dataset's catalog, not by hand"
        )),
        _ => Err(format!(
            "unknown PHI state {state:?}: one of {}",
            PHI_STATES.join(", ")
        )),
    }
}

/// Whether moving a slide's PHI status from `from` to `to` loosens a
/// person's decision: `contains_phi` (a person confirmed PHI) back to
/// `flagged` (only suspected). Agents may never do it; a person needs the
/// same right as for `unknown`.
pub fn phi_loosens(from: &str, to: &str) -> bool {
    from == "contains_phi" && to == "flagged"
}

/// Why an agent may not move a slide's status from `from` to `to`, if it
/// may not: agents only tighten.
pub fn phi_by_agent_from(slide: &str, from: &str, to: &str) -> std::result::Result<(), String> {
    if phi_loosens(from, to) {
        Err(format!(
            "slide {slide} is marked contains_phi by a person; an agent may only tighten a PHI status, \
             so it cannot be moved back to {to}"
        ))
    } else {
        Ok(())
    }
}

/// Whether an agent (or a script) may set `state`, and why not.
pub fn phi_by_agent(state: &str) -> std::result::Result<(), String> {
    if PHI_BY_AGENT.contains(&state) {
        Ok(())
    } else {
        Err(format!(
            "an agent may set {}; {state} is set by the PHI check or a person",
            PHI_BY_AGENT.join(", ")
        ))
    }
}

/// The status the automated PHI check leaves: `flagged` or `no_findings`,
/// unless a person already said `contains_phi` or `deidentified`, which
/// the check keeps. A public dataset's slide the check finds nothing on
/// stays `public_source`.
pub fn phi_after_check(current: &str, flagged: bool) -> &'static str {
    match current {
        "contains_phi" => "contains_phi",
        "deidentified" => "deidentified",
        _ if flagged => "flagged",
        PUBLIC_SOURCE => PUBLIC_SOURCE,
        _ => "no_findings",
    }
}

/// One slide's PHI status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PhiStatus {
    pub slide: String,
    pub name: String,
    pub phi: String,
    #[serde(default)]
    pub set_by: Option<String>,
    #[serde(default)]
    pub set_at: Option<String>,
    /// Where the slide stands, from this status and from what its check and
    /// its review say: what slide lists show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<crate::phi_standing::PhiStanding>,
    /// What kinds of thing its check found, in words and without any value,
    /// for a slide that nobody has signed off. Only a server's list has it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found: Vec<String>,
}

/// A request to register slides.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RegisterRequest {
    pub slides: Vec<RegisterEntry>,
    /// Link every slide to this dataset: an id, or a name (created when no
    /// dataset has it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    /// Tags for every slide, such as `needs-review`.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Where the key-values come from: `user` (the default), or
    /// `catalog:<id>` for what a public dataset's catalog says about each
    /// slide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// For a `catalog:<id>` source: check the slides for PHI as they are
    /// added. Off by default, since a public dataset's slides were released
    /// by their publisher; they are marked `public_source` instead. Other
    /// sources are always checked as the server is set up to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phi_check: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RegisterEntry {
    /// A slide file (or OME-Zarr folder) where the project's store can read
    /// it: on this computer for a local project, under the server's slide
    /// folders for a server project.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub description: String,
    /// The case the slide belongs to, kept as the [`CASE_KEY`] key-value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<String>,
    /// More key-value pairs for this slide.
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Registered {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<String>,
    /// The project already had this file; its record was reused.
    #[serde(default)]
    pub existing: bool,
    /// Added from a public dataset without a PHI check: `public_source`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public_source: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The catalog dataset a request's slides come from when they are to be
/// marked `public_source` (a `catalog:<id>` source without `phi_check`).
pub fn public_dataset(req: &RegisterRequest) -> Option<&str> {
    if req.phi_check == Some(true) {
        return None;
    }
    req.source
        .as_deref()
        .map(str::trim)
        .and_then(|s| s.strip_prefix("catalog:"))
        .filter(|id| !id.is_empty())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RegisterResult {
    pub slides: Vec<Registered>,
    pub added: usize,
    pub existing: usize,
    pub failed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<Dataset>,
    pub tags: Vec<String>,
    /// The dataset did not exist and was made for this call.
    #[serde(default, skip_serializing)]
    pub dataset_created: bool,
}

/// Check a request before anything is opened, and return the key-value
/// source it names.
pub fn check_request(req: &RegisterRequest) -> Result<String> {
    if req.slides.is_empty() {
        return Err(PatinaError::Backend("no slides to register".into()));
    }
    if req.slides.len() > REGISTER_MAX {
        return Err(PatinaError::Backend(format!(
            "{} slides is more than {REGISTER_MAX} in one call: register them in smaller batches, \
             or use an import plan for a large study",
            req.slides.len()
        )));
    }
    match req.source.as_deref().map(str::trim) {
        None | Some("") | Some("user") => Ok(SOURCE_USER.to_owned()),
        Some(s)
            if s.strip_prefix("catalog:").is_some_and(|id| {
                !id.is_empty()
                    && id
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            }) =>
        {
            Ok(s.to_owned())
        }
        Some(s) => Err(PatinaError::Backend(format!(
            "metadata source {s:?}: use user or catalog:<id>"
        ))),
    }
}

/// The name a registered slide gets when none is given: the file name.
pub fn default_name(path: &str) -> String {
    std::path::Path::new(path.trim_end_matches(['/', '\\']))
        .file_name()
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// Register `req`'s slides in `project`: each file not already in the
/// project is opened by `open` (which checks the path and reads what the
/// new slide record needs) and added; files already there are reused, so a
/// retry is safe. Every slide gets its case, its key-values, the tags and
/// the dataset. One file that cannot be opened does not stop the others;
/// it is reported with its error.
pub async fn register<F, Fut>(
    store: &dyn ProjectStore,
    project: &ProjectId,
    req: &RegisterRequest,
    mut open: F,
) -> Result<RegisterResult>
where
    F: FnMut(RegisterEntry) -> Fut,
    Fut: Future<Output = std::result::Result<NewSlide, String>>,
{
    let source = check_request(req)?;
    let mut known: HashMap<String, SlideRef> = store
        .list_slides(project)
        .await?
        .into_iter()
        .map(|s| (s.uri.clone(), s))
        .collect();

    let mut out = Vec::with_capacity(req.slides.len());
    let mut pairs: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for e in &req.slides {
        let path = e.path.trim().to_owned();
        let mut r = Registered {
            path: e.path.clone(),
            id: None,
            name: None,
            case: e
                .case
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(str::to_owned),
            existing: false,
            public_source: false,
            error: None,
        };
        let slide = if path.is_empty() {
            Err("a slide needs a path".to_owned())
        } else if let Some(s) = known.get(&path) {
            Ok((s.clone(), true))
        } else {
            match open(e.clone()).await {
                Err(err) => Err(err),
                Ok(mut new) => {
                    new.uri = path.clone();
                    new.public_source = public_dataset(req).map(str::to_owned);
                    if let Some(n) = e.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                        new.name = n.to_owned();
                    }
                    if new.name.trim().is_empty() {
                        new.name = default_name(&path);
                    }
                    if new.description.is_empty() {
                        new.description = e.description.clone();
                    }
                    let name = new.name.clone();
                    match store.add_slide(project, new).await {
                        Ok(id) => Ok((
                            SlideRef {
                                id,
                                name,
                                uri: path.clone(),
                            },
                            false,
                        )),
                        Err(err) => Err(err.to_string()),
                    }
                }
            }
        };
        match slide {
            Ok((slide, existing)) => {
                r.public_source =
                    !existing && public_dataset(req).is_some() && public_uri(&slide.uri);
                r.id = Some(slide.id.clone());
                r.name = Some(slide.name.clone());
                r.existing = existing;
                let mut kv: Vec<(String, String)> = e
                    .metadata
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if let Some(case) = &r.case {
                    kv.retain(|(k, _)| k != CASE_KEY);
                    kv.push((CASE_KEY.to_owned(), case.clone()));
                }
                if !kv.is_empty() {
                    pairs.push((slide.id.clone(), kv));
                }
                known.insert(slide.uri.clone(), slide);
            }
            Err(err) => r.error = Some(err),
        }
        out.push(r);
    }

    let ids: Vec<String> = out.iter().filter_map(|r| r.id.clone()).collect();
    for (id, kv) in &pairs {
        store
            .set_metadata(project, std::slice::from_ref(id), &source, kv)
            .await?;
    }
    let tags: Vec<String> = req
        .tags
        .iter()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect();
    if !tags.is_empty() && !ids.is_empty() {
        store.tag_slides(project, &ids, &tags, &[]).await?;
    }
    let mut dataset = None;
    let mut dataset_created = false;
    if let Some(want) = req
        .dataset
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        let all = store.list_datasets(project).await?;
        let found = all
            .into_iter()
            .find(|d| d.id == want || d.name == want || d.name.eq_ignore_ascii_case(want));
        let d = match found {
            Some(d) => Some(d),
            // No slide registered: no empty dataset left behind (N40).
            None if ids.is_empty() => None,
            None => {
                dataset_created = true;
                Some(store.create_dataset(project, want, "").await?)
            }
        };
        if let Some(d) = d {
            if !ids.is_empty() {
                store.link_slides(project, &d.id, &ids).await?;
            }
            dataset = store
                .list_datasets(project)
                .await?
                .into_iter()
                .find(|x| x.id == d.id);
        }
    }
    Ok(RegisterResult {
        added: out.iter().filter(|r| r.id.is_some() && !r.existing).count(),
        existing: out.iter().filter(|r| r.existing).count(),
        failed: out.iter().filter(|r| r.error.is_some()).count(),
        slides: out,
        dataset,
        tags,
        dataset_created,
    })
}

/// The JSON Schema of a register request, for MCP tools and registry
/// commands. `project` adds a required project id (the server's tool);
/// `path_help` says where paths come from.
pub fn register_schema(project: bool, path_help: &str) -> Value {
    let mut props = json!({
        "slides": {
            "type": "array",
            "minItems": 1,
            "maxItems": REGISTER_MAX,
            "items": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": path_help },
                    "name": { "type": "string", "description": "Default: the file name." },
                    "description": { "type": "string" },
                    "case": { "type": "string", "description": "Case id the slide belongs to." },
                    "metadata": { "type": "object", "additionalProperties": { "type": "string" }, "description": "More key-value pairs, such as stain or block." }
                },
                "required": ["path"]
            }
        },
        "dataset": { "type": "string", "description": "Dataset id or name for every slide; created if no dataset has it." },
        "tags": { "type": "array", "items": { "type": "string" }, "description": "Tags for every slide, such as needs-review." },
        "source": { "type": "string", "description": "Where the key-values come from: user (default), or catalog:<id> for slides streamed from a public dataset in Patina's catalog." },
        "phi_check": { "type": "boolean", "description": "With source catalog:<id>: check the slides for PHI as they are added. Off by default: a public dataset's streamed slides are marked public_source (released by their publisher). Other slides are always checked as the server is set up to." }
    });
    let mut required = vec!["slides"];
    if project {
        props["project"] = json!({ "type": "string", "description": "Project id, from list_projects or create_project." });
        required.insert(0, "project");
    }
    json!({ "type": "object", "properties": props, "required": required })
}

/// The JSON Schema of a set-PHI request from an agent.
pub fn set_phi_schema(project: bool, slides_help: &str) -> Value {
    let mut props = json!({
        "slides": { "type": "array", "items": { "type": "string" }, "description": slides_help },
        "state": { "type": "string", "enum": PHI_BY_AGENT },
        "reason": { "type": "string", "description": "Why, for the audit log; for flagged, what was seen and where." }
    });
    let mut required = vec!["slides", "state"];
    if project {
        props["project"] = json!({ "type": "string" });
        required.insert(0, "project");
    }
    json!({ "type": "object", "properties": props, "required": required })
}

/// What `set_phi` tells an agent about the states.
pub const SET_PHI_HELP: &str = "Mark slides 'flagged' (likely PHI; say why in reason) or 'contains_phi' (a person confirmed PHI is present and the data is meant to be identified). Agents can tighten a status but never clear one: 'no_findings' comes only from the PHI check and 'deidentified' only from a person who certifies it. Every change records who made it, when and why.";

/// What `phi_status` tells an agent.
pub const PHI_STATUS_HELP: &str = "Every slide in the project with its PHI status (unknown, flagged, no_findings, contains_phi, deidentified or public_source), who set it and when. standing says where that and the review leave it: out_of_date_copy is a de-identified copy that a newer one replaced or whose sign-off no longer stands, not to be shared. Slides start unknown; the PHI check sets flagged or no_findings. Slides streamed from a public dataset in Patina's catalog start public_source (released by their publisher, not checked unless asked).";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::MemoryStore;

    #[test]
    fn phi_rules() {
        assert_eq!(phi_by_hand("flagged"), Ok(Action::Annotate));
        assert_eq!(phi_by_hand("unknown"), Ok(Action::Organise));
        assert!(phi_by_hand("deidentified").is_err());
        assert!(phi_by_hand("no_findings").is_err());
        assert!(phi_by_hand("nope").is_err());
        assert!(phi_by_agent("contains_phi").is_ok());
        assert!(phi_by_agent("unknown").is_err());
        assert_eq!(phi_after_check("unknown", true), "flagged");
        assert_eq!(phi_after_check("flagged", false), "no_findings");
        assert_eq!(phi_after_check("contains_phi", false), "contains_phi");
        assert_eq!(phi_after_check("deidentified", true), "deidentified");
        assert!(phi_by_hand(PUBLIC_SOURCE).is_err());
        assert!(phi_by_agent(PUBLIC_SOURCE).is_err());
        assert_eq!(phi_after_check(PUBLIC_SOURCE, false), PUBLIC_SOURCE);
        assert_eq!(phi_after_check(PUBLIC_SOURCE, true), "flagged");
    }

    #[test]
    fn public_sources_are_only_catalog_urls() {
        let s3 = NewSlide {
            uri: "s3://tcga-2-open/x/TCGA-1.svs".into(),
            public_source: Some("tcga-uvm".into()),
            ..Default::default()
        };
        assert_eq!(marks_public(&s3), Some("tcga-uvm"));
        for uri in [
            "crdc://dg.4DFC/0034b61b-4352-47a5-bc0a-45f35e56fc2c/a.svs",
            "synapse://syn1.1/a.tif",
        ] {
            assert!(public_uri(uri), "{uri}");
        }
        let local = NewSlide {
            uri: "/data/slides/x.svs".into(),
            ..s3.clone()
        };
        assert_eq!(marks_public(&local), None, "a local file is never public");
        assert_eq!(
            marks_public(&NewSlide {
                public_source: None,
                ..s3
            }),
            None
        );
        let mut req = RegisterRequest {
            source: Some("catalog:tcga-uvm".into()),
            ..Default::default()
        };
        assert_eq!(public_dataset(&req), Some("tcga-uvm"));
        req.phi_check = Some(true);
        assert_eq!(public_dataset(&req), None, "asked to check");
        req.source = Some("user".into());
        req.phi_check = None;
        assert_eq!(public_dataset(&req), None);
    }

    #[test]
    fn request_limits() {
        assert!(check_request(&RegisterRequest::default()).is_err());
        let many = RegisterRequest {
            slides: vec![RegisterEntry::default(); REGISTER_MAX + 1],
            ..Default::default()
        };
        assert!(check_request(&many).is_err());
        let bad = RegisterRequest {
            slides: vec![RegisterEntry::default()],
            source: Some("phi".into()),
            ..Default::default()
        };
        assert!(check_request(&bad).is_err());
        let ok = RegisterRequest {
            slides: vec![RegisterEntry::default()],
            source: Some("catalog:tcga-chol".into()),
            ..Default::default()
        };
        assert_eq!(check_request(&ok).unwrap(), "catalog:tcga-chol");
    }

    #[test]
    fn default_names() {
        assert_eq!(default_name("/a/b/CMU-1.svs"), "CMU-1.svs");
        assert_eq!(default_name("/a/b/img.zarr/"), "img.zarr");
    }

    #[test]
    fn register_needs_a_store_that_adds() {
        // The memory store cannot add slides: every file is reported with
        // its error and nothing else happens.
        let store = MemoryStore::new();
        store.add_project("p", "P");
        let req = RegisterRequest {
            slides: vec![RegisterEntry {
                path: "/x.svs".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let r = pollster::block_on(register(&store, &"p".to_owned(), &req, |_| async {
            Ok(NewSlide::default())
        }))
        .unwrap();
        assert_eq!(r.failed, 1);
        assert!(r.slides[0].error.is_some());
    }
}
