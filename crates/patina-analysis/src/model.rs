//! Model cards: the JSON file next to each model's weights that says what
//! it is, how to feed it and where it came from.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What a model reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputKind {
    /// R, G, B of a brightfield slide.
    Rgb,
    /// One nuclear channel (DAPI, Hoechst) of a fluorescence or multiplex
    /// slide.
    Nuclear,
    /// Up to three channels (Cellpose-SAM): R, G and B of a brightfield
    /// slide, or a cytoplasm or membrane channel and, optionally, a nuclear
    /// channel of a fluorescence slide.
    #[serde(rename = "cyto_nuclear")]
    CytoNuclear,
    /// The channels of a fluorescence slide that the card names.
    Fluorescence,
}

/// How a model's weights file is stored, which says how Patina builds the
/// network from it. Patina reads each format as its authors publish it,
/// so nothing is converted or hosted elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WeightsFormat {
    /// An ONNX graph, run by tract (your own or converted models).
    #[default]
    Onnx,
    /// StarDist's Keras weights (`stardist_weights.h5`), built as the
    /// StarDist U-Net.
    KerasH5,
    /// A PyTorch state dict; for `cellpose` models, Cellpose-SAM, for `timm`
    /// models, a pathology network, and for `kongnet` models, KongNet.
    Pytorch,
    /// A safetensors file; for `dinov2` models, DINOv2.
    Safetensors,
}

/// `<name>.json` beside the model's weights. Patina writes the cards of the
/// models it downloads from their catalogue entries; a card of your own
/// can describe an ONNX model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCard {
    pub name: String,
    pub title: String,
    /// `stardist`, `kongnet`, `cellpose`, `dinov2` or `timm`.
    pub kind: String,
    /// The weights file, relative to the card.
    pub file: String,
    #[serde(default)]
    pub format: WeightsFormat,
    #[serde(default)]
    pub sha256: Option<String>,
    pub input: InputKind,
    pub channels_in: usize,
    /// The pixel size the model was trained at; slides are read at this
    /// resolution. (Cellpose reads at the size that makes cells
    /// `diam_mean` pixels across instead.)
    #[serde(default = "one")]
    pub pixel_size_um: f64,
    #[serde(default = "two")]
    pub grid: [usize; 2],
    #[serde(default = "rays")]
    pub n_rays: usize,
    #[serde(default = "half")]
    pub prob_threshold: f32,
    #[serde(default = "nms")]
    pub nms_threshold: f32,
    /// Cellpose: cell diameter in pixels the model was trained at.
    #[serde(default = "diam")]
    pub diam_mean: f64,
    /// Cellpose: default cell diameter in µm.
    #[serde(default = "cell_um")]
    pub default_diameter_um: f64,
    /// Cellpose: tile overlap as a fraction of the tile.
    #[serde(default = "tenth")]
    pub tile_overlap_fraction: f64,
    /// Cellpose: cell probability (logit) threshold.
    #[serde(default)]
    pub cellprob_threshold: f32,
    /// Cellpose: largest flow error a mask may have.
    #[serde(default = "flow")]
    pub flow_threshold: f32,
    /// Cellpose and KongNet: smallest mask kept, in pixels at the analysis resolution.
    #[serde(default = "min_size")]
    pub min_size: usize,
    #[serde(default = "default_percentiles")]
    pub normalize_percentiles: [f64; 2],
    #[serde(default = "default_tile")]
    pub tile_size: usize,
    #[serde(default = "default_overlap")]
    pub tile_overlap: usize,
    /// KongNet: the type of cell each of its decoders finds, empty for a
    /// decoder that is not used. Cells get the names as their class.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<String>,
    #[serde(default)]
    pub licence: String,
    #[serde(default)]
    pub training_data: String,
    #[serde(default)]
    pub training_data_licence: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub citation: String,
    /// How a model trained here was made: the training set, its data tag, the
    /// recipe, its settings and scores (`training/train_dino.py`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training: Option<serde_json::Value>,
    /// The channels a network for fluorescence slides reads, and the mean and
    /// standard deviation of each, where 1 is the channel's `white`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluorescence: Option<crate::fluorescence::Fluorescence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spread: Vec<[f64; 2]>,
    /// Folder the card was read from; not stored.
    #[serde(skip)]
    pub dir: PathBuf,
}

fn one() -> f64 {
    1.0
}
fn rays() -> usize {
    32
}
fn half() -> f32 {
    0.5
}
fn nms() -> f32 {
    0.4
}
fn diam() -> f64 {
    30.0
}
fn cell_um() -> f64 {
    12.0
}
fn tenth() -> f64 {
    0.1
}
fn flow() -> f32 {
    0.4
}
fn min_size() -> usize {
    15
}
fn two() -> [usize; 2] {
    [2, 2]
}
fn default_percentiles() -> [f64; 2] {
    [1.0, 99.8]
}
fn default_tile() -> usize {
    512
}
fn default_overlap() -> usize {
    64
}

impl ModelCard {
    /// Read a card file.
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut card: ModelCard =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        card.dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        card.update();
        Ok(card)
    }

    /// A card installed before issue 828 has StarDist's H&E model run at
    /// 0.5 µm per pixel, which finds under half of the nuclei on a clear slide
    /// (docs/analysis.md). It gets the catalogue's settings, unless
    /// somebody has changed either of the two.
    fn update(&mut self) {
        if self.name == "stardist-he"
            && self.pixel_size_um == 0.5
            && (self.prob_threshold - 0.692_478_24).abs() < 1e-6
        {
            self.pixel_size_um = 0.25;
            self.prob_threshold = 0.5;
        }
    }

    /// The weights file.
    pub fn weights_path(&self) -> PathBuf {
        self.dir.join(&self.file)
    }
}

/// Folders searched for models, in order: every entry of `PATINA_MODELS`
/// (separated like `PATH`), then the per-user model folder.
pub fn model_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(v) = std::env::var_os("PATINA_MODELS") {
        dirs.extend(std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()));
    }
    if let Some(d) = user_model_dir() {
        dirs.push(d);
    }
    dirs
}

/// The data folder chosen in the app's settings, if any. Set by the app
/// at start and when the person changes it.
static DATA_DIR: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

/// Use `dir` as the data folder (`None` goes back to the default).
/// `PATINA_DATA_DIR` still wins, so tests and deployments can pin it.
pub fn set_data_dir(dir: Option<PathBuf>) {
    *DATA_DIR.write().unwrap_or_else(|e| e.into_inner()) = dir;
}

/// Where Patina keeps what it downloads (models now; sample data later):
/// `PATINA_DATA_DIR`, else the folder chosen in the settings, else
/// [`default_data_dir`].
pub fn data_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("PATINA_DATA_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    if let Some(d) = DATA_DIR.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(d);
    }
    default_data_dir()
}

/// The platform's usual place: `~/Library/Application Support/Patina` on
/// macOS, `%LOCALAPPDATA%\Patina` on Windows (data that need not roam),
/// `$XDG_DATA_HOME/patina` (or `~/.local/share/patina`) elsewhere.
pub fn default_data_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Application Support/Patina"));
    }
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .map(|a| PathBuf::from(a).join("Patina"));
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".local/share")))
        .map(|d| d.join("patina"))
}

/// The per-user model folder, where downloads go: `models` in [`data_dir`].
pub fn user_model_dir() -> Option<PathBuf> {
    data_dir().map(|d| d.join("models"))
}

/// Every model card in `dirs`. The first card with a name wins; cards
/// that do not parse are skipped with a warning.
pub fn find_models(dirs: &[PathBuf]) -> Vec<ModelCard> {
    let mut out: Vec<ModelCard> = Vec::new();
    for d in dirs {
        let Ok(entries) = std::fs::read_dir(d) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        paths.sort();
        for p in paths {
            match ModelCard::read(&p) {
                Ok(c) if !out.iter().any(|o| o.name == c.name) => out.push(c),
                Ok(_) => {}
                Err(e) => log::warn!("skipping model card {e}"),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 828: the models people have already downloaded are put right too.
    #[test]
    fn an_older_he_card_gets_the_new_settings() {
        let now: serde_json::Value = serde_json::from_str(include_str!("catalogue.json")).unwrap();
        let now = now["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "stardist-he")
            .unwrap()["card"]
            .clone();
        let dir = std::env::temp_dir().join(format!("patina-old-card-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let read = |um: f64, threshold: f64| {
            let mut card = now.clone();
            card["pixel_size_um"] = um.into();
            card["prob_threshold"] = threshold.into();
            let path = dir.join("stardist-he.json");
            std::fs::write(&path, card.to_string()).unwrap();
            let c = ModelCard::read(&path).unwrap();
            (c.pixel_size_um, c.prob_threshold)
        };
        let new = (
            now["pixel_size_um"].as_f64().unwrap(),
            now["prob_threshold"].as_f64().unwrap() as f32,
        );
        assert_eq!(read(0.5, 0.692_478_254_138_208_4), new);
        assert_eq!(read(new.0, f64::from(new.1)), new);
        // Somebody's own choice stays.
        assert_eq!(read(0.5, 0.4), (0.5, 0.4));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reads_cards_and_first_name_wins() {
        let base = std::env::temp_dir().join(format!("patina-models-{}", std::process::id()));
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let card = r#"{"name": "m", "title": "M", "kind": "stardist", "file": "m.onnx",
            "input": "nuclear", "channels_in": 1, "pixel_size_um": 0.5, "n_rays": 32,
            "prob_threshold": 0.5, "nms_threshold": 0.3}"#;
        std::fs::write(a.join("m.json"), card).unwrap();
        std::fs::write(b.join("m.json"), card.replace("\"M\"", "\"Other\"")).unwrap();
        std::fs::write(b.join("bad.json"), "{").unwrap();
        let found = find_models(&[a.clone(), b]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "M");
        assert_eq!(found[0].weights_path(), a.join("m.onnx"));
        assert_eq!(found[0].tile_size, 512);
        assert_eq!(found[0].grid, [2, 2]);
        assert_eq!(found[0].format, WeightsFormat::Onnx);
        assert_eq!(found[0].training, None);
        let trained = card.replacen('{', r#"{"training": {"set": "ts-1"},"#, 1);
        std::fs::write(a.join("m.json"), trained).unwrap();
        let found = find_models(std::slice::from_ref(&a));
        assert_eq!(found[0].training.as_ref().unwrap()["set"], "ts-1");
        std::fs::remove_dir_all(&base).ok();
    }
}
