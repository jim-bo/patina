//! `patina cohort`: run a cohort study from the command line.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use patina_radiomics::Settings;

use crate::cells::Expression;
use crate::measure::{Case, measure_all};
use crate::recipe::{Kept, Patients, Recipe, feature_names, measured_on, read, study};
use crate::report::{Counts, differences_csv, groups_csv, page};
use crate::study::Table;

const USAGE: &str = "Usage: patina cohort run STUDY.toml --out DIR [options]
       patina cohort check STUDY.toml

  run         measure the outlined tumour on every patient's scan, put the
              patients in two groups by those features, compare survival and
              immune cells between the groups, and write to DIR:
                report.html      what was found
                features.csv     every feature of every tumour; patients
                                 already in it are not measured again
                groups.csv       each patient's group and follow-up
                differences.csv  every comparison of the groups
  check       read the study's files and say what they hold

  --at-once N       scans to measure at the same time (default 2). Each needs
                    the memory of one CT series, about 200 MB
  --signature FILE  also estimate the share of each immune cell type, as
                    CIBERSORT does, from this table of expression: a gene in
                    each row, a cell type in each column

Scans named idc:<UUID> are read from the Imaging Data Commons and not kept.
Nothing about your own patients is sent anywhere. See docs/cohorts.md.";

/// Run `patina cohort` with its arguments (after `cohort`); returns the exit
/// code.
pub fn main(args: Vec<String>) -> i32 {
    let mut words = args.iter().map(String::as_str);
    let done = match words.next() {
        Some("run") => Options::parse(words).and_then(|o| run(&o)),
        Some("check") => match (words.next(), words.next()) {
            (Some(at), None) => check(Path::new(at)),
            _ => Err(format!("check takes one study\n\n{USAGE}")),
        },
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            return 0;
        }
        _ => Err(USAGE.to_owned()),
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

struct Options {
    study: PathBuf,
    out: PathBuf,
    at_once: usize,
    signature: Option<PathBuf>,
}

impl Options {
    fn parse<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Options, String> {
        let (mut study, mut out, mut signature, mut at_once) = (None, None, None, 2);
        while let Some(word) = words.next() {
            let mut value = || words.next().ok_or(format!("{word} needs a value"));
            match word {
                "--out" => out = Some(PathBuf::from(value()?)),
                "--signature" => signature = Some(PathBuf::from(value()?)),
                "--at-once" => {
                    let n = value()?;
                    let n = n.parse().ok().filter(|n| *n > 0);
                    at_once = n.ok_or("--at-once needs a number, 1 or more")?;
                }
                word if word.starts_with('-') || study.is_some() => {
                    return Err(format!("what is {word}?\n\n{USAGE}"));
                }
                word => study = Some(PathBuf::from(word)),
            }
        }
        Ok(Options {
            study: study.ok_or(format!("which study?\n\n{USAGE}"))?,
            out: out.ok_or("where to? Name a folder with --out")?,
            at_once,
            signature,
        })
    }
}

fn check(at: &Path) -> Result<(), String> {
    let (recipe, patients) = read(at)?;
    let died = patients.followed.iter().filter(|f| f.1).count();
    println!("{}", recipe.name);
    println!("{} patients, {died} died", patients.cases.len());
    let known = feature_names(&Settings::lung_ct());
    println!("{} features are measured on each tumour", known.len());
    match recipe.grouping.features.iter().find(|f| !known.contains(f)) {
        Some(f) => Err(format!("no feature is called {f}")),
        None => Ok(()),
    }
}

fn run(options: &Options) -> Result<(), String> {
    let (recipe, patients) = read(&options.study)?;
    let write = |name: &str, text: &str| {
        let at = options.out.join(name);
        std::fs::write(&at, text).map_err(|e| format!("{}: {e}", at.display()))
    };
    std::fs::create_dir_all(&options.out).map_err(|e| format!("{}: {e}", options.out.display()))?;
    let mut counts = Counts {
        in_table: patients.cases.len(),
        ..Counts::default()
    };

    // The RNA first: it says whom there is no need to measure.
    let rna = recipe.expression.as_deref().map(|at| {
        let text = expression_text(at, &options.study, &options.out)?;
        Expression::parse(&text).map_err(|e| format!("{at}: {e}"))
    });
    let rna = rna.transpose()?;
    let signature = options.signature.as_deref().map(|at| {
        let text = std::fs::read(at).map_err(|e| format!("{}: {e}", at.display()))?;
        Expression::parse(&unpacked(&text)?).map_err(|e| format!("{}: {e}", at.display()))
    });
    let signature = signature.transpose()?;
    let keep: Vec<usize> = (0..patients.cases.len())
        .filter(|p| {
            let name = &patients.cases[*p].patient;
            rna.as_ref().is_none_or(|r| r.find(name).is_some())
        })
        .collect();
    counts.without_expression = patients.cases.len() - keep.len();
    let patients = patients.of(&keep);

    let kept = features_of(&patients.cases, options, &mut counts)?;
    let keep: Vec<usize> = (0..patients.cases.len())
        .filter(|p| kept.rows.contains_key(&patients.cases[*p].patient))
        .collect();
    let patients = patients.of(&keep);
    let rows: Vec<_> = patients
        .cases
        .iter()
        .map(|c| &kept.rows[&c.patient])
        .collect();
    for (case, row) in patients.cases.iter().zip(&rows) {
        if row.1 > 0 {
            counts.skipped.push((case.patient.clone(), row.1));
        }
    }
    let features = Table {
        names: kept.names.clone(),
        values: (0..kept.names.len())
            .map(|f| rows.iter().map(|r| r.2[f]).collect())
            .collect(),
    };
    let rna = rna.map(|r| of_patients(&r, &patients));
    eprintln!("Grouping {} patients", patients.cases.len());
    let rna = rna.as_ref().map(|r| (r, signature.as_ref()));
    let found = study(&recipe, patients, &features, rna)?;
    write("report.html", &page(&recipe, &counts, &found))?;
    let volume = features.column(crate::study::VOLUME).unwrap_or_default();
    write("groups.csv", &groups_csv(&found, volume))?;
    write("differences.csv", &differences_csv(&found))?;
    summary(&recipe, &found.tried);
    println!("Written to {}", options.out.display());
    Ok(())
}

fn summary(recipe: &Recipe, tried: &[crate::study::Tried]) {
    println!("{}", recipe.name);
    for t in tried {
        let p = t.p.map_or(String::new(), |p| format!("p {p:.4}"));
        let h = t.hazard.map_or(String::new(), |h| {
            format!("HR {:.2} ({:.2} to {:.2})", h.ratio, h.low, h.high)
        });
        println!("  {}: {:?} {p} {h}", t.what, t.sizes);
    }
}

/// Only the patients of the study, in its order.
fn of_patients(rna: &Expression, patients: &Patients) -> Expression {
    let names: Vec<String> = patients.cases.iter().map(|c| c.patient.clone()).collect();
    let at: Vec<usize> = names.iter().filter_map(|n| rna.find(n)).collect();
    let pick = |(gene, v): (&String, &Vec<f64>)| {
        let v = at.iter().map(|p| v[*p]).collect();
        (gene.clone(), v)
    };
    Expression {
        genes: rna.genes.iter().map(pick).collect(),
        patients: names,
    }
}

/// The features of every case: read back where a run before measured them on
/// the same scan and outline, else measured now and kept as they come.
fn features_of(cases: &[Case], options: &Options, counts: &mut Counts) -> Result<Kept, String> {
    let settings = Settings::lung_ct();
    let names = feature_names(&settings);
    let at = options.out.join("features.csv");
    let mut kept = std::fs::read_to_string(&at)
        .ok()
        .and_then(|text| Kept::parse(&text, &names))
        .unwrap_or_default();
    kept.names = names;
    let fits = |c: &Case, kept: &Kept| {
        let row = kept.rows.get(&c.patient);
        row.is_some_and(|r| r.0 == measured_on(c))
    };
    let todo: Vec<Case> = cases.iter().filter(|c| !fits(c, &kept)).cloned().collect();
    for case in &todo {
        kept.rows.remove(&case.patient);
    }
    let mut ready = 0;
    let mut unsaved = None;
    measure_all(&todo, &settings, options.at_once, |case, measured| {
        ready += 1;
        match measured {
            Err(e) => {
                eprintln!("{ready}/{} {}: {e}", todo.len(), case.patient);
                counts.failed.push((case.patient.clone(), e));
            }
            Ok(m) => {
                eprintln!("{ready}/{} {}", todo.len(), case.patient);
                let values = m.features.into_iter().map(|f| f.1).collect();
                let row = (measured_on(case), m.slices_skipped, values);
                kept.rows.insert(case.patient.clone(), row);
                if let Err(e) = std::fs::write(&at, kept.text()) {
                    unsaved = Some(format!("{}: {e}", at.display()));
                }
            }
        }
    });
    counts.failed.sort();
    unsaved.map_or(Ok(kept), Err)
}

/// The text of the expression table: beside the study, or fetched once and
/// kept in `out`.
fn expression_text(at: &str, study: &Path, out: &Path) -> Result<String, String> {
    let bytes = if at.starts_with("https://") {
        let name = at.rsplit('/').next().unwrap_or_default();
        let kept = out.join(format!("expression-{name}"));
        match std::fs::read(&kept) {
            Ok(bytes) => bytes,
            Err(_) => {
                eprintln!("Fetching {at}");
                let bytes = fetch(at).map_err(|e| format!("{at}: {e}"))?;
                std::fs::write(&kept, &bytes).map_err(|e| format!("{}: {e}", kept.display()))?;
                bytes
            }
        }
    } else {
        let file = study.with_file_name(at);
        std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?
    };
    unpacked(&bytes)
}

fn unpacked(bytes: &[u8]) -> Result<String, String> {
    const MOST: u64 = 4 << 30;
    let mut text = String::new();
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut from = flate2::read::MultiGzDecoder::new(bytes).take(MOST);
        from.read_to_string(&mut text).map_err(|e| e.to_string())?;
        return Ok(text);
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| "it is not a text file".to_owned())
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    const MOST: u64 = 1 << 30;
    // ring, as in patina-radiology: it builds without cmake or NASM.
    #[allow(deprecated)]
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    let answer = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut body = answer.into_body();
    let body = body.with_config().limit(MOST).read_to_vec();
    body.map_err(|e| e.to_string())
}
