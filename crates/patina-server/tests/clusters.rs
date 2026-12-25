//! Runs on a Slurm cluster over SSH (`src/cluster/`), as the desktop app
//! starts them: against the test cluster of `scripts/slurm-test-cluster.sh`
//! and an SSH server this test starts, when `PATINA_TEST_SLURM` is set.
//!
//! One test, in its own binary, because where `ssh` is taken from holds for
//! the whole process.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use patina_core::Region;
use patina_core::project::Slide;
use patina_server::cluster::runs::{Made, Order, Ready, Run, Runs, SlideState, State};
use patina_server::cluster::ssh::{self, Trouble};
use patina_server::cluster::{Cluster, FolderMap, key_name, new_key};
use patina_server::governance::Class;
use serde_json::json;

/// An SSH server on this computer that lets one key in.
struct Sshd {
    dir: PathBuf,
    port: u16,
    child: Option<Child>,
}

impl Sshd {
    fn new(dir: &Path) -> Self {
        std::fs::create_dir_all(dir).unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        ssh::make_key(&ssh::Key {
            file: dir.join("host"),
            askpass: None,
        })
        .unwrap();
        let d = dir.display();
        let config = format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {d}/host\nPidFile none\nUsePAM no\n\
             StrictModes no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
             PermitRootLogin yes\nAuthorizedKeysFile {d}/authorized_keys\n"
        );
        std::fs::write(dir.join("sshd_config"), config).unwrap();
        Self {
            dir: dir.to_owned(),
            port,
            child: None,
        }
    }

    fn start(&mut self) {
        // Root's server wants this folder; anyone else's does without.
        let _ = std::fs::create_dir_all("/run/sshd");
        let child = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(self.dir.join("sshd_config"))
            .stderr(std::fs::File::create(self.dir.join("log")).unwrap())
            .spawn()
            .unwrap();
        self.child = Some(child);
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the SSH server did not start");
    }

    /// The server and every connection to it, as when a VPN goes.
    fn stop(&mut self) {
        let Some(mut c) = self.child.take() else {
            return;
        };
        let _ = c.kill();
        let _ = c.wait();
        let open = format!("[s]shd.*{}|[s]sh .*{}", self.dir.display(), self.port);
        let _ = Command::new("pkill").args(["-9", "-f", &open]).status();
        // The sessions themselves carry no such name; the shared client does.
        let _ = Command::new("pkill")
            .args(["-9", "-f", "ssh: /tmp/patina-.*mux"])
            .status();
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        self.stop();
    }
}

fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A light slide with dark round nuclei every 32 pixels.
fn svs(path: &Path) {
    use patina_phi::synth::{Page, Tag, aperio_description, write_tiff};
    let w = 1024u32;
    let mut rgb = vec![235u8; (w * w * 3) as usize];
    for y in 0..w {
        for x in 0..w {
            let (dx, dy) = ((x % 32) as i32 - 16, (y % 32) as i32 - 16);
            if dx * dx + dy * dy <= 64 {
                let i = ((y * w + x) * 3) as usize;
                rgb[i..i + 3].copy_from_slice(&[60, 40, 120]);
            }
        }
    }
    let page = Page {
        width: w,
        height: w,
        rgb,
        tags: vec![Tag::Ascii(270, aperio_description(&[("MPP", "0.5")]))],
        tile: Some(256),
    };
    write_tiff(path, &[page]).unwrap();
}

fn slide(id: &str, uri: &str) -> Slide {
    Slide {
        id: id.into(),
        name: format!("Jane {id}"),
        uri: uri.into(),
        ..Slide::default()
    }
}

fn detect(slides: Vec<Slide>, region: Option<Region>) -> Order {
    Order {
        step: "detect".into(),
        detector: Some("nuclei-threshold".into()),
        params: json!({}),
        region,
        project: "library".into(),
        slides,
    }
}

fn get(runs: &Runs, id: &str) -> Run {
    runs.list().into_iter().find(|r| r.id == id).unwrap()
}

fn until(runs: &Runs, id: &str, what: &str, f: impl Fn(&Run) -> bool) -> Run {
    let began = Instant::now();
    loop {
        let r = get(runs, id);
        if f(&r) {
            return r;
        }
        assert!(
            began.elapsed() < Duration::from_secs(120),
            "{what}: {:?}, {}, {:?}, {:?}",
            r.state,
            r.message,
            r.trouble,
            r.slides.iter().map(|s| &s.state).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Take a run's results as the app does.
fn take(runs: &Runs, id: &str) -> Vec<(Ready, Result<Made, String>)> {
    let mine = runs.ready().into_iter().filter(|r| r.run == id);
    let all: Vec<_> = mine.map(|r| (r.clone(), r.read())).collect();
    for (r, made) in &all {
        let how = made.as_ref().map(|_| "ok".to_owned()).map_err(Clone::clone);
        runs.kept(r, how);
    }
    all
}

#[test]
fn a_run_goes_to_a_cluster_and_comes_back() {
    if std::env::var_os("PATINA_TEST_SLURM").is_none() {
        eprintln!("PATINA_TEST_SLURM is not set: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let mut sshd = Sshd::new(&base.join("sshd"));
    sshd.start();

    // `ssh cluster`, as a person's own configuration would have it.
    let programs = base.join("bin");
    std::fs::create_dir_all(&programs).unwrap();
    let config = base.join("ssh_config");
    let known = base.join("known_hosts");
    std::fs::write(
        &config,
        format!(
            "Host cluster\n HostName 127.0.0.1\n Port {}\n UserKnownHostsFile {}\n\
             GlobalKnownHostsFile /dev/null\n",
            sshd.port,
            known.display()
        ),
    )
    .unwrap();
    script(
        &programs.join("ssh"),
        &format!("#!/bin/sh\nexec ssh -F {} \"$@\"\n", config.display()),
    );
    ssh::programs_in(&programs);

    // A key with a passphrase that only this program tells.
    let askpass = base.join("askpass");
    script(
        &askpass,
        "#!/bin/sh\ncase $PATINA_ASKPASS in test-cluster-*) ;; *) exit 1;; esac\n\
         case $1 in *assphrase*) echo 'open sesame';; *) exit 1;; esac\n",
    );
    let settings = base.join("settings");
    let key = new_key(&settings, "Test cluster").unwrap();
    ssh::make_key(&ssh::Key {
        askpass: Some((askpass.clone(), key_name(&key))),
        file: key.clone(),
    })
    .unwrap();
    let private = std::fs::read_to_string(&key).unwrap();
    assert!(private.contains("PRIVATE KEY"));
    let open = Command::new("ssh-keygen")
        .args(["-y", "-P", "", "-f"])
        .arg(&key)
        .stderr(Stdio::null())
        .output()
        .unwrap();
    assert!(!open.status.success(), "the key opens without a passphrase");

    let there = base.join("on the cluster");
    let exe = env!("CARGO_BIN_EXE_patina-server");
    let mut cluster = Cluster {
        name: "Test cluster".into(),
        host: "cluster".into(),
        key: Some(key.clone()),
        passphrase: true,
        folder: there.display().to_string(),
        program: exe.into(),
        models: String::new(),
        sbatch: "--cpus-per-task 1 --mem 500".into(),
        ..Cluster::default()
    };
    cluster.allows.class = Class::Identified;
    let stop = AtomicBool::new(false);

    // A host nobody confirmed, and a key it does not know: a person's to
    // solve, and never by saying yes for them.
    let e = cluster.test(Some(&askpass), &stop).unwrap_err();
    assert!(
        matches!(&e, Trouble::Refused(w) if w.contains("does not know")),
        "{e}"
    );
    assert!(!known.exists());
    let host = std::fs::read_to_string(sshd.dir.join("host.pub")).unwrap();
    std::fs::write(&known, format!("[127.0.0.1]:{} {host}", sshd.port)).unwrap();
    let e = cluster.test(Some(&askpass), &stop).unwrap_err();
    assert!(
        matches!(&e, Trouble::Refused(w) if w.contains("public half")),
        "{e}"
    );

    let line = ssh::public_line(&key).unwrap();
    std::fs::write(sshd.dir.join("authorized_keys"), line + "\n").unwrap();
    let r = cluster.test(Some(&askpass), &stop).unwrap();
    assert!(r.good, "{:#?}", r.lines);
    let known_there = r.about["detectors"].as_array().unwrap();
    assert!(known_there.iter().any(|d| d["id"] == "nuclei-threshold"));
    // What Slurm says no to is told before any run.
    let wrong = Cluster {
        sbatch: "--partition nowhere".into(),
        ..cluster.clone()
    };
    let r = wrong.test(Some(&askpass), &stop).unwrap();
    assert!(r.lines.iter().any(|(l, ok)| !ok && l.contains("partition")));

    // Copies of slides whose names tell who the patients are, one that both
    // sides see, one that is no slide.
    let slides = base.join("slides");
    std::fs::create_dir_all(slides.join("shared")).unwrap();
    let copy = slides.join("Jane Doe.svs");
    svs(&copy);
    let shared = slides.join("shared/two.svs");
    svs(&shared);
    let broken = slides.join("broken.svs");
    std::fs::write(&broken, vec![7; 3_000_000]).unwrap();
    cluster.folders = vec![FolderMap {
        here: slides.join("shared").display().to_string(),
        there: slides.join("shared").display().to_string(),
    }];
    let runs = Runs::open(&settings, Some(askpass.clone()), || {});
    let path = |p: &Path| p.display().to_string();
    let id = runs
        .start(
            &cluster,
            detect(
                vec![
                    slide("a", &path(&copy)),
                    slide("b", &path(&shared)),
                    slide("c", &path(&broken)),
                ],
                None,
            ),
        )
        .unwrap();
    until(&runs, &id, "submitted", |r| r.slurm.is_some());
    let folder = there.join("runs").join(&id);
    if let Ok(job) = std::fs::read_to_string(folder.join("job.json")) {
        assert!(!job.contains("Jane"), "{job}");
    }
    let r = until(&runs, &id, "finished", |r| r.state.over() && !r.untidy);
    assert_eq!(r.state, State::Done, "{}", r.message);
    assert!(!folder.exists(), "its folder is still there");
    let got = take(&runs, &id);
    let mut cells = Vec::new();
    for (r, made) in &got {
        match (r.slide.as_str(), made) {
            ("a" | "b", Ok(Made::Cells(out))) => {
                assert_eq!(out.run["cluster"], "Test cluster");
                cells.push(out.rows.len());
            }
            ("c", Err(_)) => {}
            (s, _) => panic!("slide {s}"),
        }
    }
    assert!(
        cells.len() == 2 && cells[0] > 500 && cells[0] == cells[1],
        "{cells:?}"
    );
    let r = get(&runs, &id);
    assert!(r.message.contains("1 of 3"), "{}", r.message);
    assert_eq!(r.slides[0].state, SlideState::Kept("ok".into()));

    // The connection goes while the job runs, and the app is closed and
    // opened again before it is back: the job goes on, and once.
    let slow = base.join("slow");
    script(
        &slow,
        &format!(
            "#!/bin/sh\necho x >> '{}/starts'\nsleep 12\nexec '{exe}' \"$@\"\n",
            path(base)
        ),
    );
    let mut far = cluster.clone();
    far.program = path(&slow);
    let region = Region::rect(0.0, 0.0, 300.0, 300.0);
    let id = runs
        .start(&far, detect(vec![slide("a", &path(&copy))], Some(region)))
        .unwrap();
    until(&runs, &id, "running", |r| r.state == State::Running);
    sshd.stop();
    let r = until(&runs, &id, "cut off", |r| r.trouble.is_some());
    assert_eq!(r.state, State::Running, "{}", r.message);
    let second = Runs::open(&settings, Some(askpass.clone()), || {});
    let e = second.start(&far, detect(vec![slide("a", &path(&copy))], None));
    assert!(e.unwrap_err().contains("another open Patina"));
    drop(second);
    runs.close();
    let left = Arc::downgrade(&runs);
    drop(runs);
    while left.upgrade().is_some() {
        std::thread::sleep(Duration::from_millis(50));
    }
    sshd.start();
    let runs = Runs::open(&settings, Some(askpass.clone()), || {});
    let r = until(&runs, &id, "back", |r| r.state.over() && !r.untidy);
    assert_eq!(r.state, State::Done, "{}", r.message);
    let got = take(&runs, &id);
    let Ok(Made::Cells(out)) = &got[0].1 else {
        panic!("no cells");
    };
    assert!(!out.rows.is_empty() && out.rows.len() < cells[0]);
    let starts = std::fs::read_to_string(base.join("starts")).unwrap();
    assert_eq!(starts.lines().count(), 1);

    // Cancelled while it runs: gone from Slurm too.
    let id = runs
        .start(&far, detect(vec![slide("a", &path(&copy))], None))
        .unwrap();
    let r = until(&runs, &id, "running", |r| r.state == State::Running);
    runs.cancel(&id).unwrap();
    until(&runs, &id, "tidied", |r| !r.untidy);
    let left = Command::new("squeue")
        .args(["-h", "-j", r.slurm.as_deref().unwrap(), "-t", "R,PD"])
        .output()
        .unwrap();
    assert!(left.stdout.is_empty());
    assert!(!there.join("runs").join(&id).exists());

    // A job that dies says how, and one Slurm refuses says why.
    let mut dies = cluster.clone();
    dies.program = path(&base.join("dies"));
    script(
        &base.join("dies"),
        "#!/bin/sh\necho out of memory; exit 1\n",
    );
    let one = || detect(vec![slide("b", &path(&shared))], None);
    let id = runs.start(&dies, one()).unwrap();
    let r = until(&runs, &id, "dead", |r| r.state.over());
    assert_eq!(r.state, State::Failed);
    assert!(r.message.contains("out of memory"), "{}", r.message);
    let id = runs
        .start(&wrong, detect(vec![slide("p", "patina:demo")], None))
        .unwrap();
    let r = until(&runs, &id, "refused", |r| r.state.over());
    assert!(r.message.contains("partition"), "{}", r.message);

    // Slide QC, on a copy.
    let qc = Order {
        step: "slide_qc".into(),
        detector: None,
        ..detect(vec![slide("a", &path(&copy))], None)
    };
    let id = runs.start(&cluster, qc).unwrap();
    until(&runs, &id, "checked", |r| r.state.over() && !r.untidy);
    assert!(matches!(take(&runs, &id)[0].1, Ok(Made::Qc(_))));

    // Data that may not go there does not.
    cluster.allows.class = Class::Deidentified;
    let e = runs.start(&cluster, one()).unwrap_err();
    assert!(e.contains("identified"), "{e}");
    runs.close();
}
