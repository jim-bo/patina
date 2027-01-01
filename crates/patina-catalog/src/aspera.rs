//! Files of the Cancer Imaging Archive that come only by Aspera.
//!
//! IBM's Aspera sends a file over a protocol of its own, so the archive's
//! web server can't hand these over. Patina doesn't speak it, and ships no
//! IBM software: it runs IBM's open-source `ascli` where that is installed,
//! and `aspera_setup` installs it where the person asks for that.
//!
//! Such a file's address is the dataset's page at the archive, with the
//! package it is in and its path there:
//! `aspera://www.cancerimagingarchive.net/collection/sln-breast/#749/SLN-Breast/a.svs`.
//! The page has a public link to each package, which is looked up when a
//! file is fetched, since the archive renews them.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use base64::Engine;

use crate::fetch::{FetchError, Watch};

/// What to do where `ascli` is not found.
const GET_ASCLI: &str = "the archive sends this dataset only by IBM Aspera, so Patina needs IBM's free ascli program. \
Choose \"Set up Aspera\" on the dataset's page in the Data catalog, or run \"patina catalog set-up-aspera\". \
If you have ascli already, set PATINA_ASCLI to where it is";

/// `aspera://host/page/#749/dir/a.svs` as the page's address, the package's
/// number and the path in it.
pub(crate) fn split(url: &str) -> Option<(String, &str, &str)> {
    let (page, file) = url.strip_prefix("aspera://")?.split_once('#')?;
    let at = file.find('/')?;
    let (package, path) = file.split_at(at);
    (!package.is_empty() && package.bytes().all(|b| b.is_ascii_digit()) && path.len() > 1)
        .then(|| (format!("https://{page}"), package, path))
}

/// The public link to `package` on a dataset's page.
///
/// The archive writes these links in several ways (`/aspera/faspex/public/package`,
/// `/aspera/faspex` or the bare host, some with more parameters after), so only
/// the host and the part that names the package are taken from one.
fn link_in(html: &str, package: &str) -> Option<String> {
    let b64 = base64::engine::general_purpose::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    html.split(['"', '\'']).find_map(|l| {
        let (host, rest) = l.strip_prefix("https://")?.split_once('/')?;
        if !host.starts_with("faspex.") {
            return None;
        }
        let context = rest
            .split_once("context=")?
            .1
            .replace("%3D", "=")
            .replace("%3d", "=");
        let end = context
            .find(|c: char| !c.is_ascii_alphanumeric() && !"+/=".contains(c))
            .unwrap_or(context.len());
        let context = &context[..end];
        let names: serde_json::Value = serde_json::from_slice(&b64.decode(context).ok()?).ok()?;
        (names["package_id"] == package).then(|| {
            let context = context.replace('=', "%3D").replace('+', "%2B");
            format!("https://{host}/aspera/faspex/public/package?context={context}")
        })
    })
}

/// Look up the public link to `package` on the dataset's `page`.
pub(crate) fn link(page: &str, package: &str) -> Result<String, FetchError> {
    let html = crate::resolve::get_text(&crate::resolve::agent(), page, 16 << 20)
        .map_err(FetchError::from_source)?;
    link_in(&html, package).ok_or_else(|| {
        FetchError::File(format!(
            "{page}: the archive no longer gives package {package} there"
        ))
    })
}

/// Fetch `path` of `package` into the folder `hold`, which keeps what came
/// if it is cut short, so the next try goes on from there. Returns the file.
pub(crate) fn fetch(
    page: &str,
    package: &str,
    path: &str,
    hold: &Path,
    w: Watch<'_>,
) -> Result<PathBuf, FetchError> {
    let ascli =
        crate::aspera_setup::find_ascli().ok_or_else(|| FetchError::Disk(GET_ASCLI.into()))?;
    let link = link(page, package)?;
    receive(&ascli, &link, package, path, hold, w)
}

fn receive(
    ascli: &Path,
    link: &str,
    package: &str,
    path: &str,
    hold: &Path,
    w: Watch<'_>,
) -> Result<PathBuf, FetchError> {
    let disk = |e: std::io::Error| FetchError::Disk(format!("{}: {e}", hold.display()));
    std::fs::create_dir_all(hold).map_err(disk)?;
    // The program's own output, kept beside the file: a pipe nobody reads
    // would fill up and stop it.
    let said = hold.join(".ascli.log");
    let log = std::fs::File::create(&said).map_err(disk)?;
    let log2 = log.try_clone().map_err(disk)?;
    let mut cmd = Command::new(ascli);
    cmd.args(["faspex5", "packages", "receive", package])
        .arg(format!("--url={link}"))
        .arg(format!("--sources=@list:|{path}"))
        .arg(format!("--to-folder={}", hold.display()))
        .args(["--progress-bar=no", "--interactive=no"])
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log2);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| FetchError::Network(format!("{}: {e}", ascli.display())))?;
    let mut seen = 0;
    let mut tell = || {
        let now = held(hold);
        if now > seen {
            (w.bytes)(now - seen);
            seen = now;
        }
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => {
                stop(&mut child);
                return Err(FetchError::Network(format!("{}: {e}", ascli.display())));
            }
        }
        if (w.stop)() {
            stop(&mut child);
            return Err(FetchError::Stopped);
        }
        tell();
        std::thread::sleep(Duration::from_millis(200));
    };
    tell();
    let text = std::fs::read(&said).unwrap_or_default();
    let _ = std::fs::remove_file(&said);
    let name = path.rsplit('/').next().unwrap_or(path);
    let file = hold.join(name);
    if status.success() && file.is_file() {
        return Ok(file);
    }
    let text = String::from_utf8_lossy(&text);
    if ["No such file", "not found"]
        .iter()
        .any(|s| text.contains(s))
    {
        return Err(FetchError::File(format!(
            "{name} is no longer at the archive: {}",
            reason(&text)
        )));
    }
    Err(FetchError::Network(format!(
        "Aspera could not fetch {name}: {}. It needs outgoing connections on port 33001, TCP and UDP, which some networks block. Try another network, or ask whoever runs this one to allow it",
        reason(&text)
    )))
}

/// End a program and what it started, such as `ascli` and its transfer.
pub(crate) fn stop(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::TERM);
    }
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(not(any(unix, windows)))]
    let _ = child.kill();
    let _ = child.wait();
}

/// Why it failed, from what `ascli` printed: its first error, without the
/// package's link.
fn reason(said: &str) -> String {
    let lines = || {
        said.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.contains("context="))
    };
    // The transfer program's own words come first: ascli's are its number.
    let error = lines()
        .find_map(|l| l.strip_prefix("ascp: "))
        .or_else(|| lines().find_map(|l| l.strip_prefix("ERRR").or(l.strip_prefix("ERROR"))));
    error
        .or_else(|| lines().next_back())
        .map_or("it gave no reason", |l| {
            l.trim_start_matches([':', ' ']).trim_end_matches('.')
        })
        .chars()
        .take(300)
        .collect()
}

/// Bytes of the file being fetched into `hold`.
pub(crate) fn held(hold: &Path) -> u64 {
    std::fs::read_dir(hold)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| e.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .map(|m| m.len())
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(
            split("aspera://h/collection/sln-breast/#749/SLN-Breast/a b.svs"),
            Some((
                "https://h/collection/sln-breast/".into(),
                "749",
                "/SLN-Breast/a b.svs"
            ))
        );
        for bad in [
            "https://h/a.zip#v/b.tif",
            "aspera://h/p/",
            "aspera://h/p/#749",
            "aspera://h/p/#749/",
            "aspera://h/p/#x/a.svs",
        ] {
            assert_eq!(split(bad), None, "{bad}");
        }
    }

    /// The ways the archive's pages write a link, each to its own package.
    #[test]
    fn a_package_is_found_by_its_number() {
        let link = |before: &str, id: &str, after: &str| {
            let c = base64::engine::general_purpose::STANDARD.encode(format!(
                "{{\"resource\":\"packages\",\"package_id\":\"{id}\"}}"
            ));
            format!("<a href=\"https://faspex.example{before}?context={c}{after}\">Download</a>")
        };
        let page = [
            "<a href=\"https://faspex.example/x\">x</a>".to_owned(),
            link("/aspera/faspex/public/package", "1048", "&redirected=true"),
            link("/aspera/faspex", "1114", ""),
            link("/", "1436", ""),
        ]
        .concat();
        let mut found = std::collections::BTreeSet::new();
        for id in ["1048", "1114", "1436"] {
            let l = link_in(&page, id).unwrap();
            assert!(
                l.starts_with("https://faspex.example/aspera/faspex/public/package?context=ey"),
                "{l}"
            );
            assert!(!l.contains("redirected"), "{l}");
            found.insert(l);
        }
        assert_eq!(found.len(), 3);
        assert_eq!(link_in(&page, "7"), None);
        // Not from anywhere else.
        assert_eq!(
            link_in(&page.replace("//faspex.", "//other."), "1436"),
            None
        );
    }

    #[test]
    fn reasons_leave_out_the_link() {
        assert_eq!(
            reason("WARN old\nERRR Transfer: failed to authenticate.\nUse option -h\n"),
            "Transfer: failed to authenticate"
        );
        assert_eq!(
            reason(
                "ascp: Failed to open TCP connection for SSH, exiting.\nERRR ascp failed (pid 1 exit 1)\n"
            ),
            "Failed to open TCP connection for SSH, exiting"
        );
        assert_eq!(reason("GET https://f/?context=abc\n"), "it gave no reason");
        assert_eq!(reason("cannot load such file\n"), "cannot load such file");
    }

    /// A stand-in for `ascli` that runs `body`, with the folder to put the
    /// file in as `$to` and the path asked for as `$path`.
    #[cfg(unix)]
    fn ascli(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("ascli");
        let text = format!(
            "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in\n\
             --to-folder=*) to=${{a#--to-folder=}};;\n\
             --sources=*) path=${{a#--sources=@list:?}};;\nesac; done\n{body}\n"
        );
        // Written whole before it has its name, or running it can fail as busy.
        let tmp = dir.join("new");
        std::fs::write(&tmp, text).unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(tmp, &p).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn a_file_lands_and_its_bytes_are_told() {
        let dir = tempfile::tempdir().unwrap();
        let a = ascli(
            dir.path(),
            "[ \"$3 $4\" = 'receive 749' ] || exit 1\nprintf '%s' \"$path\" > \"$to/a b.svs\"",
        );
        let told = std::sync::atomic::AtomicU64::new(0);
        let w = Watch {
            stop: &|| false,
            bytes: &|n| {
                told.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
            },
        };
        let hold = dir.path().join("a b.svs.part");
        let got = receive(&a, "https://l", "749", "/x/a b.svs", &hold, w).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), b"/x/a b.svs");
        assert_eq!(told.into_inner(), 10);
        assert_eq!(std::fs::read_dir(&hold).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_failure_says_why_and_what_the_network_needs() {
        let dir = tempfile::tempdir().unwrap();
        let a = ascli(dir.path(), "echo 'ERRR Transfer: no answer' >&2; exit 1");
        let w = Watch {
            stop: &|| false,
            bytes: &|_| {},
        };
        let e = receive(&a, "https://l", "749", "/x/a.svs", &dir.path().join("p"), w).unwrap_err();
        let FetchError::Network(e) = e else {
            panic!("{e:?}")
        };
        assert!(e.contains("a.svs: Transfer: no answer. It needs"), "{e}");
        assert!(e.contains("33001"), "{e}");
    }

    /// Stopping ends the transfer `ascli` started too, and keeps what came.
    #[cfg(unix)]
    #[test]
    fn stopping_ends_the_whole_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let a = ascli(
            dir.path(),
            "(while :; do printf x >> \"$to/a.svs\"; sleep 0.05; done) & wait",
        );
        let hold = dir.path().join("a.svs.part");
        let w = Watch {
            stop: &|| held(&hold) > 2,
            bytes: &|_| {},
        };
        let r = receive(&a, "https://l", "749", "/x/a.svs", &hold, w);
        assert_eq!(r, Err(FetchError::Stopped));
        let kept = held(&hold);
        assert!(kept > 2);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(held(&hold), kept, "nothing goes on writing");
    }
}
