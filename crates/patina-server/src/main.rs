//! `patina-server`: see `--help`.

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = std::env::args().skip(1).collect();
    std::process::exit(patina_server::cli::server_main(args));
}
