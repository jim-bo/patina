//! `patina anatomy`: outline the anatomy on a CT series from the command
//! line.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use patina_core::analysis::Progress;
use patina_radiology::{DiskSource, IdcSource, Series, SeriesSource};

use crate::models::{COARSE, FINE, Model};
use crate::run::{Device, Outlines, STEP, with_model};

const USAGE: &str = "Usage: patina anatomy SCAN --out FILE.dcm [options]

Outline organs, bones, muscles and vessels (117 structures) on a CT series, and
save the outlines as a DICOM Segmentation. A model draws them and nobody has
checked them: not for diagnosis.

  SCAN          a folder of DICOM files or one of them, or idc:<UUID>, a series
                read from the Imaging Data Commons

  --out FILE    where to save the outlines
  --series UID  which series, if the folder has several of CT
  --fast        the coarse network: voxels of 3 mm instead of 1.5 mm, and many
                times faster. Small structures come out rough
  --step F      how far each block the network looks at is from the next, as a
                share of its size (default 0.8). 0.5 takes several times longer
  --device D    where to work it out: gpu, cpu, or best (the default), which is
                the graphics card if there is one that can
  --models DIR  where the networks are kept (default: Patina's model folder)

The first run downloads the network from its authors: 205 MB, or 242 MB with
--fast. Outlining runs on this computer, and nothing about the scan is sent
anywhere. See docs/anatomy.md.";

struct Options {
    scan: String,
    out: PathBuf,
    series: Option<String>,
    model: &'static Model,
    step: f64,
    device: Device,
    models: Option<PathBuf>,
}

impl Options {
    fn parse(words: &[String]) -> Result<Self, String> {
        let mut words = words.iter().map(String::as_str);
        let (mut scan, mut out, mut series, mut models) = (None, None, None, None);
        let (mut model, mut step, mut device) = (&FINE, STEP, Device::Best);
        while let Some(word) = words.next() {
            let mut value = || words.next().ok_or(format!("{word} needs a value"));
            match word {
                "--out" => out = Some(PathBuf::from(value()?)),
                "--series" => series = Some(value()?.to_owned()),
                "--models" => models = Some(PathBuf::from(value()?)),
                "--device" => {
                    device = match value()? {
                        "best" => Device::Best,
                        "cpu" => Device::Processor,
                        "gpu" => Device::Card,
                        d => return Err(format!("--device {d}: use best, gpu or cpu")),
                    }
                }
                "--fast" => model = &COARSE,
                "--step" => {
                    let f = value()?.parse().ok();
                    step = f
                        .filter(|f| (0.1..=1.0).contains(f))
                        .ok_or("--step needs a number from 0.1 to 1")?;
                }
                word if word.starts_with('-') || scan.is_some() => {
                    return Err(format!("what is {word}?\n\n{USAGE}"));
                }
                word => scan = Some(word.to_owned()),
            }
        }
        Ok(Self {
            scan: scan.ok_or(format!("which scan?\n\n{USAGE}"))?,
            out: out.ok_or("where to? Name a file with --out")?,
            series,
            model,
            step,
            device,
            models,
        })
    }
}

/// Run `patina anatomy` with its arguments (after `anatomy`); returns the
/// exit code.
pub fn main(args: Vec<String>) -> i32 {
    if matches!(
        args.first().map(String::as_str),
        Some("--help" | "-h" | "help")
    ) {
        println!("{USAGE}");
        return 0;
    }
    match Options::parse(&args).and_then(|o| run(&o)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

/// The series to outline: the one named, or the only one of CT.
fn pick(mut all: Vec<Series>, named: Option<&str>, one_file: bool) -> Result<Series, String> {
    if let Some(uid) = named {
        all.retain(|s| s.series_instance_uid == uid);
        // A series of several stacks comes with its largest first.
        return all
            .into_iter()
            .next()
            .ok_or(format!("there is no series {uid} there"));
    }
    if one_file && !all.is_empty() {
        return Ok(all.swap_remove(0));
    }
    let of_ct = |s: &Series| s.modality == "CT";
    match all.iter().filter(|s| of_ct(s)).count() {
        0 => Err("there is no CT series there".into()),
        1 => Ok(all.swap_remove(all.iter().position(of_ct).unwrap_or(0))),
        _ => {
            let list = all.iter().filter(|s| of_ct(s));
            let list: Vec<String> = list
                .map(|s| format!("  {}  {}", s.series_instance_uid, s.label()))
                .collect();
            Err(format!(
                "there are several CT series there. Choose one with --series:\n{}",
                list.join("\n")
            ))
        }
    }
}

fn run(o: &Options) -> Result<(), String> {
    let started = Instant::now();
    let source: Box<dyn SeriesSource + Send + Sync> = match IdcSource::named(&o.scan) {
        Some(s) => Box::new(s),
        None => Box::new(DiskSource {
            path: PathBuf::from(&o.scan),
        }),
    };
    let all = pollster::block_on(source.series()).map_err(|e| e.to_string())?;
    let one_file = PathBuf::from(&o.scan).is_file();
    let series = pick(all, o.series.as_deref(), one_file)?;
    println!("{}", series.label());

    let dir = match &o.models {
        Some(d) => d.clone(),
        None => patina_analysis::user_model_dir()
            .ok_or("no folder for models; name one with --models")?,
    };
    let progress = Progress::new();
    let outlines = said(&progress, || {
        with_model(
            o.model, &dir, &series, &*source, o.step, o.device, &progress,
        )
    })?;
    let file = outlines.file(o.model, &series, &*source)?;
    std::fs::write(&o.out, file).map_err(|e| format!("{}: {e}", o.out.display()))?;
    print!("{}", listed(&outlines));
    println!(
        "\n{} structures outlined by {} on {} in {:.0} s, saved as {}. Nobody has checked them.",
        outlines.found.len(),
        o.model.title,
        outlines.card.as_deref().unwrap_or("the processor"),
        started.elapsed().as_secs_f64(),
        o.out.display()
    );
    Ok(())
}

/// Do `work`, saying on the error stream how far it is.
fn said<T>(progress: &Progress, work: impl FnOnce() -> T) -> T {
    /// Tells the thread that prints to stop, however the work ends.
    struct Over<'a>(&'a AtomicBool, std::thread::Thread);
    impl Drop for Over<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
            self.1.unpark();
        }
    }
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        let printer = s.spawn(|| {
            let mut last = String::new();
            while !over.load(Ordering::Acquire) {
                let now = progress.message();
                if now != last {
                    eprintln!("{now}");
                    last = now;
                }
                std::thread::park_timeout(Duration::from_secs(2));
            }
        });
        let _over = Over(&over, printer.thread().clone());
        work()
    })
}

fn listed(outlines: &Outlines) -> String {
    let mut out = String::new();
    for o in &outlines.found {
        let cut = if o.cut_off {
            "  reaches the end of the scan"
        } else {
            ""
        };
        out += &format!("{:<32}{:>9.1} mL{cut}\n", o.structure.name, o.ml);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_as_soon_as_the_work_does() {
        // Long enough for the printing thread to have gone to sleep.
        let nap = || std::thread::sleep(Duration::from_millis(100));
        // From the end of the work, so that a slow start doesn't count.
        let soon = |over: Instant| assert!(over.elapsed() < Duration::from_secs(1));
        soon(said(&Progress::new(), || {
            nap();
            Instant::now()
        }));
        let broken = std::panic::catch_unwind(|| {
            said(&Progress::new(), || {
                nap();
                // Unwinds without printing a backtrace, which on a slow
                // machine takes most of the second allowed above.
                std::panic::resume_unwind(Box::new(Instant::now()))
            })
        });
        soon(*broken.unwrap_err().downcast().unwrap());
    }
}
