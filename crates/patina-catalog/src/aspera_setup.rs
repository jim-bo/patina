//! Finds IBM's `ascli`, which fetches the datasets that come only by Aspera,
//! and installs it when the person asks.
//!
//! Patina ships nothing of IBM's. Setting up runs the three steps a person
//! would type, for this account only and with no password:
//!
//! 1. `brew install ruby`, only where there is no Ruby new enough (the one
//!    that comes with macOS is not) and Homebrew is there;
//! 2. `gem install aspera-cli --user-install`, IBM's open-source program;
//! 3. `ascli transferd install`, by which that program fetches IBM's own
//!    transfer program into `~/.aspera/sdk`.
//!
//! Homebrew itself needs an administrator's password, so Patina asks the
//! person to install it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The oldest Ruby that `ascli` runs on.
const RUBY: (u32, u32) = (3, 3);

/// What this computer has of what Aspera needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Has {
    /// `ascli` and the transfer program.
    Everything,
    /// `ascli` is there, but its transfer program is not where it puts it. It
    /// may use another one, such as IBM Aspera Connect's.
    Ascli(PathBuf),
    /// A Ruby that can run it. The path is its `gem`.
    Ruby(PathBuf),
    /// No Ruby new enough, but Homebrew, which can install one.
    Homebrew(PathBuf),
    /// None of these: the person installs Homebrew or Ruby first.
    Nothing,
}

/// Where to look.
struct Places {
    /// `PATINA_ASCLI`.
    named: Option<PathBuf>,
    /// The folders on `PATH`.
    path: Vec<PathBuf>,
    /// Where Homebrew may be.
    brew: Vec<PathBuf>,
    home: Option<PathBuf>,
}

impl Places {
    fn here() -> Self {
        let set = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        Self {
            named: set("PATINA_ASCLI").map(Into::into),
            path: set("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default(),
            brew: ["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"]
                .map(PathBuf::from)
                .into(),
            home: set(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(Into::into),
        }
    }

    /// A Mac app is started without the shell's `PATH`, so the places Ruby
    /// puts `ascli` are looked in too.
    fn ascli(&self) -> Option<PathBuf> {
        if let Some(p) = &self.named {
            return Some(p.clone()).filter(|p| p.is_file());
        }
        let mut dirs = self.path.clone();
        for base in &self.brew {
            dirs.push(base.join("bin"));
            dirs.extend(under(&base.join("lib/ruby/gems"), "bin"));
        }
        if let Some(h) = &self.home {
            dirs.push(h.join(".local/bin"));
            dirs.extend(under(&h.join(".gem/ruby"), "bin"));
            dirs.extend(under(&h.join(".local/share/gem/ruby"), "bin"));
            dirs.push(h.join(".rbenv/shims"));
        }
        let names: &[&str] = if cfg!(windows) {
            &["ascli.exe", "ascli.cmd", "ascli.bat"]
        } else {
            &["ascli"]
        };
        dirs.iter()
            .flat_map(|d| names.iter().map(move |n| d.join(n)))
            .find(|p| p.is_file())
    }

    /// The `gem` of a Ruby that is new enough. Runs each Ruby it finds.
    fn gem(&self) -> Option<PathBuf> {
        let mut dirs = self.path.clone();
        for base in &self.brew {
            // Homebrew keeps its Ruby off the `PATH`.
            dirs.push(base.join("opt/ruby/bin"));
            dirs.push(base.join("bin"));
        }
        if let Some(h) = &self.home {
            dirs.push(h.join(".rbenv/shims"));
            dirs.push(h.join(".asdf/shims"));
            dirs.push(h.join(".local/share/mise/shims"));
        }
        dirs.iter()
            .filter(|d| d.join("ruby").is_file() && d.join("gem").is_file())
            .find(|d| {
                Command::new(d.join("ruby"))
                    .args(["-e", "print RUBY_VERSION"])
                    .stdin(Stdio::null())
                    .output()
                    .is_ok_and(|o| new_enough(&String::from_utf8_lossy(&o.stdout)))
            })
            .map(|d| d.join("gem"))
    }

    fn brew(&self) -> Option<PathBuf> {
        (self.path.iter().map(|d| d.join("brew")))
            .chain(self.brew.iter().map(|b| b.join("bin/brew")))
            .find(|p| p.is_file())
    }

    fn has(&self) -> Has {
        if let Some(ascli) = self.ascli() {
            let sent = (self.home.as_ref()).is_some_and(|h| {
                ["ascp", "ascp.exe"]
                    .iter()
                    .any(|n| h.join(".aspera/sdk").join(n).is_file())
            });
            return if sent || self.named.is_some() {
                Has::Everything
            } else {
                Has::Ascli(ascli)
            };
        }
        if let Some(gem) = self.gem() {
            return Has::Ruby(gem);
        }
        self.brew().map_or(Has::Nothing, Has::Homebrew)
    }

    fn homebrew_would(&self, stop: &dyn Fn() -> bool) -> Result<Option<String>, String> {
        match self.has() {
            Has::Homebrew(brew) => {
                run(&brew, &["install", "--dry-run", "ruby"], stop).map(|said| heavy(&said))
            }
            _ => Ok(None),
        }
    }

    fn set_up(&self, say: &dyn Fn(&str), stop: &dyn Fn() -> bool) -> Result<(), String> {
        let mut has = self.has();
        if let Has::Homebrew(brew) = &has {
            say("Installing Ruby with Homebrew. This can take a while.");
            run(brew, &["install", "ruby"], stop)?;
            has = self.has();
            if matches!(has, Has::Homebrew(_)) {
                return Err("Homebrew finished, but its Ruby is not there".into());
            }
        }
        if let Has::Ruby(gem) = &has {
            say("Installing IBM's ascli program. This takes about a minute.");
            let args = ["install", "aspera-cli", "--user-install", "--no-document"];
            run(gem, &args, stop)?;
            has = self.has();
        }
        match has {
            Has::Everything => Ok(()),
            Has::Ascli(ascli) => {
                say("Fetching IBM's transfer program.");
                run(&ascli, &["transferd", "install"], stop).map(drop)
            }
            Has::Ruby(_) => Err("ascli was installed, but Patina can't find it".into()),
            Has::Homebrew(_) | Has::Nothing => {
                Err("Ruby 3.3 or newer is needed first. On a Mac, install Homebrew from https://brew.sh, then try again".into())
            }
        }
    }
}

/// Where `ascli` is, if it is installed.
pub(crate) fn find_ascli() -> Option<PathBuf> {
    Places::here().ascli()
}

/// What this computer has. It may run Ruby to ask its version, so call it off
/// the window's thread.
pub fn has() -> Has {
    Places::here().has()
}

/// What Homebrew would do besides adding a few ready-built programs, in words
/// for the person to agree to: build programs here, which can take hours, or
/// upgrade some they have. `None` when it would do neither, or isn't needed.
/// It only asks Homebrew; nothing is installed.
pub fn homebrew_would(stop: &dyn Fn() -> bool) -> Result<Option<String>, String> {
    Places::here().homebrew_would(stop)
}

/// Reads `brew install --dry-run`: headings that start with `==>`, each with
/// its list of programs.
fn heavy(said: &str) -> Option<String> {
    let under = |words: &str| -> Vec<&str> {
        said.lines()
            .skip_while(|l| !(l.starts_with("==>") && l.contains(words)))
            .skip(1)
            .take_while(|l| !l.starts_with("==>") && !l.trim().is_empty())
            .filter_map(|l| l.split_whitespace().next())
            .collect()
    };
    let programs = |n: usize| {
        if n == 1 {
            "1 program".into()
        } else {
            format!("{n} programs")
        }
    };
    let (build, upgrade) = (under("build from source"), under("Would upgrade"));
    let mut would = Vec::new();
    if !build.is_empty() {
        would.push(format!(
            "build {} on this computer, which can take hours",
            programs(build.len())
        ));
    }
    if !upgrade.is_empty() {
        would.push(format!(
            "upgrade {} you already have ({})",
            programs(upgrade.len()),
            upgrade.join(", ")
        ));
    }
    (!would.is_empty())
        .then(|| format!("To install Ruby, Homebrew would {}.", would.join(", and ")))
}

/// Install what is missing, telling `say` about each step. An error says what
/// failed, in the failing program's own words.
pub fn set_up(say: &dyn Fn(&str), stop: &dyn Fn() -> bool) -> Result<(), String> {
    Places::here().set_up(say, stop)
}

fn new_enough(version: &str) -> bool {
    let mut n = version.trim().split('.').map_while(|p| p.parse().ok());
    matches!((n.next(), n.next()), (Some(a), Some(b)) if (a, b) >= RUBY)
}

/// `<dir>/<each version>/<name>`, newest version first.
fn under(dir: &Path, name: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join(name))
        .collect();
    v.sort();
    v.reverse();
    v
}

/// Run one step to its end, or until `stop`. Gives what it said.
fn run(program: &Path, args: &[&str], stop: &dyn Fn() -> bool) -> Result<String, String> {
    let name = program.file_name().unwrap_or_default().to_string_lossy();
    let failed = |why: String| format!("{name} {} failed: {why}", args[0]);
    // To a file: a pipe nobody reads would fill up and stop it.
    let said = std::env::temp_dir().join(format!(
        "patina-aspera-{}-{:?}.log",
        std::process::id(),
        std::thread::current().id()
    ));
    let log = std::fs::File::create(&said).map_err(|e| failed(e.to_string()))?;
    let log2 = log.try_clone().map_err(|e| failed(e.to_string()))?;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("NONINTERACTIVE", "1")
        // Homebrew: leave old versions of the person's other programs.
        .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log2);
    // Its own Ruby first: `gem` may start `ruby` by name.
    if let Some(dir) = program.parent() {
        let rest = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
        let dirs = std::iter::once(dir.to_owned()).chain(std::env::split_paths(&rest));
        if let Ok(p) = std::env::join_paths(dirs) {
            cmd.env("PATH", p);
        }
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| failed(e.to_string()))?;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| failed(e.to_string()))? {
            break s;
        }
        if stop() {
            crate::aspera::stop(&mut child);
            return Err("Stopped".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let text = std::fs::read(&said).unwrap_or_default();
    let _ = std::fs::remove_file(&said);
    let text = String::from_utf8_lossy(&text);
    if status.success() {
        return Ok(text.into_owned());
    }
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut from_error = lines().skip_while(|l| !l.to_ascii_lowercase().starts_with("err"));
    let mut why = (from_error.next())
        .or_else(|| lines().next_back())
        .unwrap_or("it gave no reason")
        .to_owned();
    // "…not writable by your user:" goes on, with the folders and what to do.
    if why.ends_with(':') {
        for l in from_error.take(8) {
            why.push('\n');
            why.push_str(l);
        }
    }
    Err(failed(why.chars().take(600).collect()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;

    /// A program that is a few lines of shell.
    fn program(at: &Path, lines: &str) {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, format!("#!/bin/sh\n{lines}\n")).unwrap();
        std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn places(root: &Path) -> Places {
        Places {
            named: None,
            path: vec![root.join("bin")],
            brew: vec![root.join("brew")],
            home: Some(root.join("home")),
        }
    }

    /// A `gem` that installs an `ascli` that fetches its transfer program.
    fn gem(root: &Path) -> String {
        let home = root.join("home");
        let h = home.display();
        format!(
            "[ \"$*\" = 'install aspera-cli --user-install --no-document' ] || exit 9
d={h}/.gem/ruby/3.4.0/bin; mkdir -p $d
printf '#!/bin/sh\\n[ \"$*\" = \"transferd install\" ] || exit 9\\nmkdir -p {h}/.aspera/sdk; : > {h}/.aspera/sdk/ascp\\n' > $d/ascli
chmod +x $d/ascli"
        )
    }

    #[test]
    fn ruby_versions() {
        for (v, ok) in [
            ("2.6.10", false),
            ("3.2.9", false),
            ("3.3.0", true),
            ("3.10.1", true),
            ("4.0.0", true),
            ("", false),
        ] {
            assert_eq!(new_enough(v), ok, "{v}");
        }
    }

    /// A Mac with Homebrew and only the old Ruby gets everything.
    #[test]
    fn sets_up_from_homebrew() {
        let t = tempfile::tempdir().unwrap();
        let (root, p) = (t.path(), places(t.path()));
        assert_eq!(p.has(), Has::Nothing);
        assert!(
            p.set_up(&|_| (), &|| false)
                .unwrap_err()
                .contains("brew.sh")
        );

        program(&root.join("bin/ruby"), "printf 2.6.10");
        program(&root.join("bin/gem"), "exit 9");
        assert_eq!(p.has(), Has::Nothing, "the Mac's own Ruby is too old");

        let new = root.join("brew/opt/ruby/bin");
        program(&root.join("ready/ruby"), "printf 3.4.1");
        program(&root.join("ready/gem"), &gem(root));
        program(
            &root.join("brew/bin/brew"),
            &format!(
                "mkdir -p {0} && cp {1}/ready/* {0}/",
                new.display(),
                root.display()
            ),
        );
        assert!(matches!(p.has(), Has::Homebrew(_)));
        let said = RefCell::new(Vec::new());
        p.set_up(&|s| said.borrow_mut().push(s.to_owned()), &|| false)
            .unwrap();
        assert_eq!(said.borrow().len(), 3, "{said:?}");
        assert_eq!(p.has(), Has::Everything);
        assert!(p.ascli().unwrap().ends_with(".gem/ruby/3.4.0/bin/ascli"));
    }

    #[test]
    fn a_failed_step_says_why_and_a_slow_one_can_be_stopped() {
        let t = tempfile::tempdir().unwrap();
        let (root, p) = (t.path(), places(t.path()));
        program(&root.join("bin/ruby"), "printf 3.3.6");
        program(
            &root.join("bin/gem"),
            "echo Fetching; echo 'ERROR:  Could not find a valid gem' >&2; echo more; exit 2",
        );
        let e = p.set_up(&|_| (), &|| false).unwrap_err();
        assert_eq!(e, "gem install failed: ERROR:  Could not find a valid gem");

        // Homebrew names the folder, and what to do, on the lines after its
        // error (issue 1193).
        let mac = places(&root.join("mac"));
        program(
            &root.join("mac/brew/bin/brew"),
            "echo '==> Fetching'
cat >&2 <<'END'
Error: The following directories are not writable by your user:
/usr/local/libexec

You should change the ownership of these directories to your user.
  sudo chown -R $(whoami) /usr/local/libexec
END
exit 1",
        );
        assert_eq!(
            mac.set_up(&|_| (), &|| false).unwrap_err(),
            "brew install failed: Error: The following directories are not writable by your user:
/usr/local/libexec
You should change the ownership of these directories to your user.
sudo chown -R $(whoami) /usr/local/libexec"
        );

        program(&root.join("bin/gem"), "sleep 60");
        let start = std::time::Instant::now();
        assert_eq!(p.set_up(&|_| (), &|| true).unwrap_err(), "Stopped");
        assert!(start.elapsed() < Duration::from_secs(20));
    }

    /// What Homebrew said on a Mac with macOS 14 (issue 1196), shortened.
    #[test]
    fn says_when_homebrew_would_build_or_upgrade() {
        let t = tempfile::tempdir().unwrap();
        let p = places(t.path());
        let brew = t.path().join("brew/bin/brew");
        let dry = |says: &str| {
            program(
                &brew,
                &format!(
                    "[ \"$*\" = 'install --dry-run ruby' ] || exit 9\ncat <<'END'\n{says}\nEND"
                ),
            );
            p.homebrew_would(&|| false).unwrap()
        };
        let few = "==> Would install 1 formula:\nruby             4.1.0\n==> Would install 2 dependencies for ruby:\nlibyaml          0.2.7\nopenssl@4        4.1.1";
        assert_eq!(dry(few), None);
        let more = format!(
            "{few}\n==> Would upgrade 2 dependencies for ruby:\nautoconf         2.72       -> 2.73\nxz               5.8.2      -> 5.8.5\n==> 3 homebrew/core formulae that would build from source\nruby\nllvm\nrust\n==> Would run `brew cleanup` which has not been run in the last 30 days\nTo skip automatic cleanup"
        );
        assert_eq!(
            dry(&more).unwrap(),
            "To install Ruby, Homebrew would build 3 programs on this computer, which can take hours, and upgrade 2 programs you already have (autoconf, xz)."
        );
        program(&brew, "echo 'Error: no'; exit 1");
        assert_eq!(
            p.homebrew_would(&|| false).unwrap_err(),
            "brew install failed: Error: no"
        );
        // With a Ruby there, Homebrew isn't asked.
        program(&t.path().join("bin/ruby"), "printf 3.4.1");
        program(&t.path().join("bin/gem"), "exit 9");
        assert_eq!(p.homebrew_would(&|| false), Ok(None));
    }

    /// An `ascli` that was there before is used, whatever it transfers with.
    #[test]
    fn an_ascli_that_is_there() {
        let t = tempfile::tempdir().unwrap();
        let mut p = places(t.path());
        program(&t.path().join("bin/ascli"), "exit 0");
        assert!(matches!(p.has(), Has::Ascli(_)));
        p.named = Some(t.path().join("bin/ascli"));
        assert_eq!(p.has(), Has::Everything);
        p.named = Some(t.path().join("gone"));
        assert_eq!(p.ascli(), None, "the one that was named, or none");
    }
}
