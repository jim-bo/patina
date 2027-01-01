//! Slurm clusters this computer reaches over SSH, for the desktop app: jobs
//! run as the person, with no server and nothing to set up by whoever runs
//! the cluster.
//!
//! The cluster is never asked to reach back. For each run the app makes a
//! folder on the cluster ([`folder`] says what is in it), puts in what the
//! cluster needs and submits one batch job that does the work and leaves the
//! results there. The app looks every few seconds, brings each result home as
//! it appears, and removes the folder at the end. So a job goes on when the
//! network does not, and the results are brought when it is back ([`runs`]).
//!
//! A slide is read where the cluster has it if it is in a folder both see
//! ([`FolderMap`]) or at a public address; otherwise a copy is sent and
//! removed with the run. Either way only data the cluster is said to be
//! allowed ([`Cluster::allows`]) goes there.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use patina_core::project::Slide;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::governance::{Class, Tag};
use crate::slurm::quote;

pub mod folder;
pub mod runs;
pub mod ssh;

use ssh::{Key, Login, Trouble};

/// A folder of this computer and the same one as the cluster sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderMap {
    pub here: String,
    pub there: String,
}

/// A cluster, as `clusters.json` keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cluster {
    pub name: String,
    /// The login node, as one types it after `ssh`.
    pub host: String,
    /// The private key to use; the person's own SSH setup when left out.
    pub key: Option<PathBuf>,
    /// Its passphrase is in the keychain.
    pub passphrase: bool,
    /// Where Patina works on the cluster; the compute nodes see it too.
    pub folder: String,
    /// The `patina-server` there.
    pub program: String,
    /// The folder with models there.
    pub models: String,
    /// What runs the program, such as `apptainer exec --nv patina.sif`.
    pub wrap: String,
    /// More `sbatch` options.
    pub sbatch: String,
    /// Where networks run: `cpu` or `cuda`.
    pub device: String,
    /// The strictest data that may go there.
    pub allows: Tag,
    pub folders: Vec<FolderMap>,
    /// What the program there said of itself when last tested.
    pub about: Value,
}

impl Default for Cluster {
    fn default() -> Self {
        Self {
            name: String::new(),
            host: String::new(),
            key: None,
            passphrase: false,
            folder: "~/patina".into(),
            program: "~/patina/patina-server".into(),
            models: "~/patina/models".into(),
            wrap: String::new(),
            sbatch: String::new(),
            device: "cpu".into(),
            allows: Tag {
                class: Class::Public,
                sensitive: false,
            },
            folders: Vec::new(),
            about: Value::Null,
        }
    }
}

/// `sbatch` options that Patina sets itself, or that would make one job many.
const TAKEN: [&str; 14] = [
    "--wrap",
    "--output",
    "-o",
    "--error",
    "-e",
    "--job-name",
    "-J",
    "--chdir",
    "-D",
    "--parsable",
    "--array",
    "-a",
    "--test-only",
    "--wait",
];

/// How a slide gets to the cluster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// The cluster opens this address or path itself.
    There(String),
    /// A copy of this file is sent.
    Copy { file: PathBuf, bytes: u64 },
}

/// A path on the cluster, for a script: quoted, with `~/` still meaning home.
fn there(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{}", quote(rest)),
        None => quote(path),
    }
}

impl Cluster {
    /// What is wrong with the settings.
    pub fn check(&self) -> Result<(), String> {
        let plain = |what: &str, s: &str| {
            if s.chars().any(char::is_control) {
                return Err(format!("{what}: one line, please"));
            }
            Ok(())
        };
        if self.name.trim().is_empty() || self.name.chars().count() > 60 {
            return Err("give the cluster a name (up to 60 letters)".into());
        }
        plain("name", &self.name)?;
        Login::check_host(&self.host)?;
        let rooted = |s: &str| s.starts_with('/') || s.starts_with("~/");
        let clean = |s: &str| !s.split('/').any(|p| p == "..");
        if !rooted(&self.folder)
            || !clean(&self.folder)
            || self.folder.trim_matches(['/', '~']).is_empty()
        {
            return Err("the folder on the cluster starts with / or ~/, such as ~/patina".into());
        }
        if !self.models.is_empty() && !rooted(&self.models) {
            return Err("the models folder on the cluster starts with / or ~/".into());
        }
        if self.program.is_empty() || self.program.starts_with('-') {
            return Err("say where patina-server is on the cluster".into());
        }
        for (what, s) in [
            ("folder", &self.folder),
            ("models", &self.models),
            ("program", &self.program),
            ("container command", &self.wrap),
            ("sbatch options", &self.sbatch),
        ] {
            plain(what, s)?;
        }
        for word in self.sbatch.split_whitespace() {
            let name = word.split('=').next().unwrap_or(word);
            if TAKEN.contains(&name) {
                return Err(format!("sbatch options: Patina sets {name} itself"));
            }
        }
        patina_analysis::device::parse(if self.device.is_empty() {
            "cpu"
        } else {
            &self.device
        })?;
        for f in &self.folders {
            plain("shared folder", &f.there)?;
            if !Path::new(&f.here).is_absolute() || !f.there.starts_with('/') {
                return Err("shared folders: whole paths on both sides, such as \
                     /Volumes/slides and /data/slides"
                    .into());
            }
        }
        Ok(())
    }

    /// How to reach it. `askpass` is the program that hands out passphrases.
    pub fn login(&self, askpass: Option<&Path>) -> Login {
        Login {
            host: self.host.clone(),
            key: self.key.clone().map(|file| Key {
                askpass: askpass
                    .filter(|_| self.passphrase)
                    .map(|p| (p.to_owned(), key_name(&file))),
                file,
            }),
        }
    }

    /// How `slide` gets there, or why it may not or cannot.
    pub fn way(&self, slide: &Slide) -> Result<Way, String> {
        let tag = Tag::of(slide);
        if !tag.within(self.allows) {
            return Err(format!(
                "its data counts as {tag}, and {} is set up for {} data",
                self.name, self.allows
            ));
        }
        let uri = &slide.uri;
        let path = if patina_slide::locations::is_location_url(uri) {
            match patina_slide::locations::resolve(uri).map_err(|e| e.to_string())? {
                patina_slide::locations::Resolved::File(p) => p,
                _ => {
                    return Err(format!(
                        "{} cannot reach the storage it is in; add a shared folder that has it",
                        self.name
                    ));
                }
            }
        } else if uri.starts_with("patina:")
            || (patina_slide::is_stream_url(uri) && !patina_slide::is_aspera_url(uri))
        {
            return Ok(Way::There(uri.clone()));
        } else {
            PathBuf::from(uri)
        };
        for f in &self.folders {
            if let Ok(rest) = path.strip_prefix(&f.here) {
                let rest = rest.to_string_lossy().replace('\\', "/");
                return Ok(Way::There(format!(
                    "{}/{rest}",
                    f.there.trim_end_matches('/')
                )));
            }
        }
        let file = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !file.is_file() || !one_file(&path) {
            return Err(format!(
                "its format is more than one file, which Patina does not send; \
                 add a folder that this computer and {} share",
                self.name
            ));
        }
        Ok(Way::Copy {
            file: path,
            bytes: file.len(),
        })
    }

    /// The program with what runs it, for a script.
    fn command(&self) -> String {
        format!("{} {}", self.wrap, there(&self.program))
            .trim()
            .to_owned()
    }

    fn sbatch_args(&self) -> String {
        let args: Vec<String> = self.sbatch.split_whitespace().map(quote).collect();
        args.join(" ")
    }

    fn base(&self) -> String {
        there(self.folder.trim_end_matches('/'))
    }

    /// Try everything a run needs, without running one.
    pub fn test(&self, askpass: Option<&Path>, stop: &AtomicBool) -> Result<Report, Trouble> {
        let about = format!(
            "{} worker about{}",
            self.command(),
            if self.models.is_empty() {
                String::new()
            } else {
                format!(" --models {}", there(&self.models))
            }
        );
        let script = format!(
            r#"umask 077
part() {{ printf '\n==%s\n' "$1"; }}
part sbatch; command -v sbatch && command -v squeue && command -v scancel && echo yes
part folder; mkdir -p {base}/runs 2>&1 && cd {base}/runs 2>&1 && : > .test 2>&1 && rm .test && echo yes
part submit; sbatch --test-only {args} --wrap=true 2>&1 && echo yes
part about; {about} 2>&1
part end"#,
            base = self.base(),
            args = self.sbatch_args(),
        );
        let ran = self.login(askpass).run(&script, stop)?;
        Ok(self.report(&ran.text()))
    }

    fn report(&self, said: &str) -> Report {
        let part = |name: &str| {
            let from = said.split(&format!("\n=={name}\n")).nth(1)?;
            Some(from.split("\n==").next().unwrap_or(from).trim())
        };
        // Its last word, after what it printed on the way.
        let yes = |name: &str| match part(name) {
            Some(t) if t.lines().last() == Some("yes") => Ok(()),
            Some(t) if !t.is_empty() => Err(t.lines().last().unwrap_or(t).to_owned()),
            _ => Err(String::new()),
        };
        let mut lines = vec![(format!("Signed in to {}", self.host), true)];
        let mut say = |good: bool, text: String| lines.push((text, good));
        match yes("sbatch") {
            Ok(()) => say(true, "Slurm is there".into()),
            Err(_) => say(
                false,
                "sbatch, squeue or scancel is missing. Is this a login node that submits jobs?"
                    .into(),
            ),
        }
        match yes("folder") {
            Ok(()) => say(true, format!("Can write to {}", self.folder)),
            Err(e) => say(false, format!("Cannot write to {}: {e}", self.folder)),
        }
        match yes("submit") {
            Ok(()) => say(true, "Slurm would take a job with these options".into()),
            Err(e) => say(false, format!("Slurm would refuse the job: {e}")),
        }
        let told = part("about").unwrap_or_default();
        let json = told.lines().rev().find(|l| l.starts_with('{'));
        let about: Value = json
            .and_then(|l| serde_json::from_str(l).ok())
            .unwrap_or(Value::Null);
        let version = about["version"].as_str().unwrap_or("?").to_owned();
        if about["format"] == folder::FORMAT {
            let many = |k: &str, what: &str| match about[k].as_array().map_or(0, Vec::len) {
                1 => format!("1 {what}"),
                n => format!("{n} {what}s"),
            };
            say(
                true,
                format!(
                    "Patina {version} is there, with {} and {}",
                    many("detectors", "cell detector"),
                    many("encoders", "encoder")
                ),
            );
            if self.device.starts_with("cuda") && about["cuda"] != true {
                say(
                    false,
                    "Networks are set to run on a GPU, and the patina-server there is built \
                     without that"
                        .into(),
                );
            }
        } else if about["format"].is_number() {
            say(
                false,
                format!(
                    "Patina {version} is there, and this is {}: use the same version on both",
                    env!("CARGO_PKG_VERSION")
                ),
            );
        } else {
            let last = told.lines().last().unwrap_or("it said nothing").trim();
            say(
                false,
                format!("{} did not run (or is too old): {last}", self.program),
            );
        }
        Report {
            good: lines.iter().all(|l| l.1),
            lines,
            about,
        }
    }
}

/// What a test found.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub good: bool,
    /// Each thing tried, and whether it went well.
    pub lines: Vec<(String, bool)>,
    /// What the program there can run; null if it did not answer.
    pub about: Value,
}

/// Whether a slide of this name is all in one file.
fn one_file(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str());
    let ext = ext.unwrap_or_default().to_ascii_lowercase();
    [
        "svs", "tif", "tiff", "btf", "ndpi", "scn", "bif", "qptiff", "svslide", "isyntax", "czi",
    ]
    .contains(&ext.as_str())
}

/// The clusters set up on this computer.
pub fn load(config: &Path) -> Vec<Cluster> {
    let file = config.join("clusters.json");
    match std::fs::read(&file) {
        Ok(text) => serde_json::from_slice(&text).unwrap_or_else(|e| {
            log::warn!("{}: {e}", file.display());
            Vec::new()
        }),
        Err(_) => Vec::new(),
    }
}

pub fn save(config: &Path, clusters: &[Cluster]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(clusters).map_err(|e| e.to_string())?;
    replace(&config.join("clusters.json"), &text)
}

/// Replace a private file as a whole.
fn replace(file: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let part = file.with_extension("part");
    crate::launcher::write_private(&part, bytes)?;
    std::fs::rename(&part, file).map_err(|e| format!("{}: {e}", file.display()))
}

/// What the passphrase of the key in `file` is asked for by.
pub fn key_name(file: &Path) -> String {
    let name = file.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Where a new key pair for Patina and the cluster `name` only goes, in the
/// app's settings folder. [`ssh::make_key`] makes it.
pub fn new_key(config: &Path, name: &str) -> Result<PathBuf, String> {
    let dir = config.join("ssh");
    patina_slide::near::private_dir(&dir, true).map_err(|e| format!("{}: {e}", dir.display()))?;
    let plain = |c: char| {
        if c.is_ascii_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            '-'
        }
    };
    let slug: String = name.trim().chars().map(plain).take(40).collect();
    Ok(dir.join(format!("{slug}-{}", ssh::random(3))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cluster() -> Cluster {
        Cluster {
            name: "Test".into(),
            host: "cluster".into(),
            ..Cluster::default()
        }
    }

    fn slide(uri: &str) -> Slide {
        Slide {
            uri: uri.into(),
            ..Slide::default()
        }
    }

    #[test]
    fn settings_that_cannot_work_are_refused() {
        cluster().check().unwrap();
        type Change = fn(&mut Cluster);
        let bad: [Change; 9] = [
            |c| c.name = " ".into(),
            |c| c.host = "-oProxyCommand=x".into(),
            |c| c.folder = "/".into(),
            |c| c.folder = "patina".into(),
            |c| c.folder = "~/../other".into(),
            |c| c.sbatch = "--array=1-9".into(),
            |c| c.sbatch = "-p gpu\n--x".into(),
            |c| c.device = "warp".into(),
            |c| {
                c.folders = vec![FolderMap {
                    here: "slides".into(),
                    there: "/data".into(),
                }];
            },
        ];
        for (i, change) in bad.iter().enumerate() {
            let mut c = cluster();
            change(&mut c);
            assert!(c.check().is_err(), "change {i}");
        }
    }

    #[test]
    fn only_data_the_cluster_may_have_goes_there() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.svs");
        std::fs::write(&file, b"1234").unwrap();
        let local = slide(&file.display().to_string());
        let mut c = cluster();
        // Public data only, unless said otherwise.
        let e = c.way(&local).unwrap_err();
        assert!(e.contains("identified"), "{e}");
        assert_eq!(
            c.way(&slide("s3://bucket/x.svs")).unwrap(),
            Way::There("s3://bucket/x.svs".into())
        );
        c.allows.class = Class::Identified;
        assert_eq!(
            c.way(&local).unwrap(),
            Way::Copy {
                file: file.clone(),
                bytes: 4
            }
        );
        c.folders = vec![FolderMap {
            here: dir.path().display().to_string(),
            there: "/data/slides/".into(),
        }];
        assert_eq!(
            c.way(&local).unwrap(),
            Way::There("/data/slides/a.svs".into())
        );
        // Many files: only from a folder both have.
        c.folders.clear();
        let many = dir.path().join("b.mrxs");
        std::fs::write(&many, b"x").unwrap();
        assert!(c.way(&slide(&many.display().to_string())).is_err());
    }

    #[test]
    fn a_test_says_what_is_missing() {
        let c = cluster();
        let good = format!(
            "\n==sbatch\n/bin/sbatch\nyes\n\n==folder\nyes\n\n==submit\nsbatch: Job 3 to start\nyes\n\
             \n==about\nloading modules\n{{\"format\":{},\"version\":\"1\",\"detectors\":[1],\"encoders\":[]}}\n\n==end\n",
            folder::FORMAT
        );
        let r = c.report(&good);
        assert!(r.good, "{:?}", r.lines);
        assert_eq!(r.about["version"], "1");
        let bad = "\n==sbatch\n\n==folder\nmkdir: Permission denied\n\n==submit\nsbatch: error: invalid partition\n\
                   \n==about\nbash: patina-server: command not found\n\n==end\n";
        let r = c.report(bad);
        assert_eq!(r.lines.iter().filter(|l| !l.1).count(), 4);
        assert!(r.lines.iter().any(|l| l.0.contains("invalid partition")));
        assert!(r.lines.iter().any(|l| l.0.contains("command not found")));
    }

    #[test]
    fn home_stays_home_in_a_quoted_path() {
        assert_eq!(there("~/a b"), "\"$HOME\"/'a b'");
        assert_eq!(there("/x/$(y)"), "'/x/$(y)'");
    }
}
