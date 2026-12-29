//! Writes the made-up multiplex slide with planted faults that the tests use:
//! `multiplex_qc_slide OUT.ome.tif [SEED]`. `e2e/shell/multiplex-qc.mjs` runs it.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let seed = args.get(2).map_or(Ok(1), |s| s.parse())?;
    patina_phi::synth::multiplex_qc_slide(std::path::Path::new(&args[1]), seed)?;
    Ok(())
}
