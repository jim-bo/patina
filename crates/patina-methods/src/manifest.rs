//! `method.toml`: reading it, and saying plainly what is wrong with it.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::params;

/// The file that makes a folder a method.
pub const FILE: &str = "method.toml";

/// Kinds of image a method can say it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Modality {
    Brightfield,
    Multiplex,
    Xenium,
    Ct,
    Mri,
    Pet,
}

/// What one run covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// An area the person outlined.
    Roi,
    /// The whole slide.
    Slide,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    schema: u32,
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    licence: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    limits: String,
    modalities: Vec<Modality>,
    scope: String,
    runtime: Runtime,
    #[serde(default)]
    inputs: Inputs,
    outputs: Outputs,
    #[serde(default)]
    params_schema: Option<Value>,
    #[serde(default)]
    resources: Resources,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Runtime {
    kind: String,
    #[serde(default)]
    argv: Vec<String>,
    #[serde(default)]
    gpu: Gpu,
    /// Environment variables to pass on besides the usual ones.
    #[serde(default)]
    env: Vec<String>,
    // Of kinds that come later, so that such a file gets a clear answer.
    #[serde(default, rename = "image")]
    _image: Option<String>,
    #[serde(default, rename = "network")]
    _network: Option<String>,
    #[serde(default, rename = "endpoint")]
    _endpoint: Option<String>,
    #[serde(default, rename = "auth")]
    _auth: Option<String>,
}

/// Whether the method wants a graphics card. Shown to the person; not checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gpu {
    #[default]
    None,
    Optional,
    Required,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inputs {
    #[serde(default, skip_serializing)]
    slide: Option<String>,
    #[serde(default)]
    pub um_per_px: Option<f64>,
    #[serde(default)]
    pub tile_px: Option<u32>,
    #[serde(default)]
    pub overlap_px: Option<u32>,
    /// Classes of the outlines the method wants to see.
    #[serde(default, skip_serializing)]
    pub annotations: Vec<String>,
    #[serde(default, skip_serializing)]
    detections: bool,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outputs {
    #[serde(default)]
    pub scored_points: bool,
    #[serde(default)]
    pub prediction_map: bool,
    #[serde(default)]
    pub summary_table: bool,
    #[serde(default)]
    detections: bool,
    #[serde(default)]
    regions: bool,
    #[serde(default)]
    mask: bool,
}

/// What the method says it needs. Only the time is enforced.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resources {
    #[serde(default)]
    pub cpus: Option<u32>,
    #[serde(default)]
    pub memory_gb: Option<f64>,
    #[serde(default)]
    pub max_wall_minutes: Option<f64>,
}

/// `limits` is kept with every layer.
const MAX_LIMITS: usize = 1000;

/// An installed method, read and checked. Nothing has run yet.
#[derive(Debug, Clone)]
pub struct Method {
    pub id: String,
    pub name: String,
    pub version: String,
    pub licence: String,
    pub description: String,
    /// What its results can't say, shown beside each of them.
    pub limits: String,
    pub modalities: Vec<Modality>,
    pub scope: Scope,
    /// The command, as the person should see it before agreeing to it.
    pub argv: Vec<String>,
    /// Environment variables it asks for by name, also to be shown.
    pub env: Vec<String>,
    pub gpu: Gpu,
    pub resources: Resources,
    /// The folder `method.toml` is in; the command runs there.
    pub dir: PathBuf,
    /// SHA-256 over `method.toml` and the files the command line names.
    /// Modules those files import are not covered.
    pub digest: String,
    pub(crate) inputs: Inputs,
    pub(crate) outputs: Outputs,
    schema: Value,
}

impl Method {
    /// Reads the method in `dir`.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(FILE);
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| format!("{}: not UTF-8 text", path.display()))?;
        Self::parse(text, dir).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn parse(text: &str, dir: &Path) -> Result<Self, String> {
        let f: File = toml::from_str(text).map_err(|e| e.to_string())?;
        if f.schema != 1 {
            return Err(format!(
                "schema {} is not known; this Patina reads 1",
                f.schema
            ));
        }
        check_id(&f.id)?;
        for (what, value) in [("name", &f.name), ("version", &f.version)] {
            if value.trim().is_empty() {
                return Err(format!("`{what}` is empty"));
            }
        }
        if f.limits.len() > MAX_LIMITS {
            return Err(format!("`limits` is longer than {MAX_LIMITS} letters"));
        }
        if f.modalities.is_empty() {
            return Err("`modalities` is empty".into());
        }
        let scope = match f.scope.as_str() {
            "roi" => Scope::Roi,
            "slide" => Scope::Slide,
            other => return Err(later("scope", other, "`roi` and `slide`")),
        };
        if f.runtime.kind != "command" {
            return Err(later("runtime.kind", &f.runtime.kind, "`command`"));
        }
        if f.runtime.argv.first().is_none_or(|a| a.trim().is_empty()) {
            return Err("`runtime.argv` needs a program to run".into());
        }
        for name in &f.runtime.env {
            let ok =
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            if !ok {
                return Err(format!("`runtime.env`: {name:?} is not a variable's name"));
            }
            if name.to_ascii_uppercase().starts_with("PATINA") {
                return Err(format!(
                    "`runtime.env`: {name} is Patina's own and is not passed on"
                ));
            }
        }
        match f.inputs.slide.as_deref() {
            Some("file_ro") => {}
            Some(other) => return Err(later("inputs.slide", other, "`file_ro`")),
            None => return Err("`inputs.slide` is missing; write `file_ro`".into()),
        }
        if f.inputs.detections {
            return Err(later("inputs", "detections", "outlines (`annotations`)"));
        }
        if f.inputs
            .um_per_px
            .is_some_and(|v| !(v.is_finite() && v > 0.0))
        {
            return Err("`inputs.um_per_px` must be above 0".into());
        }
        if f.resources
            .max_wall_minutes
            .is_some_and(|v| !(v.is_finite() && v > 0.0))
        {
            return Err("`resources.max_wall_minutes` must be above 0".into());
        }
        let o = f.outputs;
        for (asked, name) in [
            (o.detections, "detections"),
            (o.regions, "regions"),
            (o.mask, "mask"),
        ] {
            if asked {
                let now = "`scored_points`, `prediction_map` and `summary_table`";
                return Err(later("outputs", name, now));
            }
        }
        if !(o.scored_points || o.prediction_map || o.summary_table) {
            return Err("`outputs` names nothing the method writes".into());
        }
        let schema = f.params_schema.unwrap_or(Value::Null);
        params::check_schema(&schema)?;
        Ok(Self {
            digest: digest(text.as_bytes(), dir, &f.runtime.argv)?,
            id: f.id,
            name: f.name.trim().to_owned(),
            version: f.version.trim().to_owned(),
            licence: f.licence,
            description: f.description,
            limits: f.limits.trim().to_owned(),
            modalities: f.modalities,
            scope,
            argv: f.runtime.argv,
            env: f.runtime.env,
            gpu: f.runtime.gpu,
            resources: f.resources,
            dir: dir.to_owned(),
            inputs: f.inputs,
            outputs: f.outputs,
            schema,
        })
    }

    /// The JSON Schema of its parameters, for a form or an agent's tool.
    pub fn params_schema(&self) -> &Value {
        &self.schema
    }

    /// `args` with the defaults filled in, or what is wrong with them.
    pub fn params(&self, args: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        params::resolve(&self.schema, args)
    }

    /// The classes of the outlines it wants, empty for none.
    pub fn annotation_classes(&self) -> &[String] {
        &self.inputs.annotations
    }
}

fn later(field: &str, value: &str, now: &str) -> String {
    format!("`{field}`: {value:?} is not supported; this Patina supports {now}")
}

/// Part of a layer's id, whose length and letters are limited.
fn check_id(id: &str) -> Result<(), String> {
    let letters = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let ok = id.len() <= 64
        && id.split('.').all(|part| {
            part.bytes().next().is_some_and(letters)
                && part.bytes().all(|b| letters(b) || b == b'-' || b == b'_')
        });
    if ok {
        return Ok(());
    }
    Err(format!(
        "`id` {id:?} must be at most 64 small letters, digits, `-`, `_` and `.`, \
         such as `lab.mitosis-finder`"
    ))
}

/// Over the manifest and every file in the method's folder that the command
/// line names, so that a changed script counts as a changed method.
fn digest(manifest: &[u8], dir: &Path, argv: &[String]) -> Result<String, String> {
    let mut all = Sha256::new();
    all.update(Sha256::digest(manifest));
    for arg in argv {
        let path = dir.join(arg);
        if !path.is_file() {
            continue;
        }
        let mut file = std::fs::File::open(&path).map_err(|e| format!("{arg}: {e}"))?;
        let mut one = Sha256::new();
        let mut buf = vec![0; 1 << 16];
        loop {
            let n = file.read(&mut buf).map_err(|e| format!("{arg}: {e}"))?;
            if n == 0 {
                break;
            }
            one.update(&buf[..n]);
        }
        all.update(one.finalize());
    }
    Ok(hex(&all.finalize()))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Every method installed in `dir`: its subfolders with a `method.toml`, by
/// folder name. One that can't be read is an error in its place, so that a
/// list can say why it is missing. No such folder means no methods.
pub fn load_dir(dir: &Path) -> Vec<Result<Method, String>> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.join(FILE).is_file())
        .collect();
    dirs.sort();
    let mut seen: Vec<(String, PathBuf)> = Vec::new();
    dirs.iter()
        .map(|dir| {
            let m = Method::load(dir)?;
            if let Some((_, first)) = seen.iter().find(|(id, _)| *id == m.id) {
                return Err(format!(
                    "{}: the id `{}` is already used by {}",
                    dir.join(FILE).display(),
                    m.id,
                    first.display()
                ));
            }
            seen.push((m.id.clone(), dir.clone()));
            Ok(m)
        })
        .collect()
}
