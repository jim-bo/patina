//! One thing done on a cluster's login node, through this computer's own
//! `ssh`: the person's `~/.ssh/config`, their known hosts and any jump host
//! work as they do in a terminal.
//!
//! What to do is a bash script sent over the connection, never put on the
//! command line, where other people of either computer could read it. What it
//! prints counts from a marker on, because a login may print a greeting first.
//!
//! Connections are kept for a minute and shared, so looking after a job is
//! one login and not hundreds. Patina never types a password and never says
//! yes to a host it does not know.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// The variable by which the program that `ssh` asks for a passphrase knows
/// whose it is: see [`Key::askpass`].
pub const ASKPASS: &str = "PATINA_ASKPASS";

/// A connection on which nothing moves for this long is given up.
const QUIET: Duration = Duration::from_secs(120);

/// A private key that is not the person's usual one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub file: PathBuf,
    /// The program that prints the key's passphrase, and the name it is told
    /// in [`ASKPASS`]. Without it the key must work without one, or be in the
    /// ssh agent.
    pub askpass: Option<(PathBuf, String)>,
}

/// How to reach a login node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    /// As one types it after `ssh`: a host, `user@host`, a name from
    /// `~/.ssh/config` or `ssh://user@host:port`.
    pub host: String,
    pub key: Option<Key>,
}

/// Why nothing came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// No connection, as when the VPN is off: worth trying again.
    Unreachable(String),
    /// The cluster is there and does not let us in: a person has to act.
    Refused(String),
    /// Something on this computer.
    Here(String),
    /// Told to stop.
    Stopped,
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Unreachable(e) => write!(f, "no connection to the cluster: {e}"),
            Trouble::Refused(e) | Trouble::Here(e) => f.write_str(e),
            Trouble::Stopped => f.write_str("stopped"),
        }
    }
}

/// What a script did.
#[derive(Debug, Clone, Default)]
pub struct Ran {
    pub code: i32,
    /// What it printed, unless that went to a file.
    pub out: Vec<u8>,
    /// The end of what it said on its error output.
    pub err: String,
}

impl Ran {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }

    /// Its output if it succeeded, and else what it complained of.
    pub fn ok(self) -> Result<String, String> {
        if self.code == 0 {
            return Ok(self.text());
        }
        let said = self.text();
        let why = [self.err.trim(), said.trim()];
        let why = why.into_iter().find(|w| !w.is_empty());
        Err(why.map_or_else(
            || format!("it ended with code {}", self.code),
            str::to_owned,
        ))
    }
}

static PROGRAMS: OnceLock<PathBuf> = OnceLock::new();

/// Take `ssh` from this folder, for tests.
pub fn programs_in(folder: &Path) {
    let _ = PROGRAMS.set(folder.to_owned());
}

fn program(name: &str) -> PathBuf {
    let own = PROGRAMS.get().map(|d| d.join(name));
    own.filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(name))
}

/// A folder of this process only, for the shared connection's socket and what
/// `ssh` complains of. The path has to be short: a socket's may have 104
/// characters on a Mac, where the usual folder for such things takes half.
fn scratch() -> Result<&'static Path, String> {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        base.join(format!("patina-{}", random(8)))
    });
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    match b.create(dir) {
        // Made by this process: nobody else knows the name.
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            Err(format!("{}: {e}", dir.display()))
        }
        _ => Ok(dir),
    }
}

/// Random letters and digits, two for each byte.
pub fn random(bytes: usize) -> String {
    let mut b = vec![0; bytes];
    if getrandom::fill(&mut b).is_err() {
        log::error!("no random numbers");
    }
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Close the shared connections and remove their folder, as the app ends.
pub fn close(logins: &[Login]) {
    for l in logins {
        l.hang_up();
    }
    if let Ok(dir) = scratch() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

impl Login {
    /// Whether `host` is something to give to `ssh`, and not an option.
    pub fn check_host(host: &str) -> Result<(), String> {
        let bad = |c: char| c.is_whitespace() || c.is_control() || "'\"`$;&|<>()\\".contains(c);
        if host.is_empty() {
            Err("give the login node's address, as you type it after ssh".into())
        } else if host.starts_with('-') || host.contains(bad) {
            Err(format!("{host:?} is not an address"))
        } else {
            Ok(())
        }
    }

    /// Whether the person has a shared connection of their own open, as sites
    /// that want a second factor at each login make them do. It is used then.
    fn own_connection(&self) -> bool {
        self.key.is_none()
            && Command::new(program("ssh"))
                .args(["-O", "check", "--", &self.host])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
    }

    fn command(&self) -> Result<Command, String> {
        let mut c = Command::new(program("ssh"));
        c.arg("-T");
        let mut o = |s: &str| {
            c.args(["-o", s]);
        };
        o("ConnectTimeout=15");
        o("ServerAliveInterval=15");
        o("ServerAliveCountMax=3");
        o("ForwardAgent=no");
        o("ForwardX11=no");
        o("ClearAllForwardings=yes");
        o("PasswordAuthentication=no");
        o("KbdInteractiveAuthentication=no");
        o("LogLevel=ERROR");
        if cfg!(unix) && !self.own_connection() {
            o("ControlMaster=auto");
            o("ControlPersist=60");
            o(&format!("ControlPath={}/%C", scratch()?.display()));
        }
        let asks = self.key.as_ref().and_then(|k| k.askpass.as_ref());
        if asks.is_none() {
            o("BatchMode=yes");
        }
        if let Some(k) = &self.key {
            o("IdentitiesOnly=yes");
            c.arg("-i").arg(&k.file);
        }
        if let Some((program, name)) = asks {
            ask_with(&mut c, program, name);
        }
        c.args(["--", &self.host]);
        Ok(c)
    }

    /// Drop the shared connection, which may be to a network that is gone.
    fn hang_up(&self) {
        let Ok(dir) = scratch() else { return };
        let _ = Command::new(program("ssh"))
            .arg("-o")
            .arg(format!("ControlPath={}/%C", dir.display()))
            .args(["-O", "exit", "--", &self.host])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    /// Run a bash script there.
    pub fn run(&self, script: &str, stop: &AtomicBool) -> Result<Ran, Trouble> {
        self.talk(script, None, None, &|_| {}, stop)
    }

    /// Run a script that reads `bytes` bytes, the content of `file`, from its
    /// input. `sent` hears how many have gone.
    pub fn send(
        &self,
        script: &str,
        file: &mut (dyn Read + Send),
        bytes: u64,
        sent: &(dyn Fn(u64) + Sync),
        stop: &AtomicBool,
    ) -> Result<Ran, Trouble> {
        self.talk(script, Some((file, bytes)), None, sent, stop)
    }

    /// Run a script and write what it prints to `file`.
    pub fn fetch(&self, script: &str, file: &Path, stop: &AtomicBool) -> Result<Ran, Trouble> {
        self.talk(script, None, Some(file), &|_| {}, stop)
    }

    fn talk(
        &self,
        script: &str,
        input: Option<(&mut (dyn Read + Send), u64)>,
        output: Option<&Path>,
        sent: &(dyn Fn(u64) + Sync),
        stop: &AtomicBool,
    ) -> Result<Ran, Trouble> {
        let here = |e: std::io::Error| Trouble::Here(e.to_string());
        let marker = format!("patina-{}", random(12));
        // Read whole before any of it runs. What follows it on the input is
        // never taken for more of it, because it ends the shell itself.
        let from = if input.is_some() { "" } else { " </dev/null" };
        let text =
            format!("main() {{\nprintf '\\n%s\\n' {marker}\n{script}\n}}\nmain{from}; exit $?\n");
        // A file and not a pipe: the shared connection keeps it open.
        let err = scratch()
            .map_err(Trouble::Here)?
            .join(format!("{}.txt", random(6)));
        let mut child = self
            .command()
            .map_err(Trouble::Here)?
            .args(["bash", "-l", "-s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&err).map_err(here)?)
            .spawn()
            .map_err(|e| Trouble::Here(format!("could not start ssh: {e}")))?;
        let mut stdin = child.stdin.take();
        let mut stdout = child.stdout.take();
        let began = Instant::now();
        let moved = AtomicU64::new(0);
        let beat = || moved.store(began.elapsed().as_millis() as u64, Ordering::Relaxed);
        let mut stopped = false;
        let mut quiet = false;
        let (status, got) = std::thread::scope(|scope| {
            scope.spawn(|| {
                let Some(mut to) = stdin.take() else { return };
                // An input that closes early shows in how the script ends.
                if to.write_all(text.as_bytes()).is_err() {
                    return;
                }
                let Some((from, bytes)) = input else { return };
                let mut from = from.take(bytes);
                let mut buf = vec![0; 256 << 10];
                let mut total = 0;
                while let Ok(n) = from.read(&mut buf) {
                    if n == 0 || to.write_all(&buf[..n]).is_err() {
                        break;
                    }
                    total += n as u64;
                    beat();
                    sent(total);
                }
            });
            let reading = scope.spawn(|| match stdout.take() {
                Some(from) => receive(from, &marker, output, &beat),
                None => Ok(None),
            });
            let status = loop {
                match child.try_wait() {
                    Ok(None) => {}
                    other => break other,
                }
                stopped = stop.load(Ordering::Relaxed);
                let last = Duration::from_millis(moved.load(Ordering::Relaxed));
                quiet = began.elapsed().saturating_sub(last) > QUIET;
                if stopped || quiet {
                    let _ = child.kill();
                    break child.wait().map(Some);
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            (status, reading.join())
        });
        let said = std::fs::read(&err).unwrap_or_default();
        let _ = std::fs::remove_file(&err);
        let said = tail(&String::from_utf8_lossy(&said), 6);
        if stopped {
            return Err(Trouble::Stopped);
        }
        if quiet {
            self.hang_up();
            return Err(Trouble::Unreachable("it stopped answering".into()));
        }
        let status = status.map_err(here)?;
        let code = status.and_then(|s| s.code());
        // ssh's own failures, and a connection that broke.
        if code.is_none_or(|c| c == 255) {
            return Err(self.trouble(&said));
        }
        let got = got.map_err(|_| Trouble::Here("reading the answer crashed".into()))?;
        match (got.map_err(here)?, code) {
            (Some(out), code) => Ok(Ran {
                code: code.unwrap_or(0),
                out,
                err: said,
            }),
            (None, _) if said.is_empty() => Err(Trouble::Refused(format!(
                "{} let us in but ran nothing; does it have bash?",
                self.host
            ))),
            (None, _) => Err(Trouble::Refused(format!("{} said: {said}", self.host))),
        }
    }

    /// What `ssh` complained of, in words that say what to do.
    fn trouble(&self, said: &str) -> Trouble {
        let host = &self.host;
        if said.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
            return Trouble::Refused(format!(
                "{host} is not the computer it was before. Someone may be in between, or it was \
                 set up anew: ask who runs it, and connect once in Terminal (ssh {host})"
            ));
        }
        if said.contains("Host key verification failed") {
            return Trouble::Refused(format!(
                "this computer does not know {host} yet. Connect once in Terminal \
                 (ssh {host}), check the fingerprint and say yes; then try again"
            ));
        }
        if said.contains("Permission denied") || said.contains("Too many authentication failures") {
            return Trouble::Refused(match &self.key {
                Some(_) => format!(
                    "{host} does not take Patina's key. Put its public half on the cluster; \
                     if it is there, the site may not allow keys, or want a second factor"
                ),
                None => format!(
                    "{host} did not let us in without a password. It needs a key, or a \
                     connection you opened in Terminal and share (ControlMaster)"
                ),
            });
        }
        let last = said.lines().last().unwrap_or("the connection was lost");
        Trouble::Unreachable(last.to_owned())
    }
}

/// Everything after the marker's line, to `output` or in memory; `None` when
/// it never came.
fn receive(
    mut from: impl Read,
    marker: &str,
    output: Option<&Path>,
    beat: &dyn Fn(),
) -> std::io::Result<Option<Vec<u8>>> {
    let line = format!("\n{marker}\n").into_bytes();
    let mut buf = vec![0; 256 << 10];
    let mut head = Vec::new();
    let at = loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        beat();
        head.extend_from_slice(&buf[..n]);
        if let Some(i) = head.windows(line.len()).position(|w| w == line) {
            break i + line.len();
        }
    };
    let mut rest = head.split_off(at);
    let mut file = output.map(std::fs::File::create).transpose()?;
    loop {
        if let Some(f) = &mut file {
            f.write_all(&rest)?;
            rest.clear();
        }
        let n = from.read(&mut buf)?;
        if n == 0 {
            return Ok(Some(rest));
        }
        beat();
        rest.extend_from_slice(&buf[..n]);
    }
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Have `ssh` programs ask `program` for passphrases, and nobody else.
fn ask_with(c: &mut Command, program: &Path, name: &str) {
    c.env("SSH_ASKPASS", program)
        .env("SSH_ASKPASS_REQUIRE", "force")
        // Older versions ask it only where there is a display.
        .env("DISPLAY", std::env::var("DISPLAY").unwrap_or(":0".into()))
        .env(ASKPASS, name);
}

/// Whether to answer what an `ssh` program asks: only for a passphrase, never
/// for a password or whether to trust a host.
pub fn answers(prompt: &str) -> bool {
    let p = prompt.to_lowercase();
    p.contains("passphrase") && !p.contains("yes/no")
}

/// Make a key pair at `key.file`. With [`Key::askpass`] the private half is
/// encrypted with the passphrase that program gives.
pub fn make_key(key: &Key) -> Result<(), String> {
    if key.file.exists() {
        return Err(format!("{} is there already", key.file.display()));
    }
    let mut c = Command::new(program("ssh-keygen"));
    c.args(["-q", "-t", "ed25519", "-C", "patina", "-f"])
        .arg(&key.file)
        .stdin(Stdio::null());
    match &key.askpass {
        // Not on the command line, where every program can read it.
        Some((program, name)) => ask_with(&mut c, program, name),
        None => {
            c.args(["-N", ""]);
        }
    }
    let out = c.output().map_err(|e| format!("ssh-keygen: {e}"))?;
    if !out.status.success() || !key.file.exists() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("ssh-keygen: {}", tail(&said, 3)));
    }
    Ok(())
}

/// The line for `authorized_keys` on the cluster. `restrict` keeps the key
/// from forwarding connections and opening terminals.
pub fn public_line(key: &Path) -> Result<String, String> {
    let mut file = key.as_os_str().to_owned();
    file.push(".pub");
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("{}: {e}", Path::new(&file).display()))?;
    Ok(format!("restrict {}", text.trim()))
}

/// Something that may stop a talk from another thread.
pub type Stop = Arc<AtomicBool>;

#[cfg(test)]
mod tests {
    use super::*;

    fn login() -> Login {
        Login {
            host: "cluster".into(),
            key: None,
        }
    }

    #[test]
    fn an_address_is_never_an_option() {
        for ok in ["cluster", "me@login.example.org", "ssh://me@host:2222"] {
            Login::check_host(ok).unwrap();
        }
        for bad in ["", "-oProxyCommand=x", "a b", "a;b", "$(x)"] {
            Login::check_host(bad).unwrap_err();
        }
    }

    #[test]
    fn a_greeting_is_not_part_of_the_answer() {
        let text = b"Welcome!\nno mail\n\nmark\n\x00\xffbytes\n";
        let got = receive(&text[..], "mark", None, &|| {}).unwrap().unwrap();
        assert_eq!(got, b"\x00\xffbytes\n");
        assert!(
            receive(&b"Bye"[..], "mark", None, &|| {})
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn what_went_wrong_says_who_has_to_act() {
        let l = login();
        for off in [
            "ssh: Could not resolve hostname cluster: Name or service not known",
            "ssh: connect to host cluster port 22: Operation timed out",
            "",
        ] {
            assert!(matches!(l.trouble(off), Trouble::Unreachable(_)), "{off}");
        }
        for no in [
            "me@cluster: Permission denied (publickey).",
            "No ED25519 host key is known.\nHost key verification failed.",
        ] {
            assert!(matches!(l.trouble(no), Trouble::Refused(_)), "{no}");
        }
    }

    #[test]
    fn only_a_passphrase_is_answered() {
        assert!(answers("Enter passphrase for key '/x/patina': "));
        assert!(answers("Enter passphrase (empty for no passphrase): "));
        assert!(!answers("me@cluster's password: "));
        assert!(!answers(
            "Are you sure you want to continue connecting (yes/no/[fingerprint])? "
        ));
        // A key's path may hold any word.
        assert!(!answers("Add key passphrase to known hosts (yes/no)? "));
    }
}
