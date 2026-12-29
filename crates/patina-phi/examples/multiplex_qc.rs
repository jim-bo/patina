//! The QC of one multiplex slide, as JSON: `multiplex_qc SLIDE [SETTINGS]`,
//! where the settings are JSON such as `{"strictness": "strict"}`. The time
//! it took goes to standard error.
use patina_core::multiplex_qc::Settings;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let slide = patina_slide::open(std::path::Path::new(&args[1]))?;
    let given: serde_json::Value = serde_json::from_str(args.get(2).map_or("{}", String::as_str))?;
    let start = std::time::Instant::now();
    let r = patina_phi::multiplex_qc::check(
        slide.as_ref(),
        &Settings::from_value(&given)?,
        &|_| true,
    )?;
    eprintln!("{:.0} s", start.elapsed().as_secs_f64());
    println!("{}", serde_json::to_string(&r)?);
    Ok(())
}
