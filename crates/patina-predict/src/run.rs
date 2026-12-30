//! Learning a study's outcome, and trying what was learned on the test set.
//!
//! A network is taught for each fold on the patients of the others, and
//! scores the patients it has not seen. Those scores bring the networks to one
//! scale and set the cut-off. The
//! test set is opened by itself, scored by all networks together, and
//! every look at it is written down.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use patina_analysis::embed::{self, About};
use patina_stats::seed_of;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::local;
use crate::lock::Locked;
use crate::logistic::{Coding, Fit};
use crate::model::{Attention, Tiles, logistic};
use crate::scale::Scale;
use crate::study::{Patient, Patients, Recipe};
use crate::train::{Learning, teach};

type Result<T> = std::result::Result<T, String>;

const TRAINED: &str = "training.json";
const OPENED: &str = "tests.json";

/// One patient's scores: how likely the outcome is, by each model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub patient: String,
    pub positive: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub hospital: Option<String>,
    /// The fold they were scored in; `None` in the test set.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub fold: Option<usize>,
    /// The attention network, on the scale all folds share.
    pub attention: f64,
    /// A regression on the plain average of all tiles.
    pub average: f64,
    /// A regression on the clinical columns, if the study names any.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub clinical: Option<f64>,
}

/// What training left behind, besides the models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trained {
    pub trained: String,
    /// When the patients' places were locked.
    pub locked: String,
    /// How often this study has been trained, this time included.
    pub times: usize,
    pub encoder: Option<String>,
    /// Numbers per tile.
    pub dim: usize,
    pub learning: Learning,
    pub clinical: Vec<String>,
    pub sensitivity: f64,
    /// Scores from here up count as positive.
    pub cut_off: f64,
    /// What the slowest fold took.
    pub seconds: f64,
    /// Whether the networks were brought to one scale: always, but a record
    /// from before that can't be read.
    pub one_scale: bool,
    /// Every training patient, scored by the models that never saw them.
    pub scores: Vec<Score>,
}

/// One look at the test set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    pub opened: String,
    /// Which training was tried.
    pub times_trained: usize,
    pub cut_off: f64,
    /// Those who were tried.
    pub scores: Vec<Score>,
    /// Known patients who set the cut-off, and so were not. Without any, it
    /// is the training patients'.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub known: Vec<Score>,
}

/// The two baselines of a fold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Baselines {
    average: Fit,
    clinical: Option<(Vec<Coding>, Fit)>,
}

/// What a fold leaves behind once it is done, beside its network. A training
/// that was stopped goes on after the last of these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Fold {
    /// What it was made with. A fold made with anything else is not used.
    locked: String,
    encoder: Option<String>,
    dim: usize,
    learning: Learning,
    clinical: Vec<String>,
    seconds: f64,
    baselines: Baselines,
    /// Its own patients, whom its models have not seen. The network's scores
    /// are as they came, before they are brought to the common scale.
    scores: Vec<Score>,
}

impl Fold {
    fn scale(&self) -> Scale {
        let pairs = self.scores.iter().map(|s| (s.attention, s.positive));
        Scale::of(&pairs.collect::<Vec<_>>())
    }

    /// Its scores on the scale all folds share.
    fn scaled(self) -> Vec<Score> {
        let scale = self.scale();
        let one = |s: Score| Score {
            attention: scale.score(s.attention),
            ..s
        };
        self.scores.into_iter().map(one).collect()
    }
}

/// All slides of a patient, one after another.
fn tiles_of(p: &Patient, dim: usize) -> Result<Tiles> {
    let mut features = Vec::new();
    for (_, file) in &p.slides {
        let more = embed::read(file)?;
        if more.len() % dim != 0 {
            return Err(format!("{}: not {dim} numbers per tile", file.display()));
        }
        features.extend(more);
    }
    match features.is_empty() {
        true => Err(format!("{} has no tiles", p.name)),
        false => Ok(Tiles { dim, features }),
    }
}

/// The plain average of a patient's tiles.
fn average(tiles: &Tiles) -> Vec<f64> {
    let mut sum = vec![0.0; tiles.dim];
    for tile in tiles.features.chunks_exact(tiles.dim) {
        for (s, v) in sum.iter_mut().zip(tile) {
            *s += f64::from(*v);
        }
    }
    let n = tiles.len() as f64;
    sum.iter().map(|s| s / n).collect()
}

fn coded(codings: &[Coding], p: &Patient) -> Vec<f64> {
    let mut out = Vec::new();
    for (coding, value) in codings.iter().zip(&p.clinical) {
        coding.code(value, &mut out);
    }
    out
}

impl Baselines {
    fn learn(from: &[(&Patient, &Vec<f64>)]) -> Result<Self> {
        let y: Vec<bool> = from.iter().map(|(p, _)| p.positive).collect();
        let x: Vec<Vec<f64>> = from.iter().map(|(_, m)| (*m).clone()).collect();
        let columns = from.first().map_or(0, |(p, _)| p.clinical.len());
        let clinical = (columns > 0).then(|| {
            let coding =
                |c: usize| Coding::of(from.iter().map(move |(p, _)| p.clinical[c].as_str()));
            let codings: Vec<Coding> = (0..columns).map(coding).collect();
            let x: Vec<Vec<f64>> = from.iter().map(|(p, _)| coded(&codings, p)).collect();
            Ok::<_, String>((codings, Fit::new(&x, &y)?))
        });
        Ok(Self {
            average: Fit::new(&x, &y)?,
            clinical: clinical.transpose()?,
        })
    }

    fn clinical(&self, p: &Patient) -> Option<f64> {
        let (codings, fit) = self.clinical.as_ref()?;
        Some(fit.predict(&coded(codings, p)))
    }
}

/// The score of a patient whom every network has scored: the mean of their
/// log-odds on the common scale.
fn together(scores: &[(Scale, f64)]) -> f64 {
    let sum: f64 = scores.iter().map(|(scale, s)| scale.odds(*s)).sum();
    logistic(sum / scores.len() as f64)
}

/// The highest score that still finds `share` of the positive patients.
pub(crate) fn cut_off<'a>(scores: impl IntoIterator<Item = &'a Score>, share: f64) -> f64 {
    let positive = scores.into_iter().filter(|s| s.positive);
    let mut found: Vec<f64> = positive.map(|s| s.attention).collect();
    found.sort_by(|a, b| b.total_cmp(a));
    // 0.9 of 10 is 9, whatever the last digit of the product says.
    let need = (share * found.len() as f64 - 1e-9).ceil().max(1.0) as usize;
    found.get(need - 1).copied().unwrap_or(0.5)
}

fn models(folder: &Path, times: usize) -> PathBuf {
    folder.join(format!("models-{times}"))
}

fn now() -> String {
    patina_core::time::now_rfc3339().unwrap_or_default()
}

fn at<E: std::fmt::Display>(path: &Path) -> impl Fn(E) -> String {
    let path = path.display().to_string();
    move |e| format!("{path}: {e}")
}

fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(at(path)(e)),
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(at(path)),
    }
}

/// Write the file whole or not at all.
fn save<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let part = path.with_extension(format!("part-{}", std::process::id()));
    let text = serde_json::to_vec_pretty(value).map_err(at(path))?;
    std::fs::write(&part, text).map_err(at(path))?;
    std::fs::rename(&part, path).map_err(at(path))
}

/// The last training in `folder`.
pub fn trained(folder: &Path) -> Result<Option<Trained>> {
    load(&folder.join(TRAINED))
}

/// Every look at the test set, the first one first.
pub fn opened(folder: &Path) -> Result<Vec<Opened>> {
    Ok(load(&folder.join(OPENED))?.unwrap_or_default())
}

/// Teach the models of a locked study. `again` says that another training
/// may take the place of the last one. `say` hears how far it is.
pub fn train(
    recipe: &Recipe,
    patients: &Patients,
    locked: &Locked,
    made: &About,
    folder: &Path,
    again: bool,
    say: &mut dyn FnMut(String),
) -> Result<Trained> {
    let before = trained(folder)?;
    // Another sensitivity moves only the cut-off, so the models stay. Not once
    // the test set has been opened: the cut-off could be chosen by it.
    let moved = before.as_ref().is_some_and(|t| {
        t.sensitivity != recipe.sensitivity
            && t.learning == recipe.learning
            && t.clinical == recipe.clinical
    });
    let looked = opened(folder)?;
    let keeps = |t: &Trained| moved && !again && looked.iter().all(|l| l.times_trained != t.times);
    let kept = before.as_ref().filter(|t| keeps(t)).map(|t| t.times);
    if let Some(t) = &before
        && !again
        && kept.is_none()
    {
        return Err(format!(
            "this study was trained on {}. To train it anew, add --again: it is counted, and the \
             report says so",
            t.trained
        ));
    }
    let times = kept.unwrap_or(before.map_or(0, |t| t.times) + 1);
    let device = patina_analysis::device::device();
    let keep = models(folder, times);
    std::fs::create_dir_all(&keep).map_err(at(&keep))?;

    let all: Vec<&Patient> = patients.all.iter().filter(|p| !p.test).collect();
    let folds: Vec<usize> = locked.patients.iter().filter_map(|p| p.fold).collect();
    if folds.len() != all.len() {
        return Err("the locked places are not of these patients".into());
    }
    let read = |i: usize| tiles_of(all[i], made.dim);
    let encoder = made.encoder.clone().or_else(|| recipe.encoder.clone());
    let network = |fold: usize| keep.join(format!("fold-{fold}.safetensors"));
    let record = |fold: usize| keep.join(format!("fold-{fold}.json"));
    let mut finished: Vec<Fold> = Vec::new();
    let mut left: Vec<usize> = Vec::new();
    for fold in 1..=recipe.split.folds {
        match load::<Fold>(&record(fold))? {
            Some(f)
                if network(fold).is_file()
                    && f.locked == locked.locked
                    && f.encoder == encoder
                    && f.dim == made.dim
                    && f.learning == recipe.learning
                    && f.clinical == recipe.clinical =>
            {
                say(format!("Fold {fold} was finished before"));
                finished.push(f);
            }
            _ => left.push(fold),
        }
    }
    let mut averages: Vec<Vec<f64>> = Vec::new();
    if !left.is_empty() {
        averages = (0..all.len())
            .map(|i| Ok(average(&read(i)?)))
            .collect::<Result<_>>()?;
        say(format!("Read the slides of {} patients", all.len()));
    }
    let one = |fold: usize, say: &mut dyn FnMut(String)| -> Result<Fold> {
        let start = Instant::now();
        let (mine, others): (Vec<usize>, Vec<usize>) =
            (0..all.len()).partition(|i| folds[*i] == fold);
        let from: Vec<_> = others.iter().map(|i| (all[*i], &averages[*i])).collect();
        let baselines = Baselines::learn(&from)?;
        let from: Vec<_> = others.iter().map(|i| (*i, all[*i].positive)).collect();
        let seed = seed_of(&format!("{}/{fold}", recipe.split.seed));
        let net = teach(
            &from,
            &read,
            &recipe.learning,
            seed,
            &device,
            &mut |round, loss| {
                say(format!(
                    "Fold {fold} of {}, round {round} of {}: loss {loss:.4}",
                    recipe.split.folds, recipe.learning.rounds
                ));
            },
        )?;
        let mut scores = Vec::new();
        for i in mine {
            scores.push(Score {
                patient: all[i].name.clone(),
                positive: all[i].positive,
                hospital: all[i].hospital.clone(),
                fold: Some(fold),
                attention: net.predict(&read(i)?)?.0,
                average: baselines.average.predict(&averages[i]),
                clinical: baselines.clinical(all[i]),
            });
        }
        net.save(&network(fold))?;
        let done = Fold {
            locked: locked.locked.clone(),
            encoder: encoder.clone(),
            dim: made.dim,
            learning: recipe.learning.clone(),
            clinical: recipe.clinical.clone(),
            seconds: start.elapsed().as_secs_f64(),
            baselines,
            scores,
        };
        save(&record(fold), &done)?;
        // As it will be read later: a number can change in its last digit.
        load(&record(fold))?.ok_or_else(|| format!("fold {fold} was not kept"))
    };

    // Much of a step runs on one core, so folds are taught side by side. A
    // GPU takes one at a time.
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let beside = if device.is_cpu() {
        cores + cores / 4
    } else {
        1
    };
    let next = Mutex::new(left.into_iter());
    let (tell, hear) = channel();
    let work = |tell: Sender<String>| {
        let take = || next.lock().unwrap_or_else(PoisonError::into_inner).next();
        let mut mine = Vec::new();
        while let Some(fold) = take() {
            mine.push(one(fold, &mut |said| _ = tell.send(said))?);
        }
        Ok::<_, String>(mine)
    };
    let work = &work;
    let taught = std::thread::scope(|s| {
        let workers: Vec<_> = (0..beside.min(recipe.split.folds))
            .map(|_| tell.clone())
            .map(|tell| s.spawn(move || work(tell)))
            .collect();
        drop(tell);
        hear.into_iter().for_each(say);
        let ends = workers.into_iter().map(|w| w.join());
        ends.map(|end| end.map_err(|_| "a fold could not be taught".to_owned())?)
            .collect::<Result<Vec<_>>>()
    })?;
    finished.extend(taught.into_iter().flatten());
    let seconds = finished.iter().map(|f| f.seconds).fold(0.0, f64::max);
    let mut of: BTreeMap<String, Score> = finished
        .into_iter()
        .flat_map(Fold::scaled)
        .map(|s| (s.patient.clone(), s))
        .collect();
    let scores: Vec<Score> = all.iter().filter_map(|p| of.remove(&p.name)).collect();
    if scores.len() != all.len() {
        return Err("the finished folds do not cover these patients".into());
    }
    let done = Trained {
        trained: now(),
        locked: locked.locked.clone(),
        times,
        encoder,
        dim: made.dim,
        learning: recipe.learning.clone(),
        clinical: recipe.clinical.clone(),
        sensitivity: recipe.sensitivity,
        cut_off: cut_off(&scores, recipe.sensitivity),
        seconds,
        one_scale: true,
        scores,
    };
    save(&folder.join(TRAINED), &done)?;
    Ok(done)
}

/// Try the last training on the test set, and write down that it was opened.
pub fn test(recipe: &Recipe, patients: &Patients, made: &About, folder: &Path) -> Result<Opened> {
    let folds = recipe.split.folds;
    let trained = trained(folder)?.ok_or("this study has not been trained yet")?;
    if patients.all.iter().all(|p| !p.test) {
        return Err("this study has no test set".into());
    }
    if made.dim != trained.dim {
        return Err(format!(
            "the models read {} numbers per tile, and the embeddings have {}",
            trained.dim, made.dim
        ));
    }
    let known = match &recipe.local {
        None => BTreeSet::new(),
        Some(l) => {
            let positive = patients.all.iter().filter(|p| p.test && p.positive);
            let names: Vec<&str> = positive.map(|p| p.name.as_str()).collect();
            local::draw(&names, l.positive, recipe.split.seed)?
        }
    };
    let device = patina_analysis::device::device();
    let from = models(folder, trained.times);
    let mut nets = Vec::new();
    for fold in 1..=folds {
        let baselines = from.join(format!("fold-{fold}.json"));
        let missing = || format!("{} is missing", baselines.display());
        let net = Attention::load(&from.join(format!("fold-{fold}.safetensors")), &device)?;
        let fold = load::<Fold>(&baselines)?.ok_or_else(missing)?;
        nets.push((net, fold.scale(), fold.baselines));
    }
    let mean = |v: Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
    let mut scores = Vec::new();
    for p in patients.all.iter().filter(|p| p.test) {
        let tiles = tiles_of(p, made.dim)?;
        let middle = average(&tiles);
        let attention: Vec<(Scale, f64)> = nets
            .iter()
            .map(|(n, scale, _)| Ok((*scale, n.predict(&tiles)?.0)))
            .collect::<Result<_>>()?;
        let clinical: Option<Vec<f64>> = nets.iter().map(|(_, _, b)| b.clinical(p)).collect();
        scores.push(Score {
            patient: p.name.clone(),
            positive: p.positive,
            hospital: p.hospital.clone(),
            fold: None,
            attention: together(&attention),
            average: mean(
                nets.iter()
                    .map(|(_, _, b)| b.average.predict(&middle))
                    .collect(),
            ),
            clinical: clinical.map(mean),
        });
    }
    let (known, scores): (Vec<_>, Vec<_>) =
        (scores.into_iter()).partition(|s: &Score| known.contains(s.patient.as_str()));
    let own = local::cut_off(known.iter().map(|s| s.attention), recipe.sensitivity);
    let look = Opened {
        opened: now(),
        times_trained: trained.times,
        cut_off: own.unwrap_or(trained.cut_off),
        scores,
        known,
    };
    let mut all = opened(folder)?;
    all.push(look.clone());
    save(&folder.join(OPENED), &all)?;
    Ok(look)
}

#[cfg(test)]
mod tests {
    use patina_stats::Rng;

    use super::*;
    use crate::model::share;

    /// Five networks that see the same signs, each through its own noise and
    /// each sure of itself in its own way.
    #[test]
    fn a_cut_off_holds_on_new_patients_though_each_fold_has_its_own_scale() {
        let sure = [
            (1.0, -3.0),
            (4.0, -8.0),
            (2.0, 0.0),
            (6.0, -5.0),
            (3.0, -12.0),
        ];
        let mut rng = Rng::new(3);
        let mut bell = move || (0..12).map(|_| share(&mut rng)).sum::<f64>() - 6.0;
        let mut seen = move |positive: bool| {
            let sign = if positive { 1.5 } else { -1.5 } + bell();
            sure.map(|(by, add)| logistic(by * (sign + 0.5 * bell()) + add))
        };
        let score = |attention, positive| Score {
            patient: String::new(),
            positive,
            hospital: None,
            fold: None,
            attention,
            average: 0.0,
            clinical: None,
        };
        let mut raw: Vec<Vec<Score>> = Vec::new();
        for fold in 0..5 {
            let one = |i| score(seen(i % 4 == 0)[fold], i % 4 == 0);
            raw.push((0..100).map(one).collect());
        }
        let new: Vec<_> = (0..1000).map(|i| (seen(i % 4 == 0), i % 4 == 0)).collect();
        let shares = |scores: &[Score], cut: f64| {
            [true, false].map(|positive| {
                let mine = scores.iter().filter(|s| s.positive == positive);
                let right = |s: &&Score| (s.attention >= cut) == positive;
                mine.clone().filter(right).count() as f64 / mine.count() as f64
            })
        };

        let scales: Vec<Scale> = raw
            .iter()
            .map(|f| {
                Scale::of(
                    &f.iter()
                        .map(|s| (s.attention, s.positive))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let scaled: Vec<Score> = (raw.iter().zip(&scales))
            .flat_map(|(f, scale)| {
                f.iter()
                    .map(|s| score(scale.score(s.attention), s.positive))
            })
            .collect();
        let cut = cut_off(&scaled, 0.9);
        let held: Vec<Score> = (new.iter())
            .map(|(s, y)| {
                let all: Vec<_> = scales.iter().copied().zip(*s).collect();
                score(together(&all), *y)
            })
            .collect();
        let (before, after) = (shares(&scaled, cut), shares(&held, cut));
        assert!(before[1] > 0.85, "{before:?}");
        assert!(after[0] > 0.85 && after[1] > 0.85, "{after:?}");

        // Without a common scale, the same patients were called wrongly.
        let raw = raw.concat();
        let cut = cut_off(&raw, 0.9);
        let mean = |s: &[f64; 5]| s.iter().sum::<f64>() / 5.0;
        let as_it_was: Vec<Score> = new.iter().map(|(s, y)| score(mean(s), *y)).collect();
        let was = shares(&as_it_was, cut);
        assert!(was[1] < 0.5, "{was:?}");
    }

    #[test]
    fn the_cut_off_finds_the_share_asked_for() {
        let score = |attention: f64, positive| Score {
            patient: String::new(),
            positive,
            hospital: None,
            fold: None,
            attention,
            average: 0.0,
            clinical: None,
        };
        let mut all: Vec<Score> = (1..=10).map(|i| score(f64::from(i) / 10.0, true)).collect();
        all.push(score(0.95, false));
        assert_eq!(cut_off(&all, 0.9), 0.2);
        assert_eq!(cut_off(&all, 1.0), 0.1);
        assert_eq!(cut_off(&all, 0.05), 1.0);
    }
}
