//! `cargo run -p patina-phi --example phi -- check SLIDE...`: the same as
//! `patina phi`, without building the app.
fn main() {
    std::process::exit(patina_phi::cli::main(std::env::args().skip(1).collect()));
}
