//! `patina catalog …` without building the app, for CI:
//! `cargo run -p patina-catalog --example catalog -- check --report health.md`.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(patina_catalog::cli::main(args));
}
