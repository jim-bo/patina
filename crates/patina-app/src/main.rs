//! `patina [SLIDE | URL] [--demo] [--zoom F] [--brightness B] [--contrast C]
//! [--gamma G] [--no-panel] [--bench] [--screenshot OUT.png]`

#[cfg(not(target_arch = "wasm32"))]
const USAGE: &str = "Usage: patina [SLIDE | URL] [options]
       patina serve [--help]   run a Patina server on this computer (one account)
       patina catalog [--help] public datasets: list, resolve to a lock file, fetch,
                               keep a local copy
       patina phi [--help]     check slides for PHI (metadata, file names, label images)
       patina cohort [--help]  run a cohort study: tumour features on CT, survival,
                               immune cells
       patina predict [--help] run a study that predicts an outcome from slides:
                               count the patients, lock the test set
       patina anatomy [--help] outline organs, bones, muscles and vessels on a CT series
       patina ai [--help]      approve AI connections for patient data on this computer
       patina claude-code [--help] add the Claude Code skill (and the optional mirror hook)

  SLIDE                 a slide file (SVS, NDPI, MRXS, Philips TIFF, OME-TIFF, DICOM, ...)
                        or a project file (*.patina), imported into the slide library
  URL                   a slide on a patina-server, e.g. http://127.0.0.1:7171/slides/demo,
                        or a public slide to stream (s3://, gs://), e.g.
                        s3://camelyon-dataset/CAMELYON16/images/normal_001.tif
                        or a dataset's page in the Data catalog, e.g.
                        patina://catalog/acrobat
  --project NAME|FILE   open a project in the slide library by name, or import
                        and open a project file (*.patina)
  --models DIR          also look for analysis models (*.json cards) here
  --demo                open the generated demo slide
  --demo-multiplex      open a generated 6-channel, 16-bit multiplex slide
  --zoom F              start at F times the fit zoom
  --brightness B        start with brightness B (-1 to 1)
  --contrast C          start with contrast C (0 to 4, 1 = unchanged)
  --gamma G             start with gamma G (0.1 to 5, 1 = unchanged)
  --no-panel            start with the side panel hidden
  --panels              start with the side panels open (they start collapsed)
  --bench               pan at full resolution for 8 s and print frame times
  --screenshot OUT.png  save the window once every visible tile has loaded, then quit
  --automation FILE     run automation commands from FILE, then quit (see docs/testing.md)
  --automation-port N   take automation commands on 127.0.0.1:N, one per line, JSON replies
  --mcp                 serve the Model Context Protocol on stdin/stdout (for AI agents)
  --mcp-http [ADDR]     serve the same MCP tools at POST http://ADDR/mcp (default
                        127.0.0.1:7273), with a bearer token in <config dir>/mcp-token;
                        keeps running when clients disconnect
  --headless            no window: render offscreen (with --mcp, --mcp-http or --automation)
  --record-guide ID OUT.gif  play a guided demo (guides/) offscreen and save it as a GIF
  --follow              let agents move the window without asking (Follow starts on)
  --size WxH            headless canvas size in points (default 1280x800)";

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    use patina_app::{StartOptions, ViewerApp};

    // Started by `ssh` to hand out the passphrase of a key Patina made.
    if let Ok(key) = std::env::var(patina_server::cluster::ssh::ASKPASS) {
        let prompt = std::env::args().nth(1).unwrap_or_default();
        std::process::exit(patina_app::clusters::askpass(&key, &prompt));
    }

    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu=warn,naga=warn"),
    )
    .init();

    // Storage locations (`loc://`) set up in storage.toml in the settings
    // folder, for the app and for `patina serve` alike.
    if let Some(f) = patina_app::default_config_dir()
        .map(|d| d.join("storage.toml"))
        .filter(|f| f.is_file())
    {
        match patina_slide::locations::load_file(&f) {
            Ok(l) => patina_slide::locations::set(l),
            Err(e) => log::warn!("{e}"),
        }
    }

    // `patina serve`: the optional server, with one account, on this
    // computer. Same code as `patina-server`.
    if std::env::args().nth(1).as_deref() == Some("serve") {
        std::process::exit(patina_server::cli::serve_main(
            std::env::args().skip(2).collect(),
        ));
    }

    // Datasets that need the person's own account (never for `serve`).
    if std::env::args().nth(1).as_deref() == Some("catalog") {
        patina_app::own_account::start(true);
    }

    // `patina catalog add`: a public dataset into a server project.
    if std::env::args().nth(1).as_deref() == Some("catalog")
        && std::env::args().nth(2).as_deref() == Some("add")
    {
        std::process::exit(patina_app::catalog_add::main(
            std::env::args().skip(3).collect(),
        ));
    }

    // `patina catalog`: public datasets (list, show, resolve, fetch, keep).
    if std::env::args().nth(1).as_deref() == Some("catalog") {
        std::process::exit(patina_catalog::cli::main_in(
            std::env::args().skip(2).collect(),
            patina_app::default_config_dir().as_deref(),
        ));
    }

    // `patina claude-code`: the Claude Code kit for agent notes.
    if std::env::args().nth(1).as_deref() == Some("claude-code") {
        std::process::exit(patina_app::claude_kit::main(
            std::env::args().skip(2).collect(),
        ));
    }

    // `patina access-log`: who opened, exported or changed what here.
    if std::env::args().nth(1).as_deref() == Some("access-log") {
        let args: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(patina_app::access::main(&args));
    }

    // `patina ai`: AI connections approved for patient data here.
    if std::env::args().nth(1).as_deref() == Some("ai") {
        let args: Vec<String> = std::env::args().skip(2).collect();
        let r = patina_app::default_config_dir()
            .ok_or_else(|| "no settings folder".to_owned())
            .and_then(|d| patina_server::cli::local_ai(&d.join("server"), &args));
        std::process::exit(match r {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                2
            }
        });
    }

    // `patina phi`: the local PHI check (Phase 10a).
    if std::env::args().nth(1).as_deref() == Some("phi") {
        std::process::exit(patina_phi::cli::main(std::env::args().skip(2).collect()));
    }

    // `patina cohort`: a study of many patients' scans.
    if std::env::args().nth(1).as_deref() == Some("cohort") {
        std::process::exit(patina_cohort::cli::main(std::env::args().skip(2).collect()));
    }

    // `patina predict`: an outcome learned from slides.
    if std::env::args().nth(1).as_deref() == Some("predict") {
        std::process::exit(patina_predict::cli::main(
            std::env::args().skip(2).collect(),
        ));
    }

    // `patina anatomy`: organs and bones outlined on a CT series.
    if std::env::args().nth(1).as_deref() == Some("anatomy") {
        std::process::exit(patina_anatomy::cli::main(
            std::env::args().skip(2).collect(),
        ));
    }

    let mut opts = StartOptions {
        panels_collapsed: true,
        ..StartOptions::default()
    };
    let mut headless = false;
    let mut follow = false;
    let mut record: Option<(String, std::path::PathBuf)> = None;
    let mut size = [1280.0f32, 800.0];
    let mut adjust = patina_core::DisplayAdjust::default();
    let mut args = std::env::args_os().skip(1).peekable();
    let num = |args: &mut dyn Iterator<Item = std::ffi::OsString>, name: &str| -> f64 {
        args.next()
            .and_then(|v| v.to_str()?.parse().ok())
            .unwrap_or_else(|| {
                eprintln!("{name} needs a number\n\n{USAGE}");
                std::process::exit(2);
            })
    };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--demo") => opts.demo = true,
            Some("--project") => {
                let Some(p) = args.next() else {
                    eprintln!("--project needs a project file\n\n{USAGE}");
                    std::process::exit(2);
                };
                opts.project = Some(p.to_string_lossy().into_owned());
            }
            Some("--demo-multiplex") => opts.demo_multiplex = true,
            Some("--models") => {
                let Some(p) = args.next() else {
                    eprintln!("--models needs a folder\n\n{USAGE}");
                    std::process::exit(2);
                };
                opts.models.push(p.into());
            }
            Some("--zoom") => opts.zoom = Some(num(&mut args, "--zoom")),
            Some("--brightness") => adjust.brightness = num(&mut args, "--brightness") as f32,
            Some("--contrast") => adjust.contrast = num(&mut args, "--contrast") as f32,
            Some("--gamma") => adjust.gamma = num(&mut args, "--gamma") as f32,
            Some("--no-panel") => opts.no_panel = true,
            Some("--panels") => opts.panels_collapsed = false,
            Some("--bench") => opts.bench = true,
            Some("--screenshot") => opts.screenshot = args.next().map(Into::into),
            Some("--automation") => {
                let Some(path) = args.next() else {
                    eprintln!("--automation needs a script file\n\n{USAGE}");
                    std::process::exit(2);
                };
                let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
                    eprintln!("{}: {e}", path.to_string_lossy());
                    std::process::exit(2);
                });
                match patina_app::parse_script(&text) {
                    Ok(mut cmds) => {
                        // A script always ends by quitting.
                        cmds.push(patina_app::AutomationCmd::Quit);
                        opts.script = cmds;
                    }
                    Err(e) => {
                        eprintln!("{}: {e}", path.to_string_lossy());
                        std::process::exit(2);
                    }
                }
            }
            Some("--mcp") => opts.mcp = true,
            Some("--mcp-http") => {
                // ADDR is optional: take the next argument only if it is one.
                let given = args
                    .peek()
                    .and_then(|v| v.to_str())
                    .map(str::to_owned)
                    .filter(|v| !v.starts_with('-') && parse_mcp_addr(v).is_some());
                if given.is_some() {
                    args.next();
                }
                let v = given.as_deref().unwrap_or(patina_app::mcp::HTTP_DEFAULT);
                opts.mcp_http = Some(parse_mcp_addr(v).unwrap_or_else(|| {
                    eprintln!("--mcp-http needs an address like 127.0.0.1:7273\n\n{USAGE}");
                    std::process::exit(2);
                }));
            }
            Some("--headless") => headless = true,
            Some("--follow") => follow = true,
            Some("--record-guide") => match (args.next(), args.next()) {
                (Some(id), Some(out)) => {
                    record = Some((id.to_string_lossy().into_owned(), out.into()));
                }
                _ => {
                    eprintln!("--record-guide needs a demo's id and a .gif file");
                    std::process::exit(2);
                }
            },
            Some("--size") => {
                let v = args
                    .next()
                    .and_then(|v| v.into_string().ok())
                    .unwrap_or_default();
                let parsed = v
                    .split_once('x')
                    .and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]));
                size = parsed.unwrap_or_else(|| {
                    eprintln!("--size needs WIDTHxHEIGHT\n\n{USAGE}");
                    std::process::exit(2);
                });
            }
            Some("--automation-port") => {
                opts.automation_port = Some(num(&mut args, "--automation-port") as u16);
            }
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return Ok(());
            }
            // A Linux desktop hands over a file as `file://`, since Patina also
            // takes links.
            _ => opts.target = Some(patina_project::qupath::uri_to_path(&arg.to_string_lossy())),
        }
    }
    opts.adjust = Some(adjust);
    // With someone at the window, agents ask before they move it or do what
    // can't be undone. The automation port drives tests.
    opts.attended = !headless && opts.automation_port.is_none();
    opts.agents_ask = opts.attended && !follow;
    opts.config_dir = patina_app::default_config_dir();

    #[cfg(feature = "headless")]
    if let Some((id, out)) = record {
        if let Err(e) = patina_app::record_guide(&id, &out, size) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(not(feature = "headless"))]
    if record.is_some() {
        eprintln!("this build cannot record (the `headless` feature is off)");
        std::process::exit(2);
    }

    if headless {
        opts.headless = true;
        #[cfg(feature = "headless")]
        {
            if let Err(e) = patina_app::run_headless(opts, size) {
                eprintln!("headless: {e}");
                std::process::exit(1);
            }
            if patina_app::automation_failed() {
                std::process::exit(1);
            }
            return Ok(());
        }
        #[cfg(not(feature = "headless"))]
        {
            let _ = size;
            eprintln!("this build has no headless support (the `headless` feature is off)");
            std::process::exit(2);
        }
    }

    let title = match patina_app::profile_name() {
        Some(p) => format!("Patina ({p})"),
        None => "Patina".into(),
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([720.0, 480.0])
        .with_drag_and_drop(true);
    // Without one, eframe puts its own icon in the Dock and the task bar.
    match eframe::icon_data::from_png_bytes(patina_app::APP_ICON) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(e) => log::warn!("the app icon: {e}"),
    }
    // On the Mac: the content runs up under a transparent title bar, where
    // Patina draws its own toolbar around the traffic lights, and the menus
    // go to the system menu bar.
    if cfg!(target_os = "macos") {
        opts.mac_chrome = true;
        opts.mac_native = true;
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false);
    }
    let native = eframe::NativeOptions {
        viewport,
        // Window size and position come back as they were left, except
        // for runs that measure or capture the window.
        persist_window: !opts.bench && opts.screenshot.is_none() && opts.script.is_empty(),
        // The tile renderer draws inside egui's render pass and assumes
        // these defaults: wgpu, no MSAA, no depth buffer.
        renderer: eframe::Renderer::Wgpu,
        multisampling: 0,
        depth_buffer: 0,
        ..Default::default()
    };
    let mut native = native;
    if opts.bench {
        // --bench measures how fast frames can be made, not the display rate.
        native.wgpu_options.surface.present_mode = egui_wgpu::wgpu::PresentMode::AutoNoVsync;
    }
    let app_creator: eframe::AppCreator<'_> =
        Box::new(move |cc| Ok(Box::new(ViewerApp::new(cc, opts))));
    #[cfg(target_os = "macos")]
    {
        // The event loop is built here rather than by eframe so that,
        // before it runs, winit's stock menu is left out (Patina installs
        // its own) and files opened from Finder are caught.
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event()
            .with_default_menu(false)
            .build()?;
        if !patina_app::install_open_files_handler() {
            log::warn!("files opened from Finder will not reach Patina");
        }
        let mut app = eframe::create_native("Patina", native, app_creator, &event_loop);
        event_loop.run_app(&mut app)?;
    }
    #[cfg(not(target_os = "macos"))]
    eframe::run_native("Patina", native, app_creator)?;
    if patina_app::automation_failed() {
        std::process::exit(1);
    }
    Ok(())
}

/// `--mcp-http` ADDR: `HOST:PORT`, or a bare port on 127.0.0.1.
#[cfg(not(target_arch = "wasm32"))]
fn parse_mcp_addr(v: &str) -> Option<std::net::SocketAddr> {
    use std::net::ToSocketAddrs;
    if let Ok(port) = v.parse::<u16>() {
        return Some(std::net::SocketAddr::from(([127, 0, 0, 1], port)));
    }
    if !v.contains(':') {
        return None;
    }
    v.to_socket_addrs().ok()?.next()
}

/// The browser build (`trunk build` in this crate; see web/index.html).
#[cfg(target_arch = "wasm32")]
fn main() {
    patina_app::web::start();
}
