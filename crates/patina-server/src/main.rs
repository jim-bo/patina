//! `patina-server [--addr HOST:PORT] [--demo] [SLIDE...]`

use std::sync::Arc;

use patina_core::SyntheticSource;
use patina_server::Slides;

const USAGE: &str = "Usage: patina-server [--addr 127.0.0.1:7171] [--demo] [SLIDE...]

Serves slide files (and with --demo, the generated demo slide) over HTTP.
Open one in the desktop app with: patina http://127.0.0.1:7171/slides/<id>";

#[tokio::main]
async fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut addr: std::net::SocketAddr = ([127, 0, 0, 1], 7171).into();
    let mut slides = Slides::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return;
            }
            Some("--addr") => match args.next().and_then(|a| a.to_str()?.parse().ok()) {
                Some(a) => addr = a,
                None => fail("--addr needs HOST:PORT"),
            },
            Some("--demo") => {
                slides.add("demo", Arc::new(SyntheticSource::demo()));
            }
            _ => {
                let path = std::path::PathBuf::from(&arg);
                let stem = path
                    .file_stem()
                    .map_or_else(|| "slide".into(), |s| s.to_string_lossy().into_owned());
                match patina_slide::open(&path) {
                    Ok(s) => {
                        let id = slides.add(&stem, s);
                        log::info!("{} -> /slides/{id}", path.display());
                    }
                    Err(e) => fail(&format!("could not open {}: {e}", path.display())),
                }
            }
        }
    }
    if slides.ids().next().is_none() {
        fail(USAGE);
    }
    for id in slides.ids() {
        println!("http://{addr}/slides/{id}");
    }
    if let Err(e) = patina_server::serve(slides, addr).await {
        fail(&format!("server error: {e}"));
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(2);
}
