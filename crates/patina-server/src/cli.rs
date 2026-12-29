//! Command lines: `patina-server` and `patina serve`.

use std::io::BufRead;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use patina_core::{GroupRole, PermissionLevel, SyntheticSource};

use crate::access_log::AccessLog;
use crate::stores::Backend;
use crate::{Config, Server, Slides, Tls, auth, db::Db};

pub const SERVER_USAGE: &str = "Usage:
  patina-server --data DIR [options] [SLIDE...]     run the server
  patina-server --data DIR user add LOGIN [--admin] [--name NAME]
  patina-server --data DIR user password LOGIN
  patina-server --data DIR user list
  patina-server --data DIR user token LOGIN --days N
                                                   a token for a script or worker
  patina-server --data DIR user link LOGIN ISSUER SUBJECT
  patina-server --data DIR group add NAME --level LEVEL
  patina-server --data DIR group member GROUP LOGIN [--owner | --remove]
  patina-server --data DIR group list
  patina-server --data DIR access-log [--csv] [--user LOGIN] [--project ID] [--target ID]
                 [--action NAME] [--since DATE] [--until DATE]
                                                   print who looked at what, oldest first
  patina-server --data DIR access-log verify       check that no entry was changed or removed
  patina-server --data DIR ai approve NAME --service TEXT --agreement TEXT
                 --approved-by TEXT [--until DATE] [--note TEXT]
                                                   let an AI connection see patient data
  patina-server --data DIR ai token ID LOGIN [--days N]
                                                   a token it uses at /mcp for one person
  patina-server --data DIR ai list | ai end ID     list approvals, or end one
  patina-server --data DIR [options] phi-mode      what PHI mode does, and what it still needs
  patina-server --data DIR models list
  patina-server --data DIR models download [NAME...]
  patina-server --data DIR publish-static --out DIR --project ID...
                                                   write a read-only snapshot for a
                                                   view-only site (publish-static --help)
  patina-server [--addr HOST:PORT] tiles-only     serve public images' tiles only, with
                                                   no database (behind a view-only site)
  patina-server pack-tiles --out DIR [options]     pack public slides' tiles for a
                                                   view-only site (pack-tiles --help)
  patina-server worker --server URL --storage FILE run jobs near the data, for a server
                                                   (worker --help)
  patina-server compute check --slurm              try out a cluster, and write a
                                                   report (compute check --help)
  patina-server training-set --slides LIST --out FILE
                                                   freeze tiles to train a network on
  patina-server training-tiles --set FILE          stream them to a training program
                                                   (both: --help)
  patina-server openapi                            print the API's OpenAPI document
  patina-server theme init DIR                     write the built-in theme out to edit
  patina-server [--data DIR | --config FILE] theme check
  patina-server [--addr HOST:PORT] [--demo] SLIDE...  prototype: serve files, no accounts

Options:
  --addr HOST:PORT     where to listen (default 127.0.0.1:7171)
  --name NAME          the server's name in the apps (default: [site] name, else Patina server)
  --slides DIR         a folder members may add slides from (repeatable)
  --tls-cert FILE      PEM certificate chain: serve HTTPS
  --tls-key FILE       PEM private key
  --demo               also serve the generated demo slide at /slides/demo
  --web DIR            serve the browser build from DIR at / (default: PATINA_WEB_DIR,
                       or a web/ folder next to this program)
  --no-web             do not serve the browser build
  --docs DIR           serve the documentation site (`mdbook build` output) from DIR
                       at /docs/ (default: PATINA_DOCS_DIR, or a docs/ folder next
                       to this program)
  --no-docs            do not serve the documentation
  --https-proxy        the server sits behind an HTTPS proxy: mark the browser's
                       session cookie Secure (automatic with --tls-cert)
  --config FILE        settings file, such as single sign-on providers (default:
                       server.toml in the data folder, if there is one; see
                       docs/sign-in.md)
  --models DIR         where detection models are kept (default: DIR/models)
  --analysis-workers N analysis jobs run at once (default 1; each uses every core)
  --theme-dev          read the theme's templates on every request (while editing
                       them); otherwise they are read at start and on SIGHUP

Models are never bundled: `models download` fetches each model's weights from
where its authors publish them (or the PATINA_MODELS_URL mirror) and checks
their SHA-256. With no names it downloads every model (KongNet is 2.1 GB,
Cellpose-SAM 1.2 GB).

LEVEL is private, read-only, read-annotate or read-write. Passwords are read
from PATINA_PASSWORD, or from the first line of standard input.";

pub const SERVE_USAGE: &str = "Usage: patina serve [--background | --stop] [--addr HOST:PORT] [--data DIR] [--slides DIR]... [--tls-cert FILE --tls-key FILE] [--web DIR | --no-web] [--docs DIR | --no-docs] [--models DIR]

Runs a Patina server on this computer with a single account that owns
everything. It listens on 127.0.0.1:7272 unless --addr says otherwise, keeps
its data in Patina's settings folder (or DIR), and writes a sign-in token to
local-token there, which the desktop app on this computer uses. When the
browser build is present it prints a one-time link that signs a browser in.
Cell detection uses the models the desktop app downloaded (its data folder's
models folder) unless --models says otherwise.

Agents (Claude Code) use the token in mcp-token there, which stays the same
across restarts so `claude mcp add` is needed once; delete the file for a
new one. The desktop app starts this server in the background when none is
running.

With PATINA_CONFIG_DIR set to another settings folder (a second profile),
the server keeps its data there and listens on a port of its own (7274-7299,
kept in server/port), so two profiles' servers run side by side.

  --background   start the server as its own process, with no terminal
                 (output in serve.log in the data folder), and return
  --stop         stop the server running on this computer";

struct Args {
    addr: Option<SocketAddr>,
    data: Option<PathBuf>,
    name: Option<String>,
    slides_roots: Vec<PathBuf>,
    tls_cert: Option<PathBuf>,
    tls_key: Option<PathBuf>,
    demo: bool,
    web: Option<PathBuf>,
    no_web: bool,
    docs: Option<PathBuf>,
    no_docs: bool,
    https_proxy: bool,
    config: Option<PathBuf>,
    models: Option<PathBuf>,
    workers: usize,
    theme_dev: bool,
    /// `patina serve --background`: start it as its own process.
    background: bool,
    /// `patina serve --stop`: stop the one running.
    stop: bool,
    rest: Vec<String>,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut a = Args {
        addr: None,
        data: None,
        name: None,
        slides_roots: Vec::new(),
        tls_cert: None,
        tls_key: None,
        demo: false,
        web: None,
        no_web: false,
        docs: None,
        no_docs: false,
        https_proxy: false,
        config: None,
        models: None,
        workers: 1,
        theme_dev: false,
        background: false,
        stop: false,
        rest: Vec::new(),
    };
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--addr" => {
                let v = value("--addr")?;
                a.addr = Some(
                    v.parse()
                        .map_err(|_| format!("--addr needs HOST:PORT, not {v}"))?,
                );
            }
            "--data" => a.data = Some(value("--data")?.into()),
            "--name" if a.rest.is_empty() => a.name = Some(value("--name")?),
            "--slides" => a.slides_roots.push(value("--slides")?.into()),
            "--tls-cert" => a.tls_cert = Some(value("--tls-cert")?.into()),
            "--tls-key" => a.tls_key = Some(value("--tls-key")?.into()),
            "--demo" => a.demo = true,
            "--web" => a.web = Some(value("--web")?.into()),
            "--no-web" => a.no_web = true,
            "--docs" => a.docs = Some(value("--docs")?.into()),
            "--no-docs" => a.no_docs = true,
            "--https-proxy" => a.https_proxy = true,
            "--theme-dev" => a.theme_dev = true,
            "--background" => a.background = true,
            "--stop" => a.stop = true,
            "--config" => a.config = Some(value("--config")?.into()),
            "--models" => a.models = Some(value("--models")?.into()),
            "--analysis-workers" => {
                let v = value("--analysis-workers")?;
                a.workers = v
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("--analysis-workers needs a number, not {v}"))?;
            }
            _ => a.rest.push(arg),
        }
    }
    Ok(a)
}

fn tls(a: &Args) -> Result<Option<Tls>, String> {
    match (&a.tls_cert, &a.tls_key) {
        (Some(cert), Some(key)) => Ok(Some(Tls {
            cert: cert.clone(),
            key: key.clone(),
        })),
        (None, None) => Ok(None),
        _ => Err("--tls-cert and --tls-key go together".into()),
    }
}

fn read_password() -> Result<String, String> {
    if let Ok(p) = std::env::var("PATINA_PASSWORD") {
        return Ok(p);
    }
    eprint!("Password: ");
    let line = read_line_hidden().map_err(|e| e.to_string())?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

/// A line from standard input, not echoed when it is a terminal.
#[cfg(unix)]
fn read_line_hidden() -> std::io::Result<String> {
    use rustix::termios::{LocalModes, OptionalActions, isatty, tcgetattr, tcsetattr};
    let stdin = std::io::stdin();
    let mut line = String::new();
    if !isatty(&stdin) {
        stdin.lock().read_line(&mut line)?;
        return Ok(line);
    }
    let saved = tcgetattr(&stdin)?;
    let mut quiet = saved.clone();
    quiet.local_modes.remove(LocalModes::ECHO);
    quiet.local_modes.insert(LocalModes::ECHONL);
    tcsetattr(&stdin, OptionalActions::Now, &quiet)?;
    let read = stdin.lock().read_line(&mut line);
    tcsetattr(&stdin, OptionalActions::Now, &saved)?;
    read?;
    Ok(line)
}

/// A line from standard input. Windows consoles echo it.
#[cfg(not(unix))]
fn read_line_hidden() -> std::io::Result<String> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line)
}

/// Admin commands that work on the database directly.
async fn admin(db: Db, rest: &[String]) -> Result<(), String> {
    let e = |e: patina_core::PatinaError| e.to_string();
    let flag = |f: &str| rest.iter().any(|a| a == f);
    let opt = |f: &str| {
        rest.iter()
            .position(|a| a == f)
            .and_then(|i| rest.get(i + 1))
            .cloned()
    };
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["user", "list", ..] => {
            for u in db.list_users().await.map_err(e)? {
                println!(
                    "{}\t{}{}{}",
                    u.login,
                    u.display_name,
                    if u.admin { "\tadmin" } else { "" },
                    if u.disabled { "\tdisabled" } else { "" }
                );
            }
        }
        ["user", "add", login, ..] => {
            let hash = auth::hash_password(&read_password()?).map_err(e)?;
            let name = opt("--name").unwrap_or_default();
            db.create_user(login, &name, Some(&hash), flag("--admin"))
                .await
                .map_err(e)?;
            db.audit(
                "cli",
                "user_create",
                None,
                Some(login),
                serde_json::json!({ "admin": flag("--admin") }),
            )
            .await
            .map_err(e)?;
            println!("added {login}");
        }
        ["user", "link", login, issuer, subject, ..] => {
            // Ties an existing account (say, one with a password) to a
            // single sign-on identity; never done by matching e-mail.
            let u = db.user_by_login(login).await.map_err(e)?;
            db.link_oidc(u.id, issuer, subject).await.map_err(e)?;
            db.audit(
                "cli",
                "user_link",
                None,
                Some(login),
                serde_json::json!({ "issuer": issuer, "subject": subject }),
            )
            .await
            .map_err(e)?;
            println!("{login} now signs in as {subject} at {issuer}");
        }
        ["user", "token", login, ..] => {
            let u = db.user_by_login(login).await.map_err(e)?;
            if u.disabled {
                return Err(format!("the account {login} is disabled"));
            }
            let days: i64 = opt("--days")
                .and_then(|d| d.parse().ok())
                .filter(|d| (1..=366).contains(d))
                .ok_or("give --days 1 to 366")?;
            let until = patina_core::time::rfc3339(
                patina_core::time::now_secs().unwrap_or(0) + days * 86_400,
            );
            let token = auth::new_token().map_err(e)?;
            db.add_session(u.id, &auth::token_hash(&token), "cli", Some(&until), None)
                .await
                .map_err(e)?;
            db.audit(
                "cli",
                "user_token",
                None,
                Some(login),
                serde_json::json!({ "expires_at": until }),
            )
            .await
            .map_err(e)?;
            eprintln!("Works as {login} until {until}. Shown this once:");
            println!("{token}");
        }
        ["user", "password", login, ..] => {
            let u = db.user_by_login(login).await.map_err(e)?;
            let hash = auth::hash_password(&read_password()?).map_err(e)?;
            db.set_password_hash(u.id, &hash, None).await.map_err(e)?;
            db.audit(
                "cli",
                "user_password",
                None,
                Some(login),
                serde_json::json!({}),
            )
            .await
            .map_err(e)?;
            println!("password changed for {login}; they are signed out everywhere");
        }
        ["ai", "list", ..] => {
            for a in db.ai_connections().await.map_err(e)? {
                println!(
                    "{}\t{}\t{}\t{}\tapproved by {} on {}\t{}",
                    a.id,
                    a.name,
                    a.service,
                    a.agreement,
                    a.approved_by,
                    a.added_at.get(..10).unwrap_or(&a.added_at),
                    match (&a.ended_at, &a.expires_at) {
                        (Some(t), _) => format!("ended {t}"),
                        (None, Some(t)) if !a.active => format!("expired {t}"),
                        (None, t) => format!(
                            "{} tokens, until {}",
                            a.tokens.len(),
                            t.as_deref().unwrap_or("ended by hand")
                        ),
                    }
                );
            }
        }
        ["ai", "approve", name, ..] => {
            let need = |f: &str| opt(f).ok_or_else(|| format!("{f} is missing"));
            let c = crate::agents::check(crate::db::NewAiConnection {
                name: (*name).to_owned(),
                service: need("--service")?,
                agreement: need("--agreement")?,
                approved_by: need("--approved-by")?,
                note: opt("--note").unwrap_or_default(),
                expires_at: opt("--until"),
            })?;
            let a = db.add_ai_connection(&c, "cli").await.map_err(e)?;
            db.audit(
                "cli",
                "ai_approve",
                None,
                Some(&a.id.to_string()),
                serde_json::json!(c),
            )
            .await
            .map_err(e)?;
            println!("approved {} as AI connection {}", a.name, a.id);
        }
        ["ai", "token", id, login, ..] => {
            let id: i64 = id.parse().map_err(|_| format!("{id} is not an id"))?;
            let days = opt("--days").map_or(Ok(90), |d| {
                d.parse().map_err(|_| format!("--days {d}: not a number"))
            })?;
            let (token, until) = crate::agents::issue(&db, id, login, days).await?;
            db.audit(
                "cli",
                "ai_token",
                None,
                Some(&id.to_string()),
                serde_json::json!({ "login": login, "expires_at": until }),
            )
            .await
            .map_err(e)?;
            eprintln!("Works at /mcp until {until}. Shown this once:");
            println!("{token}");
        }
        ["ai", "end", id, ..] => {
            let id: i64 = id.parse().map_err(|_| format!("{id} is not an id"))?;
            let a = db.ai_connection(id).await.map_err(e)?;
            db.end_ai_connection(id, "cli").await.map_err(e)?;
            db.audit(
                "cli",
                "ai_end",
                None,
                Some(&id.to_string()),
                serde_json::json!({}),
            )
            .await
            .map_err(e)?;
            println!("ended {}: its tokens no longer work", a.name);
        }
        ["group", "list", ..] => {
            for g in db.list_groups().await.map_err(e)? {
                let members: Vec<String> = db
                    .members(g.id)
                    .await
                    .map_err(e)?
                    .into_iter()
                    .map(|m| match m.role {
                        GroupRole::Owner => format!("{} (owner)", m.login),
                        GroupRole::Member => m.login,
                    })
                    .collect();
                println!("{}\t{}\t{}", g.name, g.level.as_str(), members.join(", "));
            }
        }
        ["group", "add", name, ..] => {
            let level = opt("--level")
                .as_deref()
                .and_then(PermissionLevel::parse)
                .ok_or("--level needs private, read-only, read-annotate or read-write")?;
            db.create_group(name, "", level).await.map_err(e)?;
            db.audit(
                "cli",
                "group_create",
                None,
                Some(name),
                serde_json::json!({ "level": level }),
            )
            .await
            .map_err(e)?;
            println!("added group {name} ({})", level.as_str());
        }
        ["group", "member", group, login, ..] => {
            let g = db.group_by_name(group).await.map_err(e)?;
            let u = db.user_by_login(login).await.map_err(e)?;
            if flag("--remove") {
                db.remove_member(g.id, u.id).await.map_err(e)?;
                db.audit(
                    "cli",
                    "member_remove",
                    None,
                    Some(group),
                    serde_json::json!({ "user": login }),
                )
                .await
                .map_err(e)?;
                println!("removed {login} from {group}");
            } else {
                let role = if flag("--owner") {
                    GroupRole::Owner
                } else {
                    GroupRole::Member
                };
                db.set_member(g.id, u.id, role).await.map_err(e)?;
                db.audit(
                    "cli",
                    "member_set",
                    None,
                    Some(group),
                    serde_json::json!({ "user": login, "role": role }),
                )
                .await
                .map_err(e)?;
                println!(
                    "{login} is now a{} of {group}",
                    if role == GroupRole::Owner {
                        "n owner"
                    } else {
                        " member"
                    }
                );
            }
        }
        _ => return Err(SERVER_USAGE.into()),
    }
    Ok(())
}

const ACCESS_LOG_USAGE: &str = "Usage:
  access-log [--csv] [--user LOGIN] [--project ID] [--target ID] [--action NAME]
             [--since DATE] [--until DATE]    print who looked at what, oldest first
  access-log verify                           check that no entry was changed or removed";

/// `access-log verify`, or the entries as JSON Lines or CSV. The desktop
/// app has the same command for its own log.
pub fn access_log(data: &std::path::Path, rest: &[String]) -> Result<(), String> {
    if !data.join("access.db").is_file() {
        return Err(format!("no access log in {}", data.display()));
    }
    let log = AccessLog::open(data, &Default::default()).map_err(|e| e.to_string())?;
    print_access(&log, rest)
}

fn print_access(log: &AccessLog, rest: &[String]) -> Result<(), String> {
    use crate::access_log::{Filter, time};
    use std::io::Write;
    if rest.first().map(String::as_str) == Some("verify") {
        let v = log.verify().map_err(|e| e.to_string())?;
        return match v.broken_at {
            None => {
                println!(
                    "{} entries, none changed or missing. Last hash: {}",
                    v.entries,
                    v.last_hash.as_deref().unwrap_or("-")
                );
                Ok(())
            }
            Some(id) => Err(format!(
                "the log was changed: entry {id} does not follow from the one before it"
            )),
        };
    }
    let (mut f, mut csv) = (Filter::default(), false);
    let mut args = rest.iter();
    while let Some(a) = args.next() {
        if a == "--csv" {
            csv = true;
            continue;
        }
        let mut value = || {
            args.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs a value"))
        };
        match a.as_str() {
            "--user" => f.actor = Some(value()?),
            "--project" => f.project = Some(value()?),
            "--target" => f.target = Some(value()?),
            "--action" => f.action = Some(value()?),
            "--since" => f.since = Some(time(&value()?)?),
            "--until" => f.until = Some(time(&value()?)?),
            _ => return Err(ACCESS_LOG_USAGE.into()),
        }
    }
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let mut print = || -> std::io::Result<()> {
        if csv {
            writeln!(
                out,
                "id,at,actor,session,address,client,agent,action,project,target,image,detail,hash"
            )?;
        }
        log.each(&f, |e| {
            if csv {
                writeln!(out, "{}", e.csv())
            } else {
                writeln!(out, "{}", serde_json::to_string(e)?)
            }
        })?;
        out.flush()
    };
    match print() {
        // `| head` closes the pipe early; that is not a failure.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        r => r.map_err(|e| e.to_string()),
    }
}

/// `models list` and `models download [NAME...]`, into `dir`.
fn models(dir: &std::path::Path, rest: &[String]) -> Result<(), String> {
    use patina_analysis::fetch;
    match rest.first().map(String::as_str) {
        Some("list") => {
            let installed: Vec<String> = patina_analysis::find_models(&[dir.to_path_buf()])
                .into_iter()
                .map(|m| m.name)
                .collect();
            for o in fetch::catalogue().models {
                let mb = o.files.iter().map(|f| f.size).sum::<u64>() as f64 / 1e6;
                println!(
                    "{}\t{:.0} MB\t{}\t{}",
                    o.name,
                    mb,
                    if installed.contains(&o.name) {
                        "installed"
                    } else {
                        "-"
                    },
                    o.title
                );
            }
            println!("Folder: {}", dir.display());
            Ok(())
        }
        Some("download") => {
            let names: Vec<String> = rest[1..].to_vec();
            let source = fetch::default_source();
            let progress = patina_core::Progress::new();
            println!("Downloading into {} from {source}", dir.display());
            let got = fetch::install(&source, dir, &names, &progress)?;
            for o in got {
                println!("installed {}", o.name);
            }
            Ok(())
        }
        _ => Err(SERVER_USAGE.into()),
    }
}

fn log_models(server: &Server) {
    let ids: Vec<String> = server
        .detectors()
        .iter()
        .map(|d| d.id().to_owned())
        .collect();
    if ids.is_empty() {
        log::info!(
            "no detection models in {}; download them with `models download`",
            server.models_dir().display()
        );
    } else {
        log::info!("detection models: {}", ids.join(", "));
    }
}

fn open_slides(a: &Args, files: &[String]) -> Result<Slides, String> {
    let mut slides = Slides::default();
    if a.demo {
        slides.add("demo", Arc::new(SyntheticSource::demo()));
    }
    for f in files {
        let path = PathBuf::from(f);
        let stem = path
            .file_stem()
            .map_or_else(|| "slide".into(), |s| s.to_string_lossy().into_owned());
        let s = patina_slide::open(&path).map_err(|e| format!("could not open {f}: {e}"))?;
        let id = slides.add(&stem, s);
        log::info!("{f} -> /slides/{id}");
    }
    Ok(slides)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
}

/// Where the browser build is: `--web`, `PATINA_WEB_DIR`, or `web/` next
/// to this program. `None` when there is none or `--no-web` was given.
fn web_dir(a: &Args) -> Result<Option<PathBuf>, String> {
    if a.no_web {
        return Ok(None);
    }
    if let Some(d) = &a.web {
        if !d.join("index.html").is_file() {
            return Err(format!("--web {}: no index.html there", d.display()));
        }
        return Ok(Some(d.clone()));
    }
    let candidates = std::env::var_os("PATINA_WEB_DIR")
        .map(PathBuf::from)
        .into_iter()
        .chain(
            std::env::current_exe()
                .ok()
                .and_then(|e| e.parent().map(|p| p.join("web"))),
        );
    Ok(candidates
        .into_iter()
        .find(|d| d.join("index.html").is_file()))
}

/// Where the documentation site is: `--docs`, `PATINA_DOCS_DIR`, or
/// `docs/` next to this program. `None` when there is none or `--no-docs`.
fn docs_dir(a: &Args) -> Result<Option<PathBuf>, String> {
    if a.no_docs {
        return Ok(None);
    }
    if let Some(d) = &a.docs {
        if !d.join("index.html").is_file() {
            return Err(format!(
                "--docs {}: no index.html there (build it with `mdbook build`)",
                d.display()
            ));
        }
        return Ok(Some(d.clone()));
    }
    let candidates = std::env::var_os("PATINA_DOCS_DIR")
        .map(PathBuf::from)
        .into_iter()
        .chain(
            std::env::current_exe()
                .ok()
                .and_then(|e| e.parent().map(|p| p.join("docs"))),
        );
    Ok(candidates
        .into_iter()
        .find(|d| d.join("index.html").is_file()))
}

/// The settings file: `--config`, or `server.toml` in the data folder.
fn settings(a: &Args, data: &std::path::Path) -> Result<crate::oidc::ServerFile, String> {
    match &a.config {
        Some(f) => crate::oidc::ServerFile::load(f),
        None => {
            let f = data.join("server.toml");
            if f.is_file() {
                crate::oidc::ServerFile::load(&f)
            } else {
                Ok(Default::default())
            }
        }
    }
}

fn sessions(a: &Args) -> crate::server::SessionPolicy {
    crate::server::SessionPolicy {
        secure: a.https_proxy || a.tls_cert.is_some(),
        ..Default::default()
    }
}

fn start(server: Server, addr: SocketAddr, tls: Option<Tls>) -> Result<(), String> {
    let scheme = if tls.is_some() { "https" } else { "http" };
    if tls.is_none() && !addr.ip().is_loopback() {
        log::warn!(
            "serving plain HTTP on {addr}: passwords and tokens cross the network unencrypted. \
             Use --tls-cert and --tls-key, or put the server behind an HTTPS proxy."
        );
    }
    let server = Arc::new(server);
    let router = crate::app(server.clone());
    runtime()
        .block_on(async move {
            reload_on_hangup(server.clone());
            crate::run_until(
                router,
                addr,
                tls,
                |a| {
                    println!("Patina server on {scheme}://{a}");
                },
                server.stopped(),
            )
            .await
        })
        .map_err(|e| format!("server error: {e}"))
}

/// `kill -HUP`: read the theme's templates and `landing.md` again.
fn reload_on_hangup(server: Arc<Server>) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut hup) = signal(SignalKind::hangup()) else {
            return;
        };
        tokio::spawn(async move {
            while hup.recv().await.is_some() {
                match server.site.reload() {
                    Ok(()) => log::info!("theme reloaded"),
                    Err(e) => log::error!("theme not reloaded, the old one stays: {e}"),
                }
            }
        });
    }
    #[cfg(not(unix))]
    let _ = server;
}

/// `patina-server theme init DIR` and `theme check`.
fn theme(a: &Args, rest: &[String]) -> Result<(), String> {
    match rest.first().map(String::as_str) {
        Some("init") => {
            let dir = PathBuf::from(rest.get(1).ok_or("theme init needs a folder")?);
            theme_init(&dir)?;
            println!(
                "Wrote a theme to {d}. Point [site] theme_dir at it in server.toml, then edit \
                 landing.md, custom.css, the images and templates/ (delete any template you \
                 do not change, so it keeps up with Patina's). To ask everyone to accept terms \
                 of use, edit terms.md and set [site.terms] version.",
                d = dir.display()
            );
            Ok(())
        }
        Some("check") => {
            let file = match (&a.config, &a.data) {
                (Some(f), _) => crate::oidc::ServerFile::load(f)?,
                (None, Some(d)) => settings(a, d)?,
                (None, None) => return Err("theme check needs --config FILE or --data DIR".into()),
            };
            let cfg = Config {
                site: file.site,
                auth: file.auth,
                ..Default::default()
            };
            for m in &cfg.site.sign_in.order {
                if m != "password" && !cfg.auth.oidc.iter().any(|p| &p.id == m) {
                    return Err(format!(
                        "[site.sign_in] order: {m:?} is not \"password\" or an [[auth.oidc]] id"
                    ));
                }
            }
            let site = crate::site::Site::new(cfg.site, false)?;
            let problems = site.check();
            if problems.is_empty() {
                println!("The theme is fine: every page renders.");
                Ok(())
            } else {
                Err(problems.join("\n"))
            }
        }
        _ => Err(SERVER_USAGE.into()),
    }
}

/// Write the built-in templates, images and landing text to `dir`, and a
/// `custom.css` that shows the colours to change. Never overwrites.
fn theme_init(dir: &std::path::Path) -> Result<(), String> {
    let mut files: Vec<(PathBuf, Vec<u8>)> = crate::site::TEMPLATES
        .iter()
        .map(|(n, t)| (dir.join("templates").join(n), t.as_bytes().to_vec()))
        .collect();
    for (n, b) in crate::site::FILES {
        if matches!(*n, "logo.svg" | "favicon.svg") {
            files.push((dir.join(n), b.to_vec()));
        }
    }
    files.push((
        dir.join("landing.md"),
        crate::site::LANDING.as_bytes().to_vec(),
    ));
    files.push((dir.join("custom.css"), CUSTOM_CSS.as_bytes().to_vec()));
    files.push((dir.join("terms.md"), crate::site::TERMS.as_bytes().to_vec()));
    if let Some((p, _)) = files.iter().find(|(p, _)| p.exists()) {
        return Err(format!(
            "{} already exists; choose an empty folder",
            p.display()
        ));
    }
    for (p, b) in files {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&p, b).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

const CUSTOM_CSS: &str = "/* Loaded after Patina's own stylesheet (served at /theme/patina.css).
   Change any of these, or add your own rules. [site] accent sets --accent too. */
:root {
  /* --accent: #2f7d6d; */
  /* --radius: 10px; */
  /* --font: system-ui, sans-serif; */
}
";

/// `patina-server ...`. Returns the process exit code.
pub fn server_main(args: Vec<String>) -> i32 {
    match server(args) {
        Ok(()) => 0,
        Err(m) => {
            eprintln!("{m}");
            2
        }
    }
}

fn server(args: Vec<String>) -> Result<(), String> {
    // The worker has options of its own.
    if args.first().map(String::as_str) == Some("worker") {
        return crate::worker::main(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("compute") {
        return crate::compute_check::main(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("pack-tiles") {
        if args.iter().any(|a| a == "-h" || a == "--help") {
            println!("{}", crate::packs::USAGE);
            return Ok(());
        }
        return crate::packs::main(&args[1..]);
    }
    let training = match args.first().map(String::as_str) {
        Some("training-set") => Some((
            crate::training::SET_USAGE,
            crate::training::set as fn(&_) -> _,
        )),
        Some("training-tiles") => Some((
            crate::training::TILES_USAGE,
            crate::training::tiles as fn(&_) -> _,
        )),
        _ => None,
    };
    if let Some((usage, run)) = training {
        if args.iter().any(|a| a == "-h" || a == "--help") {
            println!("{usage}");
            return Ok(());
        }
        return run(&args[1..]);
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        if args.iter().any(|a| a == "publish-static") {
            println!("{}", crate::publish::USAGE);
        } else {
            println!("{SERVER_USAGE}");
        }
        return Ok(());
    }
    let a = parse(args)?;
    if a.rest.first().map(String::as_str) == Some("theme") {
        return theme(&a, &a.rest[1..]);
    }
    if a.rest.first().map(String::as_str) == Some("openapi") {
        print!("{}", crate::openapi::spec_json());
        return Ok(());
    }
    let addr = a.addr.unwrap_or_else(|| ([127, 0, 0, 1], 7171).into());
    if a.rest.first().map(String::as_str) == Some("tiles-only") {
        return crate::tiles_only::main(addr);
    }
    let Some(data) = a.data.clone() else {
        // The Phase 1 prototype: slide files, open to anyone.
        let slides = open_slides(&a, &a.rest)?;
        if slides.ids().next().is_none() {
            return Err(SERVER_USAGE.into());
        }
        for id in slides.ids() {
            println!("http://{addr}/slides/{id}");
        }
        return runtime()
            .block_on(crate::serve(slides, addr))
            .map_err(|e| format!("server error: {e}"));
    };
    if matches!(
        a.rest.first().map(String::as_str),
        Some("user" | "group" | "ai")
    ) {
        let stores = settings(&a, &data)?.database.open(&data);
        let db = stores.and_then(|s| s.db()).map_err(|e| e.to_string())?;
        return crate::sync::wait(admin(db, &a.rest));
    }
    if a.rest.first().map(String::as_str) == Some("access-log") {
        let file = settings(&a, &data)?;
        if file.database.backend == Backend::Sqlite {
            return access_log(&data, &a.rest[1..]);
        }
        let stores = file.database.open(&data);
        let log = stores.and_then(|s| s.access_log(&file.access_log));
        return print_access(&log.map_err(|e| e.to_string())?, &a.rest[1..]);
    }
    if a.rest.first().map(String::as_str) == Some("models") {
        return models(
            &a.models.clone().unwrap_or_else(|| data.join("models")),
            &a.rest[1..],
        );
    }
    let publishing = a.rest.first().map(String::as_str) == Some("publish-static");
    let mut file = settings(&a, &data)?;
    patina_slide::locations::set(file.locations()?);
    // One name for the server: `--name` and `[site] name` default to
    // each other, so the pages and the apps agree unless both are set.
    let name = a
        .name
        .clone()
        .or_else(|| file.site.name.clone())
        .unwrap_or_else(|| "Patina server".into());
    if file.site.name.is_none() {
        file.site.name = a.name.clone();
    }
    let about_phi_mode = a.rest.first().map(String::as_str) == Some("phi-mode");
    let phi_mode = file.server.phi_mode;
    let mut cfg = Config {
        data_dir: data.clone(),
        name,
        slide_roots: a.slides_roots.clone(),
        single_user: None,
        open_slides: if publishing || about_phi_mode {
            Slides::default()
        } else {
            open_slides(&a, &a.rest)?
        },
        web_dir: web_dir(&a)?,
        docs_dir: docs_dir(&a)?,
        sessions: sessions(&a),
        public_url: file.server.public_url,
        auth: file.auth,
        models_dir: a.models.clone(),
        analysis_workers: a.workers,
        phi: file.phi,
        site: file.site,
        theme_dev: a.theme_dev,
        slides: file.slides,
        limits: file.limits,
        guests: file.guests,
        trusted_proxy: file.server.trusted_proxy,
        proxy_secret_file: file.server.proxy_secret_file,
        read_only: file.server.read_only,
        jobs: file.jobs,
        dicom: file.dicom,
        access_log: file.access_log,
        agents: file.agents,
        sharing: file.sharing,
        database: file.database,
        phi_mode: false,
    };
    if let Some(m) = cfg.auth.idle_minutes {
        cfg.sessions.idle_secs = m * 60;
    }
    if phi_mode || about_phi_mode {
        crate::phi_mode::apply(&mut cfg);
        let problems = crate::phi_mode::problems(&cfg);
        if about_phi_mode {
            println!("PHI mode is {}.\n", if phi_mode { "on" } else { "off" });
            println!("With [server] phi_mode = true:");
            for p in crate::phi_mode::PROTECTIONS {
                println!("- {p}");
            }
        }
        if !problems.is_empty() {
            return Err(format!(
                "\nPHI mode cannot start until this is set:\n- {}",
                problems.join("\n- ")
            ));
        }
        if about_phi_mode {
            println!("\nNothing PHI mode needs is missing.");
            return Ok(());
        }
        if publishing {
            return Err("publish-static makes slides public, so PHI mode refuses it".into());
        }
    }
    for p in &cfg.auth.oidc {
        println!("Single sign-on: {} ({})", p.id, p.issuer);
    }
    let server = Server::new(cfg).map_err(|e| e.to_string())?;
    if publishing {
        return crate::publish::main(Arc::new(server), &a.rest[1..]);
    }
    if phi_mode {
        let ended = crate::sync::wait(server.db.end_endless_tokens()).map_err(|e| e.to_string())?;
        if ended > 0 {
            println!("PHI mode: ended {ended} sign-ins that had no end");
        }
        println!("PHI mode is on");
        log::warn!(
            "PHI mode: Patina cannot tell whether the disk under {} is encrypted, or whether it is backed up",
            data.display()
        );
    }
    log_models(&server);
    if crate::sync::wait(server.db.user_count()).map_err(|e| e.to_string())? == 0 {
        eprintln!(
            "No accounts yet. Add an administrator with:\n  patina-server --data {} user add LOGIN --admin",
            data.display()
        );
    }
    start(server, addr, tls(&a)?)
}

/// Patina's settings folder, as the desktop app finds it:
/// `PATINA_CONFIG_DIR`, or the platform's usual place.
pub fn default_config_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("PATINA_CONFIG_DIR") {
        return Some(PathBuf::from(d));
    }
    crate::local::platform_config_dir()
}

/// The local server's default address.
pub const LOCAL_ADDR: ([u8; 4], u16) = crate::local::ADDR;

/// `patina serve ...`. Returns the process exit code.
pub fn serve_main(args: Vec<String>) -> i32 {
    match serve(args) {
        Ok(()) => 0,
        Err(m) => {
            eprintln!("{m}");
            2
        }
    }
}

/// A new sign-in link from a `patina serve` already running at `addr` with
/// this data folder; `None` when nothing answers there.
fn running_server_link(data: &std::path::Path, addr: SocketAddr) -> Result<Option<String>, String> {
    let Ok(token) = std::fs::read_to_string(data.join("local-token")) else {
        return Ok(None);
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(5)))
        .http_status_as_error(false)
        .build()
        .into();
    let base = format!("http://{addr}");
    let reply = agent
        .post(format!("{base}/api/v1/auth/sign-in-link"))
        .header("authorization", format!("Bearer {}", token.trim()))
        .send_empty();
    let mut reply = match reply {
        Ok(r) => r,
        // Nothing listening: start a server.
        Err(_) => return Ok(None),
    };
    if !reply.status().is_success() {
        return Err(format!(
            "{addr} is in use, and it did not give a sign-in link ({}). Is another server running with a different --data folder? Pass --addr to use another port.",
            reply.status()
        ));
    }
    let text = reply
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("{addr}: {e}"))?;
    let body: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{addr}: {e}"))?;
    let path = body["path"]
        .as_str()
        .ok_or("the running server sent no link")?;
    Ok(Some(format!("{base}{path}")))
}

/// The one account of a `patina serve` server: this computer's user.
fn local_login() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .map(|u| {
            u.chars()
                .filter(|c| c.is_alphanumeric() || "._-".contains(*c))
                .collect::<String>()
        })
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| "me".into())
}

const LOCAL_AI_USAGE: &str = "Usage:
  patina ai list                              the AI connections approved on this computer
  patina ai approve NAME --service WHAT --agreement WHICH --approved-by WHO
                         [--note TEXT] [--until DATE]
  patina ai token ID [--days N]               a token for one, shown once (default 90 days)
  patina ai end ID                            end an approval; its tokens stop at once

Which slides need an approved AI is set under [agents] in server/server.toml
in Patina's settings folder. See docs/ai-approval.md.";

/// `patina ai`: AI connections approved on this computer, for the desktop
/// app and for `patina serve`, whose data folder is `data`.
pub fn local_ai(data: &std::path::Path, args: &[String]) -> Result<(), String> {
    let mut rest = vec!["ai".to_owned()];
    rest.extend_from_slice(args);
    match args.first().map(String::as_str) {
        Some("list" | "approve") => {}
        Some("end" | "token") if args.len() > 1 => {}
        _ => return Err(LOCAL_AI_USAGE.into()),
    }
    if args[0] == "token" {
        // The app may be used without its server ever having run.
        let login = local_login();
        let db = Db::open(data).map_err(|e| e.to_string())?;
        match crate::sync::wait(db.user_by_login(&login)) {
            Ok(_) => {}
            Err(patina_core::PatinaError::NotFound(_)) => {
                crate::sync::wait(db.create_user(&login, &login, None, true))
                    .map_err(|e| e.to_string())?;
            }
            Err(e) => return Err(e.to_string()),
        }
        rest.insert(3, login);
    }
    let db = Db::open(data).map_err(|e| e.to_string())?;
    crate::sync::wait(admin(db, &rest))
}

fn serve(args: Vec<String>) -> Result<(), String> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{SERVE_USAGE}");
        return Ok(());
    }
    crate::local::own_session();
    let raw_args = args.clone();
    let a = parse(args)?;
    if !a.rest.is_empty() {
        return Err(format!("unexpected {}\n\n{SERVE_USAGE}", a.rest.join(" ")));
    }
    let data = a
        .data
        .clone()
        .or_else(|| default_config_dir().map(|d| d.join("server")))
        .ok_or("no settings folder: pass --data DIR")?;
    let login = local_login();
    // The settings folder's server: 7272, or a profile's own port. A
    // --data folder keeps 7272 unless --addr says otherwise.
    let addr = a.addr.unwrap_or_else(|| match a.data {
        None => crate::local::addr_for(&data),
        Some(_) => LOCAL_ADDR.into(),
    });
    if a.stop {
        return match crate::local::stop(&data, addr)? {
            true => {
                println!("Stopped the Patina server on {addr}.");
                Ok(())
            }
            false => {
                println!("No Patina server is running on {addr}.");
                Ok(())
            }
        };
    }
    if a.background {
        if a.tls_cert.is_some() {
            return Err(
                "--background serves plain HTTP on this computer; leave out --tls-cert".into(),
            );
        }
        let exe = std::env::current_exe().map_err(|e| format!("this program: {e}"))?;
        match crate::local::probe(&data, addr) {
            crate::local::Probe::Running => println!("Patina is already running on {addr}."),
            crate::local::Probe::Other(m) => return Err(m),
            crate::local::Probe::Nothing => {
                let rest: Vec<String> = raw_args
                    .iter()
                    .filter(|x| *x != "--background")
                    .cloned()
                    .collect();
                crate::local::start_background(
                    &exe,
                    &data,
                    addr,
                    &rest,
                    std::time::Duration::from_secs(15),
                )?;
                println!(
                    "Patina is running in the background on http://{addr} (output in {}). Stop it with `patina serve --stop`.",
                    data.join(crate::local::LOG).display()
                );
            }
        }
        println!(
            "For agents (Claude Code): {}",
            crate::local::mcp_command(&data, addr)
        );
        return Ok(());
    }
    // Already running? Then this is how to get a new sign-in link: the
    // account has no password, and links work once for 10 minutes.
    if a.tls_cert.is_none()
        && let Some(link) = running_server_link(&data, addr)?
    {
        println!("Patina is already running on {addr}.");
        println!("Open Patina in a browser: {link}");
        return Ok(());
    }
    let (local, why) = crate::agents::Local::load(&data);
    if let Some(e) = why {
        log::error!("{e}; only approved AI connections see slides that may hold patient data");
    }
    let cfg = Config {
        agents: local.config,
        data_dir: data.clone(),
        name: "This computer's server".into(),
        slide_roots: a.slides_roots.clone(),
        single_user: Some(login.clone()),
        open_slides: open_slides(&a, &[])?,
        web_dir: web_dir(&a)?,
        docs_dir: docs_dir(&a)?,
        sessions: sessions(&a),
        theme_dev: a.theme_dev,
        // The desktop app's models, so nothing is downloaded twice.
        models_dir: a.models.clone().or_else(patina_analysis::user_model_dir),
        analysis_workers: a.workers,
        ..Default::default()
    };
    let has_web = cfg.web_dir.is_some();
    let server = Server::new(cfg).map_err(|e| e.to_string())?;
    log_models(&server);
    // The desktop app's own server (its data folder) may open the app for
    // agents: this program is the app, and it joins this server.
    if default_config_dir().is_some_and(|d| d.join("server") == data)
        && std::env::var_os("PATINA_NO_APP_LAUNCH").is_none()
    {
        server.viewers.set_launcher(std::env::current_exe().ok());
    }
    crate::sync::wait(server.setup_single_user(&login)).map_err(|e| e.to_string())?;
    let token_file = data.join(crate::local::MCP_TOKEN);
    println!(
        "Signed in as {login}. Agents' token in {}",
        token_file.display()
    );
    let scheme = if a.tls_cert.is_some() {
        "https"
    } else {
        "http"
    };
    println!(
        "For agents (Claude Code): claude mcp add --transport http patina-server {scheme}://{addr}/mcp \
         --header \"Authorization: Bearer $(cat '{}')\"",
        token_file.display()
    );
    if has_web {
        // One-time, short-lived: the account has no password to type.
        let code = crate::sync::wait(server.sign_in_code(&login)).map_err(|e| e.to_string())?;
        println!("Open Patina in a browser: {scheme}://{addr}/app/#sign-in={code}");
        println!(
            "The link works once, for 10 minutes. For another, run `patina serve` again in a new terminal."
        );
    }
    start(server, addr, tls(&a)?)
}
