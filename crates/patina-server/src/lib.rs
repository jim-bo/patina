//! The optional Patina server.
//!
//! The server is never required: the desktop app works fully on its own.
//! It adds what a single computer cannot: accounts, groups with OMERO-style
//! permission levels, shared projects (group > project > dataset > slide),
//! annotations checked per owner with every revision kept, and an
//! append-only audit log. A hospital or lab runs it centrally, or one
//! person runs it on their own computer with `patina serve`.
//!
//! The desktop app reaches it through `patina-remote`'s `ServerStore`,
//! which implements the same `ProjectStore` trait as a local project file,
//! so a server project opens and behaves like a local one.
//!
//! * [`server`]: the state and the `/api/v1` routes.
//! * [`db`]: users, tokens, groups, the project index, history, audit.
//! * [`access_log`]: who looked at, downloaded or exported what.
//! * [`stores`]: which database all of that is kept in (`[database]`).
//! * [`auth`]: password hashing and sign-in tokens.
//! * [`throttle`]: slowing down password guessing.
//! * [`oidc`], [`sso`]: single sign-on through OpenID Connect providers,
//!   and the broker that gives the desktop app, the browser build and
//!   headless tools a Patina token after it.
//! * [`annotations`]: checking each annotation in a save against its owner.
//! * [`pixels`]: tiles on the wire, and the Phase 1 prototype routes.
//! * [`analysis`] and [`jobs`]: cell detection and measuring as background
//!   jobs, with models downloaded from upstream.
//! * [`studies`]: reader studies, with blinding enforced here.
//! * [`site`]: the landing and sign-in pages, themeable from `[site]` and
//!   a theme folder, and the browser build at `/app/`.
//! * [`cli`]: `patina-server` and `patina serve`.

pub mod access_db;
pub mod access_log;
pub mod agents;
pub mod analysis;
mod anatomy;
pub mod annotations;
pub mod auth;
mod carry;
pub mod catalog;
mod cell_packs;
pub mod cli;
mod clinical;
pub mod cloud_run;
pub mod cluster;
pub mod compute;
mod compute_check;
pub mod db;
pub mod dicomweb;
pub mod docs;
pub mod error;
mod features;
pub mod figures;
pub mod findings;
pub mod frames;
pub mod governance;
pub mod here;
pub mod home;
pub mod idc;
pub mod job_db;
pub mod jobs;
pub mod launcher;
pub mod limits;
pub mod local;
pub mod mcp;
mod nearer;
pub mod news;
pub mod oidc;
pub mod openapi;
mod other_copies;
pub mod packs;
mod parts;
pub(crate) mod personal;
pub mod phi;
pub mod phi_mode;
pub mod pixels;
pub mod project_db;
pub mod publish;
pub mod qido;
pub mod reading;
pub mod records;
pub mod regions;
pub mod review;
mod scan_runs;
mod scans;
pub mod server;
pub mod shares;
pub mod site;
pub mod slide_cells;
pub mod slurm;
pub mod sso;
pub mod steps;
pub mod stores;
pub mod studies;
mod sync;
pub mod throttle;
pub mod tiles_only;
mod training;
pub mod viewers;
pub mod worker;
pub mod workflows;

use std::net::SocketAddr;
use std::path::PathBuf;

pub use pixels::{JPEG_QUALITY, Slides, router, routes};
pub use server::{Config, Server, app};
pub use sync::wait;

/// A certificate and key, both PEM, for HTTPS.
#[derive(Debug, Clone)]
pub struct Tls {
    pub cert: PathBuf,
    pub key: PathBuf,
}

/// Serve `router` until Ctrl-C, over HTTPS when `tls` is given. `ready` is
/// called with the bound address.
pub async fn run(
    router: axum::Router,
    addr: SocketAddr,
    tls: Option<Tls>,
    ready: impl FnOnce(SocketAddr),
) -> std::io::Result<()> {
    run_until(router, addr, tls, ready, std::future::pending()).await
}

/// [`run`], stopping also when `stop` resolves (`POST /server/stop`).
pub async fn run_until(
    router: axum::Router,
    addr: SocketAddr,
    tls: Option<Tls>,
    ready: impl FnOnce(SocketAddr),
    stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let shutdown = async move {
        let why = tokio::select! {
            _ = tokio::signal::ctrl_c() => "Ctrl-C (SIGINT)",
            () = terminated() => "SIGTERM",
            () = stop => "a stop request",
        };
        log::info!("stopping: {why}");
    };
    match tls {
        None => {
            let listener = tokio::net::TcpListener::bind(addr).await?;
            ready(listener.local_addr()?);
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(shutdown)
            .await
        }
        Some(t) => {
            let config = rustls_config(&t)?;
            let listener = std::net::TcpListener::bind(addr)?;
            listener.set_nonblocking(true)?;
            ready(listener.local_addr()?);
            let handle = axum_server::Handle::new();
            let h = handle.clone();
            tokio::spawn(async move {
                shutdown.await;
                h.graceful_shutdown(Some(std::time::Duration::from_secs(5)));
            });
            axum_server::from_tcp_rustls(listener, config)
                .handle(handle)
                .serve(router.into_make_service_with_connect_info::<SocketAddr>())
                .await
        }
    }
}

fn rustls_config(t: &Tls) -> std::io::Result<axum_server::tls_rustls::RustlsConfig> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let bad = |what: &str, e: &dyn std::fmt::Display| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{what}: {e}"))
    };
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&t.cert)
        .map_err(|e| bad(&t.cert.display().to_string(), &e))?
        .collect::<Result<_, _>>()
        .map_err(|e| bad(&t.cert.display().to_string(), &e))?;
    let key =
        PrivateKeyDer::from_pem_file(&t.key).map_err(|e| bad(&t.key.display().to_string(), &e))?;
    // ring rather than aws-lc-rs: it builds everywhere without cmake or NASM.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| bad("TLS", &e))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| bad("TLS certificate", &e))?;
    Ok(axum_server::tls_rustls::RustlsConfig::from_config(
        std::sync::Arc::new(config),
    ))
}

/// The prototype server: `slides`, open to anyone, until Ctrl-C.
pub async fn serve(slides: Slides, addr: SocketAddr) -> std::io::Result<()> {
    run(router(slides), addr, None, |a| {
        log::info!("serving on http://{a}")
    })
    .await
}

/// A server running on its own threads, on a free local port: for tests
/// and for embedding. It stops when dropped.
pub struct Background {
    pub url: String,
    pub server: std::sync::Arc<Server>,
    _rt: tokio::runtime::Runtime,
}

/// Start `server` on 127.0.0.1 at a free port, over plain HTTP.
pub fn spawn(server: std::sync::Arc<Server>) -> std::io::Result<Background> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))?;
    let addr = listener.local_addr()?;
    let app = app(server.clone());
    rt.spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    Ok(Background {
        url: format!("http://{addr}"),
        server,
        _rt: rt,
    })
}

/// Resolves on `SIGTERM` (never elsewhere), so a stop is logged.
async fn terminated() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        term.recv().await;
        return;
    }
    std::future::pending::<()>().await;
}
