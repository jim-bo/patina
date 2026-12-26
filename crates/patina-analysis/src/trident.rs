//! The output folder of [Trident](https://github.com/mahmoodlab/TRIDENT)
//! (the `--job_dir` of a run): which slides are in it, the tissue outlines,
//! where the patches lie, and the settings that made them.
//!
//! Written against files that an unmodified Trident 0.3.2 made. Older
//! versions kept no record of their runs; what is not recorded is `None`.
//!
//! ```text
//! contours_geojson/SLIDE.geojson            tissue outlines, level-0 pixels
//! PATCHES/patches/SLIDE_patches.h5          top-left corners of the patches
//! PATCHES/features_ENCODER/SLIDE.h5         the same, with a row of numbers each
//! wsi_states/SLIDE__*.json, runs/*.json     what was run, when, how
//! ```

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use hdf5_reader::Hdf5File;
use patina_core::annotation::{Annotation, Shape};
use patina_core::geojson;
use patina_core::time::parse_time;
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, String>;

const OUTLINES: &str = "contours_geojson";
/// What the outlines were before Patina first changed them.
const KEPT: &str = "geojson.before-patina";
/// Where a file that Patina wrote says when. File times don't last: a copied
/// folder has new ones.
const SAVED: &str = "saved_by_patina";

/// A folder that Trident wrote.
#[derive(Debug, Clone)]
pub struct Folder {
    root: PathBuf,
    /// What Trident says of each slide, by name.
    states: BTreeMap<String, Value>,
    runs: Vec<Value>,
    pub slides: Vec<Slide>,
}

/// One slide of a [`Folder`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Slide {
    /// The slide's file name without its extension.
    pub name: String,
    /// Where the slide was when Trident read it.
    pub path: Option<PathBuf>,
    pub outlined: bool,
    /// The folders that hold patches of it, such as `20x_224px_0px_overlap`.
    pub patches: Vec<String>,
}

/// Where a slide's patches lie.
#[derive(Debug, Clone, PartialEq)]
pub struct Patches {
    /// Top-left corners, level-0 pixels.
    pub corners: Vec<[i64; 2]>,
    /// Side of a patch: pixels as the encoder is given it, and at level 0.
    pub size: f64,
    pub size_level0: f64,
    pub overlap: f64,
    pub magnification: f64,
    /// The size of the slide they were made for.
    pub slide_size: Option<[u64; 2]>,
    /// The encoders whose numbers are there for these patches.
    pub encoders: Vec<String>,
    /// The outlines were changed after these patches were made.
    pub outdated: bool,
}

/// The settings of the run that did something, as far as Trident kept them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Settings {
    pub version: Option<String>,
    /// When it was done, as Trident wrote it.
    pub when: Option<String>,
    /// The run's arguments, by Trident's own names.
    pub args: Option<Value>,
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The files in `dir`, in order; none if it is not there.
fn files(dir: &Path) -> Vec<PathBuf> {
    let list = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut v: Vec<PathBuf> = list.map(|f| f.path()).collect();
    v.sort();
    v
}

fn name_of(p: &Path) -> &str {
    p.file_name().and_then(|n| n.to_str()).unwrap_or("")
}

/// The name Trident gives the slide at `path`, a file or an address.
pub fn slide_name(path: &str) -> &str {
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

impl Folder {
    /// Read what is in the folder at `root`.
    pub fn open(root: &Path) -> Result<Self> {
        let mut slides: BTreeMap<String, Slide> = BTreeMap::new();
        fn slide<'a>(all: &'a mut BTreeMap<String, Slide>, name: &str) -> &'a mut Slide {
            all.entry(name.to_owned()).or_insert_with(|| Slide {
                name: name.to_owned(),
                ..Slide::default()
            })
        }
        let mut states = BTreeMap::new();
        for state in files(&root.join("wsi_states"))
            .iter()
            .filter_map(|p| read_json(p))
        {
            let Some(name) = state["slide"]["name"].as_str().map(str::to_owned) else {
                continue;
            };
            slide(&mut slides, &name).path = state["slide"]["abs_path"].as_str().map(Into::into);
            states.insert(name, state);
        }
        for f in files(&root.join(OUTLINES)) {
            if let Some(name) = name_of(&f).strip_suffix(".geojson") {
                slide(&mut slides, name).outlined = true;
            }
        }
        for dir in files(root) {
            for f in files(&dir.join("patches")) {
                if let Some(name) = name_of(&f).strip_suffix("_patches.h5") {
                    let of = &mut slide(&mut slides, name).patches;
                    of.push(name_of(&dir).to_owned());
                }
            }
        }
        if slides.is_empty() {
            return Err(format!(
                "{} is not a Trident output folder: choose the one given to Trident as --job_dir, \
                 which has {OUTLINES} in it",
                root.display()
            ));
        }
        let runs = files(&root.join("runs"));
        Ok(Self {
            root: root.to_owned(),
            states,
            runs: runs.iter().filter_map(|p| read_json(p)).collect(),
            slides: slides.into_values().collect(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn slide(&self, name: &str) -> Option<&Slide> {
        self.slides.iter().find(|s| s.name == name)
    }

    fn outlines_file(&self, slide: &str) -> PathBuf {
        self.root.join(OUTLINES).join(format!("{slide}.geojson"))
    }

    fn patches_file(&self, slide: &str, patches: &str) -> PathBuf {
        let dir = self.root.join(patches).join("patches");
        dir.join(format!("{slide}_patches.h5"))
    }

    /// The tissue outlines, in level-0 pixels.
    pub fn outlines(&self, slide: &str) -> Result<Vec<Shape>> {
        let path = self.outlines_file(slide);
        let e = |e: String| format!("{}: {e}", path.display());
        let text = std::fs::read(&path).map_err(|x| e(x.to_string()))?;
        let v: Value = serde_json::from_slice(&text).map_err(|x| e(x.to_string()))?;
        // A slide without tissue has a file without features.
        let (found, _) = geojson::parse(&v).map_err(e)?;
        Ok(found.into_iter().map(|a| a.shape).collect())
    }

    /// Write `tissue` as the slide's outlines, which Trident then takes for
    /// its next patches. The first time, what Trident found itself is kept
    /// beside them. Returns the file, and the patches made from the outlines
    /// that were there before.
    pub fn save_outlines(
        &mut self,
        slide: &str,
        tissue: &[&Annotation],
    ) -> Result<(PathBuf, Vec<String>)> {
        let path = self.outlines_file(slide);
        let known = self.slides.iter_mut().find(|s| s.name == slide);
        let known = known.ok_or_else(|| format!("Trident has not read {slide}"))?;
        let mut features = Vec::new();
        for area in tissue.iter().filter_map(|a| a.shape.to_multi_polygon()) {
            for p in area {
                // One polygon each, as Trident's own are.
                let geometry = geojson::geometry(&Shape::Area(p.into()));
                features.push(json!({
                    "type": "Feature",
                    "properties": { "tissue_id": features.len() },
                    "geometry": geometry,
                }));
            }
        }
        if features.is_empty() {
            return Err("there is no tissue outline on the slide to save".into());
        }
        // GeoJSON means degrees; Trident says this so that its numbers are
        // read as they are.
        let crs = json!({
            "type": "name", "properties": { "name": "urn:ogc:def:crs:EPSG::3857" },
        });
        let whole = json!({
            "type": "FeatureCollection", "name": slide, "crs": crs,
            SAVED: patina_core::time::now_rfc3339(), "features": features,
        });
        let write = || -> io::Result<()> {
            std::fs::create_dir_all(self.root.join(OUTLINES))?;
            let kept = path.with_file_name(format!("{slide}.{KEPT}"));
            if path.exists() && !kept.exists() {
                std::fs::copy(&path, &kept)?;
            }
            let part = path.with_file_name(format!("{slide}.part-{}", std::process::id()));
            std::fs::write(&part, whole.to_string())?;
            std::fs::rename(&part, &path)
        };
        write().map_err(|e| format!("{}: {e}", path.display()))?;
        known.outlined = true;
        Ok((path, known.patches.clone()))
    }

    /// Where the slide's patches lie, of one of its [`Slide::patches`].
    pub fn patches(&self, slide: &str, patches: &str) -> Result<Patches> {
        let path = self.patches_file(slide, patches);
        let bad = |what: &str| format!("{}: {what}", path.display());
        let e = |e: hdf5_reader::error::Error| bad(&e.to_string());
        let file = Hdf5File::open(&path).map_err(e)?;
        let coords = file.dataset("coords").map_err(e)?;
        let number = |name: &str| {
            let a = coords.attribute(name).ok()?;
            a.read_as_f64().ok()
        };
        let need = |name: &str| number(name).ok_or_else(|| bad(&format!("{name} is missing")));
        let (size, magnification) = (need("patch_size")?, need("target_magnification")?);
        let size_level0 = match number("patch_size_level0") {
            Some(s) => s,
            None => (size * need("level0_magnification")? / magnification).floor(),
        };
        if !(size_level0 >= 1.0 && size_level0.is_finite()) {
            return Err(bad("the patches have no size"));
        }
        let corners = match coords.shape() {
            [0, ..] => Vec::new(),
            [_, 2] => {
                let read = coords.read_array::<i64>().map_err(e)?;
                let flat: Vec<i64> = read.iter().copied().collect();
                flat.as_chunks::<2>().0.to_vec()
            }
            other => return Err(bad(&format!("coords of shape {other:?}"))),
        };
        let side = |name| number(name).map(|v| v as u64);
        let mut encoders: Vec<String> = files(&self.root.join(patches))
            .iter()
            .filter(|d| {
                ["h5", "pt"]
                    .iter()
                    .any(|x| d.join(format!("{slide}.{x}")).exists())
            })
            .filter_map(|d| name_of(d).strip_prefix("features_").map(str::to_owned))
            .collect();
        encoders.sort();
        Ok(Patches {
            corners,
            size,
            size_level0,
            overlap: number("overlap").unwrap_or(0.0),
            magnification,
            slide_size: side("level0_width")
                .zip(side("level0_height"))
                .map(Into::into),
            encoders,
            outdated: self.outdated(slide, patches),
        })
    }

    /// Whether Patina saved outlines after these patches were made.
    fn outdated(&self, slide: &str, patches: &str) -> bool {
        let saved = read_json(&self.outlines_file(slide));
        let saved = saved.and_then(|v| parse_time(v[SAVED].as_str()?));
        let made = || {
            let recorded = self.finished(slide, &format!("coords:{patches}"));
            recorded.and_then(parse_time).or_else(|| {
                let file = std::fs::metadata(self.patches_file(slide, patches)).ok()?;
                let since = file.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
                i64::try_from(since.as_secs()).ok()
            })
        };
        saved.is_some_and(|saved| made().is_some_and(|made| made < saved))
    }

    /// When Trident last finished `task` for the slide, as it wrote it.
    fn finished(&self, slide: &str, task: &str) -> Option<&str> {
        let of = self.states.get(slide)?["tasks"][task]["attempts"].as_array()?;
        let last = of.iter().rev().find(|a| a["result"] == "completed")?;
        last["finished_at"].as_str()
    }

    /// How the slide's tissue was found.
    pub fn outline_settings(&self, slide: &str) -> Settings {
        self.settings(slide, "segmentation", "seg")
    }

    /// How its patches were cut.
    pub fn patch_settings(&self, slide: &str, patches: &str) -> Settings {
        self.settings(slide, &format!("coords:{patches}"), "coords")
    }

    /// The run that did `task` for the slide. A run's arguments name every
    /// setting, used or not, and a slide that is done already is skipped, so
    /// only the run in which the slide's last finished attempt falls tells.
    fn settings(&self, slide: &str, task: &str, kind: &str) -> Settings {
        let Some(done) = self.finished(slide, task) else {
            return Settings::default();
        };
        // All times are UTC and written alike, so they sort as text.
        let during = |r: &&Value| {
            let started = r["started_at"].as_str().is_some_and(|t| t <= done);
            let not_over = r["finished_at"].as_str().is_none_or(|t| done <= t);
            let does = r["args"]["task"]
                .as_str()
                .is_some_and(|t| t == kind || t == "all");
            started && not_over && does
        };
        let mut fits = self.runs.iter().filter(during);
        // Two at once: which of them did it is not known.
        let run = fits.next().filter(|_| fits.next().is_none());
        Settings {
            version: run
                .and_then(|r| r["trident_version"].as_str())
                .map(Into::into),
            when: Some(done.to_owned()),
            args: run.map(|r| r["args"].clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Trident 0.3.2 wrote for a made-up slide, a disc of 700 pixels
    /// radius in a square of 2048: tissue by Otsu, then patches twice, then
    /// features of the first patches. A copy, because tests write to it.
    fn folder() -> (tempfile::TempDir, Folder) {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/trident-0.3.2");
        let to = tempfile::tempdir().unwrap();
        fn copy(from: &Path, to: &Path) {
            std::fs::create_dir_all(to).unwrap();
            for f in files(from) {
                let at = to.join(name_of(&f));
                if f.is_dir() {
                    copy(&f, &at);
                } else {
                    std::fs::copy(&f, &at).unwrap();
                }
            }
        }
        copy(&from, to.path());
        let f = Folder::open(to.path()).unwrap();
        (to, f)
    }

    const FINE: &str = "20x_256px_0px_overlap";
    const COARSE: &str = "10x_256px_64px_overlap";

    fn tissue(shape: Shape) -> Annotation {
        Annotation::new("a".into(), shape)
    }

    #[test]
    fn reads_what_trident_wrote() {
        let (_dir, f) = folder();
        assert_eq!(f.slides.len(), 1);
        let s = f.slide("disc").unwrap();
        assert!(s.outlined);
        assert_eq!(s.patches, [COARSE, FINE]);
        assert!(s.path.as_ref().unwrap().ends_with("fix/disc.svs"));

        let outlines = f.outlines("disc").unwrap();
        let area: f64 = outlines.iter().map(Shape::area).sum();
        let disc = std::f64::consts::PI * 700.0 * 700.0;
        // Trident's outline runs about 11 pixels outside the disc.
        assert!((area / disc - 1.0).abs() < 0.04, "{area} of {disc}");

        let p = f.patches("disc", FINE).unwrap();
        assert_eq!(p.corners.len(), 32);
        assert_eq!((p.size, p.size_level0, p.overlap), (256.0, 256.0, 0.0));
        assert_eq!(p.magnification, 20.0);
        assert_eq!(p.slide_size, Some([2048, 2048]));
        assert_eq!(p.encoders, ["kaiko-vits16"]);
        assert!(!p.outdated);
        let p = f.patches("disc", COARSE).unwrap();
        assert_eq!((p.corners.len(), p.overlap), (9, 64.0));
        assert_eq!((p.size_level0, p.magnification), (512.0, 10.0));
        assert!(p.encoders.is_empty());
        assert!(f.patches("disc", "5x_256px_0px_overlap").is_err());
    }

    /// Every run's arguments name a segmenter, also the runs that did not
    /// segment: theirs says "hest" here.
    #[test]
    fn settings_are_those_of_the_run_that_did_it() {
        let (dir, f) = folder();
        let s = f.outline_settings("disc");
        assert_eq!(s.version.as_deref(), Some("0.3.2"));
        let args = s.args.unwrap();
        assert_eq!(args["segmenter"], "otsu");
        assert_eq!(args["seg_conf_thresh"], 0.4);
        let min = |p| f.patch_settings("disc", p).args.unwrap()["min_tissue_proportion"].clone();
        assert_eq!((min(FINE), min(COARSE)), (json!(0.0), json!(0.5)));

        // Older versions of Trident kept no record.
        std::fs::remove_dir_all(dir.path().join("runs")).unwrap();
        std::fs::remove_dir_all(dir.path().join("wsi_states")).unwrap();
        let f = Folder::open(dir.path()).unwrap();
        assert_eq!(f.outline_settings("disc"), Settings::default());
        assert_eq!(f.slide("disc").unwrap().patches.len(), 2);
        assert_eq!(f.patches("disc", FINE).unwrap().corners.len(), 32);
    }

    #[test]
    fn corrected_outlines_are_saved_and_the_first_kept() {
        let (dir, mut f) = folder();
        let kept = dir
            .path()
            .join("contours_geojson/disc.geojson.before-patina");
        let was = std::fs::read(dir.path().join("contours_geojson/disc.geojson")).unwrap();
        assert!(f.save_outlines("disc", &[]).is_err());
        assert!(!kept.exists());

        let square = |x, w| {
            tissue(Shape::Rectangle {
                x,
                y: 10.0,
                w,
                h: 50.0,
            })
        };
        let (a, b) = (square(0.0, 50.0), square(100.0, 40.0));
        let (path, old) = f.save_outlines("disc", &[&a, &b]).unwrap();
        assert_eq!(old, [COARSE, FINE]);
        let v = read_json(&path).unwrap();
        assert_eq!(v["features"][1]["properties"]["tissue_id"], 1);
        assert_eq!(v["features"][1]["geometry"]["type"], "Polygon");
        let area: f64 = f.outlines("disc").unwrap().iter().map(Shape::area).sum();
        assert_eq!(area, 4500.0);
        assert!(f.patches("disc", FINE).unwrap().outdated);

        // The second save keeps Trident's own outlines, not the first save's.
        f.save_outlines("disc", &[&a]).unwrap();
        assert_eq!(std::fs::read(&kept).unwrap(), was);
        assert_eq!(files(&dir.path().join("contours_geojson")).len(), 2);
        assert!(f.save_outlines("other", &[&a]).is_err());
    }

    #[test]
    fn another_folder_is_refused_with_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let e = Folder::open(dir.path()).unwrap_err();
        assert!(e.contains("--job_dir"), "{e}");
    }

    #[test]
    fn slides_have_the_names_trident_gives_them() {
        assert_eq!(slide_name("/a/b.c/TCGA-1.X.svs"), "TCGA-1.X");
        assert_eq!(slide_name("https://x.org/a/s.ome.tiff?v=1"), "s.ome");
        assert_eq!(slide_name(r"C:\slides\s.ndpi"), "s");
    }
}
