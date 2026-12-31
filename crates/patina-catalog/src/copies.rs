//! Local copies of public studies: browse now, fill in behind.
//!
//! Keeping a copy of a dataset (all of it, or chosen slides) downloads its
//! files into a folder in the background while its slides go on streaming.
//! A slide is known by its publisher's URL in every project and stays so;
//! once its file is there and checked, Patina reads that instead
//! ([`patina_slide::copies`]). Its annotations, detections and links are
//! untouched, and if the disk is unplugged it streams again.
//!
//! On disk:
//!
//! - `local-copies.json` in the settings folder (a server's data folder)
//!   lists the copies: dataset, folder, paused or not.
//! - Each copy's folder holds the publisher's files under their own paths,
//!   and `patina-copy.tsv`, the lock rows it keeps. Whether a file is done
//!   is read from the folder itself (a file gets its name only once it has
//!   been checked), so a copy carries on after a crash or a restart.
//!
//! Three files download side by side. Slides somebody opens while they are
//! still streaming go to the front. A lost connection or a missing drive
//! makes the copy wait and try again; a disk that is nearly full makes it
//! wait until there is room.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

use patina_slide::copies::LocalCopies;
use serde::{Deserialize, Serialize};

use crate::fetch::{FetchError, Watch};
use crate::{Entry, Layer, Lock, LockRow};

/// The list of copies, in the settings (or a server's data) folder.
pub const INDEX: &str = "local-copies.json";
/// The rows a copy keeps, in its folder.
pub const MANIFEST: &str = "patina-copy.tsv";
/// Held by the process that is downloading into the folder.
const HOLD: &str = ".patina-copy.lock";

/// Files downloaded side by side, over all copies.
const AT_ONCE: usize = 3;
/// Times a file is tried before it counts as failed.
const TRIES: u32 = 4;
/// Wait before trying a file again, times the tries so far.
const FILE_WAIT: Duration = if cfg!(test) {
    SHORT
} else {
    Duration::from_secs(30)
};
/// Wait when the drive is missing, full, or another Patina has the folder.
const DISK_WAIT: Duration = if cfg!(test) {
    SHORT
} else {
    Duration::from_secs(15)
};
/// First and longest wait after a lost connection.
const NET_WAIT: (Duration, Duration) = if cfg!(test) {
    (SHORT, SHORT)
} else {
    (Duration::from_secs(5), Duration::from_secs(300))
};
/// The waits in tests.
const SHORT: Duration = Duration::from_millis(100);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `local-copies.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Index {
    /// The folder chosen last, offered for the next copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<PathBuf>,
    #[serde(default)]
    copies: Vec<Listed>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Listed {
    id: String,
    #[serde(default)]
    title: String,
    dir: PathBuf,
    #[serde(default)]
    paused: bool,
}

/// A file's modification time and length, to notice that it changed.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(p: &Path) -> Stamp {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

fn read_index(p: &Path) -> Result<Index, String> {
    match std::fs::read_to_string(p) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{}: {e}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Index::default()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

fn read_manifest(dir: &Path) -> Result<Lock, String> {
    let p = dir.join(MANIFEST);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Lock::parse(&text)
}

/// Replace a file in one step, so a reader never sees half of it.
fn write_whole(p: &Path, text: &str) -> Result<(), String> {
    let mut tmp = p.as_os_str().to_owned();
    tmp.push(format!(".{}.new", std::process::id()));
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, p))
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// A row's key as a path inside the copy: the publisher's own folders,
/// without characters some disks refuse. `None` for a key that is no path.
fn inside(key: &str) -> Option<String> {
    let parts: Vec<String> = key
        .trim_end_matches('/')
        .split('/')
        .filter(|p| !p.is_empty())
        .map(|p| {
            p.chars()
                .map(|c| {
                    if c.is_control() || "<>:\"|?*\\".contains(c) {
                        '_'
                    } else {
                        c
                    }
                })
                .collect()
        })
        .collect();
    if parts.is_empty() || parts.iter().any(|p| p == "." || p == "..") {
        return None;
    }
    let mut out = parts.join("/");
    if key.ends_with('/') {
        out.push('/');
    }
    Some(out)
}

/// Where `row` goes in the copy at `dir`.
fn place(row: &LockRow, dir: &Path) -> Option<PathBuf> {
    inside(&row.key).map(|k| dir.join(k.trim_end_matches('/')))
}

/// The lock rows a copy of `picked` keeps: those slides and scans, the
/// files of `layers` for them, and when `picked` is the whole study also
/// everything else in its lock (masks, tables, sidecars).
pub fn rows_for(entry: &Entry, all: &Lock, picked: &[LockRow], layers: &[Layer]) -> Vec<LockRow> {
    let images = |r: &&LockRow| r.role == "slide" || r.role == "series";
    let whole = picked.len() >= all.rows.iter().filter(images).count();
    let mut rows: Vec<LockRow> = picked.to_vec();
    let slides: HashSet<&str> = picked.iter().map(|r| r.slide.as_str()).collect();
    if whole {
        rows.extend(all.rows.iter().filter(|r| !images(r)).cloned());
    }
    for l in layers.iter().filter(|l| entry.layers.contains(l)) {
        let of_layer = if l.table.is_empty() {
            all.rows.iter().filter(|r| l.has(r)).cloned().collect()
        } else {
            l.table_rows()
        };
        rows.extend(
            of_layer
                .into_iter()
                .filter(|r| slides.contains(r.slide.as_str())),
        );
    }
    let mut seen = HashSet::new();
    rows.retain(|r| seen.insert(r.url.clone()));
    rows
}

/// The finished local copy of `row`, if one is kept.
pub fn held(row: &LockRow) -> Option<PathBuf> {
    patina_slide::copies::find(&row.url)
}

/// Whether a slide row can go in a project by its URL: it streams, or a
/// local copy of it is there to read. A Xenium run can't: it is opened from
/// its folder.
pub fn opens(row: &LockRow) -> bool {
    row.action == "stream" || (row.role == "slide" && !row.is_run() && held(row).is_some())
}

/// [`crate::fetch_watched`] into `dir`, unless a local copy of the file is
/// there already.
pub(crate) fn fetch_or_held(
    row: &LockRow,
    dir: &Path,
    w: crate::Watch<'_>,
) -> Result<PathBuf, String> {
    match held(row) {
        Some(p) => {
            (w.bytes)(row.size);
            Ok(p)
        }
        None => crate::fetch_watched(row, dir, w)
            .map(|o| o.path)
            .map_err(|e| e.to_string()),
    }
}

/// What a copy is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyState {
    /// Looking at what is already in the folder.
    Checking,
    Downloading,
    /// Held up (no connection, drive missing or full); goes on by itself.
    Waiting,
    Paused,
    /// Done but for files that could not be had; see `failed`.
    Incomplete,
    Complete,
}

/// How far a copy has come.
#[derive(Debug, Clone, Serialize)]
pub struct CopyStatus {
    pub id: String,
    pub title: String,
    pub version: String,
    pub folder: PathBuf,
    pub state: CopyState,
    pub files: usize,
    pub files_done: usize,
    pub bytes: u64,
    pub bytes_done: u64,
    /// Bytes a second over all copies, while downloading.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_per_second: Option<u64>,
    /// Why it waits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
    pub failed: usize,
    /// The first few files that failed, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

struct Failed {
    tries: u32,
    again: Instant,
    why: String,
}

/// One copy, as this process works on it.
struct Copy {
    id: String,
    title: String,
    version: String,
    dir: PathBuf,
    paused: bool,
    manifest: Stamp,
    rows: Arc<Vec<LockRow>>,
    by_url: HashMap<String, usize>,
    bytes: u64,
    /// The folder has been looked at; `done` is right.
    checked: bool,
    done: Vec<bool>,
    files_done: usize,
    bytes_done: u64,
    failed: BTreeMap<usize, Failed>,
    /// Files being downloaded, and their bytes so far.
    doing: HashMap<usize, u64>,
    /// Bytes of files stopped part way, which go on from there.
    partial: HashMap<usize, u64>,
    /// Opened while still streaming: next in line.
    first: VecDeque<usize>,
    /// A worker is looking at its folder.
    checking: bool,
    /// Its rows changed: downloads in hand must end before new ones start,
    /// or two could write one file.
    settle: bool,
    /// Held up until then, and why.
    wait: Option<(Instant, String)>,
    /// Set to stop this copy's downloads (paused or removed).
    halt: Arc<AtomicBool>,
    /// Workers in its folder now.
    busy: Arc<AtomicUsize>,
    hold: Option<File>,
}

impl Copy {
    fn new(l: &Listed, m: Lock, manifest: Stamp) -> Self {
        let n = m.rows.len();
        Self {
            id: l.id.clone(),
            title: l.title.clone(),
            version: m.version,
            dir: l.dir.clone(),
            paused: l.paused,
            manifest,
            by_url: m
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| (r.url.clone(), i))
                .collect(),
            bytes: m.rows.iter().map(|r| r.size).sum(),
            rows: Arc::new(m.rows),
            checked: false,
            done: vec![false; n],
            files_done: 0,
            bytes_done: 0,
            failed: BTreeMap::new(),
            doing: HashMap::new(),
            partial: HashMap::new(),
            first: VecDeque::new(),
            checking: false,
            settle: false,
            wait: None,
            halt: Default::default(),
            busy: Default::default(),
            hold: None,
        }
    }

    fn finish(&mut self, i: usize) {
        if !self.done[i] {
            self.done[i] = true;
            self.files_done += 1;
            self.bytes_done += self.rows[i].size;
        }
        self.failed.remove(&i);
        self.partial.remove(&i);
    }

    fn whole(&self) -> bool {
        self.files_done == self.rows.len()
    }

    /// The next file to download now, if any.
    fn next(&mut self, now: Instant) -> Option<usize> {
        while let Some(i) = self.first.pop_front() {
            if !self.done[i] && !self.doing.contains_key(&i) {
                return Some(i);
            }
        }
        (0..self.rows.len()).find(|i| {
            !self.done[*i]
                && !self.doing.contains_key(i)
                && self
                    .failed
                    .get(i)
                    .is_none_or(|f| f.tries < TRIES && f.again <= now)
        })
    }

    fn status(&self, net: Option<&str>, rate: Option<u64>) -> CopyStatus {
        let gave_up = || self.failed.values().filter(|f| f.tries >= TRIES);
        let waiting = self
            .wait
            .as_ref()
            .map(|(_, w)| w.clone())
            .or_else(|| net.map(|n| format!("no connection to the source ({n})")));
        let state = if self.checked && self.whole() {
            CopyState::Complete
        } else if self.paused {
            CopyState::Paused
        } else if self.checked && self.files_done + gave_up().count() == self.rows.len() {
            CopyState::Incomplete
        } else if waiting.is_some() {
            CopyState::Waiting
        } else if !self.checked {
            CopyState::Checking
        } else {
            CopyState::Downloading
        };
        CopyStatus {
            id: self.id.clone(),
            title: self.title.clone(),
            version: self.version.clone(),
            folder: self.dir.clone(),
            state,
            files: self.rows.len(),
            files_done: self.files_done,
            bytes: self.bytes,
            bytes_done: (self.bytes_done
                + self.doing.values().sum::<u64>()
                + self.partial.values().sum::<u64>())
            .min(self.bytes),
            bytes_per_second: rate.filter(|_| state == CopyState::Downloading),
            waiting_for: waiting.filter(|_| state == CopyState::Waiting),
            failed: gave_up().count(),
            errors: gave_up().take(5).map(|f| f.why.clone()).collect(),
        }
    }
}

#[derive(Default)]
struct State {
    index: Stamp,
    folder: Option<PathBuf>,
    copies: Vec<Copy>,
    /// After a lost connection: until when to wait, how often it failed in
    /// a row, and why.
    net: Option<(Instant, u32, String)>,
    /// Bytes landed, now and then, for the speed.
    landed: u64,
    samples: VecDeque<(Instant, u64)>,
    problem: Option<String>,
    /// Folders whose files are being deleted.
    deleting: HashSet<PathBuf>,
}

impl State {
    fn get(&mut self, id: &str) -> Option<&mut Copy> {
        self.copies.iter_mut().find(|c| c.id == id)
    }

    fn land(&mut self, n: u64) {
        self.landed += n;
        let now = Instant::now();
        if self
            .samples
            .back()
            .is_none_or(|(at, _)| now.duration_since(*at) >= Duration::from_secs(1))
        {
            self.samples.push_back((now, self.landed));
            while self.samples.len() > 20 {
                self.samples.pop_front();
            }
        }
    }

    fn rate(&self) -> Option<u64> {
        let (from, a) = self.samples.front()?;
        let (last, _) = self.samples.back()?;
        if last.elapsed() > Duration::from_secs(15) {
            return None;
        }
        let secs = from.elapsed().as_secs_f64();
        (secs > 2.0).then(|| ((self.landed - a) as f64 / secs) as u64)
    }
}

/// What the copies on one list hold, by URL, read again when the list or a
/// copy's rows change.
struct Known {
    index: PathBuf,
    stamps: Vec<(PathBuf, Stamp)>,
    files: HashMap<String, (PathBuf, LockRow)>,
}

impl Known {
    fn new(index: PathBuf) -> Self {
        Self {
            index,
            stamps: Vec::new(),
            files: HashMap::new(),
        }
    }

    fn refresh(&mut self) {
        if !self.stamps.is_empty() && self.stamps.iter().all(|(p, s)| stamp(p) == *s) {
            return;
        }
        self.stamps = vec![(self.index.clone(), stamp(&self.index))];
        self.files.clear();
        for c in read_index(&self.index).unwrap_or_default().copies {
            let m = c.dir.join(MANIFEST);
            self.stamps.push((m.clone(), stamp(&m)));
            for r in read_manifest(&c.dir).map(|m| m.rows).unwrap_or_default() {
                if let Some(p) = place(&r, &c.dir) {
                    self.files.insert(r.url.clone(), (p, r));
                }
            }
        }
    }

    /// The finished copy of `url`; `Err(url of its row)` when it is kept
    /// but not there yet.
    fn find(&self, url: &str) -> Option<Result<PathBuf, String>> {
        if let Some((p, r)) = self.files.get(url) {
            return Some(if crate::complete(r, p) {
                Ok(p.clone())
            } else {
                Err(url.to_owned())
            });
        }
        // A file of a DICOM series, which is kept as a folder.
        let cut = url.rfind('/')? + 1;
        let (p, _) = self.files.get(&url[..cut])?;
        let file = p.join(&url[cut..]);
        Some(if file.is_file() {
            Ok(file)
        } else {
            Err(url[..cut].to_owned())
        })
    }
}

/// The copies one Patina keeps: the list, the downloads and their progress.
pub struct Copies {
    index: PathBuf,
    state: Mutex<State>,
    /// This list, then others that are only read (the desktop app and the
    /// server on the same computer use each other's copies).
    known: Mutex<Vec<Known>>,
    me: Weak<Self>,
    started: AtomicBool,
}

impl LocalCopies for Copies {
    fn find(&self, url: &str) -> Option<PathBuf> {
        let mut wanted = None;
        let mut out = None;
        for k in lock(&self.known).iter_mut() {
            k.refresh();
            match k.find(url) {
                Some(Ok(p)) => {
                    out = Some(p);
                    break;
                }
                Some(Err(row)) => wanted = Some(row),
                None => {}
            }
        }
        if out.is_none()
            && let Some(row) = wanted
        {
            // Somebody is looking at it: fetch it next.
            for c in &mut lock(&self.state).copies {
                if let Some(&i) = c.by_url.get(&row)
                    && !c.done[i]
                    && !c.first.contains(&i)
                {
                    c.first.push_back(i);
                }
            }
        }
        out
    }
}

/// What a worker does next.
enum Task {
    /// Look at what is in the copy's folder.
    Check(String, PathBuf, Arc<Vec<LockRow>>),
    Fetch(Box<Job>),
}

struct Job {
    id: String,
    dir: PathBuf,
    i: usize,
    row: LockRow,
    /// Bytes other downloads into this copy still need.
    others: u64,
    halt: Arc<AtomicBool>,
    busy: Arc<AtomicUsize>,
}

impl Copies {
    /// The copies listed in `folder`/[`INDEX`], used from now on whenever a
    /// slide opens. `also` are other lists to read copies from. Unfinished
    /// copies carry on once [`Self::start`] is called.
    pub fn open(folder: &Path, also: &[PathBuf]) -> Arc<Self> {
        let index = folder.join(INDEX);
        let known = std::iter::once(index.clone())
            .chain(also.iter().map(|d| d.join(INDEX)))
            .map(Known::new)
            .collect();
        let c = Arc::new_cyclic(|me| Self {
            index,
            state: Mutex::default(),
            known: Mutex::new(known),
            me: me.clone(),
            started: AtomicBool::new(false),
        });
        c.sync();
        let dynamic: Arc<dyn LocalCopies> = c.clone();
        patina_slide::copies::register(&dynamic);
        c
    }

    /// Carry on with unfinished copies in the background, if there are any.
    pub fn start(&self) {
        if lock(&self.state).copies.is_empty() || self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        for _ in 0..AT_ONCE {
            let me = self.me.clone();
            std::thread::spawn(move || {
                while let Some(c) = me.upgrade() {
                    if !c.step() {
                        drop(c);
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
            });
        }
    }

    /// Notice copies another Patina or the command line has added, paused
    /// or removed.
    pub fn refresh(&self) {
        self.sync();
        self.start();
    }

    /// Follow the list on disk, which another Patina (or the command line)
    /// may have changed.
    fn sync(&self) {
        let now = stamp(&self.index);
        let mut st = lock(&self.state);
        if now == st.index {
            return;
        }
        let index = match read_index(&self.index) {
            Ok(i) => i,
            Err(e) => {
                st.problem = Some(e);
                return;
            }
        };
        st.problem = None;
        st.index = now;
        st.folder = index.folder;
        let mut old: Vec<Copy> = std::mem::take(&mut st.copies);
        for l in &index.copies {
            let m = stamp(&l.dir.join(MANIFEST));
            let kept = old
                .iter()
                .position(|c| c.id == l.id && c.dir == l.dir)
                .map(|i| old.swap_remove(i));
            let mut c = match kept {
                // The same rows, or a drive that is not there now.
                Some(c) if m == c.manifest || m.is_none() => c,
                kept => {
                    if let Some(c) = &kept {
                        c.halt.store(true, Ordering::SeqCst);
                    }
                    let (lock, missing) = match read_manifest(&l.dir) {
                        Ok(m) => (m, None),
                        Err(e) => (Lock::default(), Some(e)),
                    };
                    let mut c = Copy::new(l, lock, m);
                    if let Some(k) = kept {
                        // Downloads in hand stop and are picked up again.
                        c.hold = k.hold;
                        c.busy = k.busy;
                        c.settle = true;
                        c.first = k
                            .first
                            .iter()
                            .filter_map(|i| c.by_url.get(&k.rows[*i].url).copied())
                            .collect();
                    }
                    if missing.is_some() {
                        c.wait = Some((Instant::now(), gone(&l.dir)));
                    }
                    c
                }
            };
            if l.paused != c.paused {
                c.paused = l.paused;
                c.halt.store(true, Ordering::SeqCst);
                if !l.paused {
                    c.halt = Arc::default();
                    c.failed.clear();
                    c.wait = None;
                }
            }
            st.copies.push(c);
        }
        for c in old {
            c.halt.store(true, Ordering::SeqCst);
        }
    }

    /// Change the list on disk, then follow it.
    fn edit(&self, f: impl FnOnce(&mut Index)) -> Result<(), String> {
        let mut index = read_index(&self.index)?;
        f(&mut index);
        if let Some(d) = self.index.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let text = serde_json::to_string_pretty(&index).map_err(|e| e.to_string())?;
        write_whole(&self.index, &text)?;
        // Two edits within the clock's grain and of one length would look
        // the same.
        lock(&self.state).index = None;
        for k in lock(&self.known).iter_mut() {
            k.stamps.clear();
        }
        self.sync();
        Ok(())
    }

    /// The folder chosen last, for the next copy.
    pub fn last_folder(&self) -> Option<PathBuf> {
        lock(&self.state).folder.clone()
    }

    /// Where a copy of `id` is or would go: its own folder if there is one,
    /// else `folder/id`.
    pub fn folder_for(&self, id: &str, folder: &Path) -> PathBuf {
        lock(&self.state)
            .get(id)
            .map_or_else(|| folder.join(id), |c| c.dir.clone())
    }

    /// Bytes still to download for `rows` in the copy at `dir`.
    pub fn needed(rows: &[LockRow], dir: &Path) -> u64 {
        rows.iter()
            .map(|r| match (place(r, dir), inside(&r.key)) {
                (Some(p), Some(key)) => {
                    let row = LockRow { key, ..r.clone() };
                    crate::bytes_needed(&[&row], p.parent().unwrap_or(dir))
                }
                _ => 0,
            })
            .sum()
    }

    /// Keep a copy of `rows` of a dataset in `folder/<id>`, downloading in
    /// the background. A copy there already gets the rows added (and goes
    /// on where it is, whatever `folder` says). Refused when it does not
    /// fit.
    pub fn keep(
        &self,
        entry: &Entry,
        from: &Lock,
        rows: &[LockRow],
        folder: &Path,
    ) -> Result<CopyStatus, String> {
        if rows.is_empty() {
            return Err("nothing to copy".into());
        }
        if let Some(bad) = rows.iter().find(|r| inside(&r.key).is_none()) {
            return Err(format!("bad key {:?}", bad.key));
        }
        self.sync();
        let dir = self.folder_for(&entry.id, folder);
        if !dir.is_absolute() {
            return Err(format!("{}: give the folder's full path", dir.display()));
        }
        if lock(&self.state).deleting.contains(&dir) {
            return Err(format!(
                "the last copy in {} is still being deleted; try again in a moment",
                dir.display()
            ));
        }
        let before = match read_manifest(&dir) {
            Ok(m) => m.rows,
            // Listed, but its drive is not there: do not start a second one.
            Err(_) if lock(&self.state).get(&entry.id).is_some() => return Err(gone(&dir)),
            Err(_) => Vec::new(),
        };
        let new: HashSet<&str> = rows.iter().map(|r| r.url.as_str()).collect();
        let mut all: Vec<LockRow> = before
            .into_iter()
            .filter(|r| !new.contains(r.url.as_str()))
            .collect();
        all.extend(rows.iter().cloned());
        crate::check_space(Self::needed(&all, &dir), &dir)?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let manifest = Lock {
            catalog: entry.id.clone(),
            version: from.version.clone(),
            source: from.source.clone(),
            resolved: from.resolved.clone(),
            checksums: from.checksums.clone(),
            rows: all,
        };
        write_whole(&dir.join(MANIFEST), &manifest.to_tsv())?;
        self.edit(|i| {
            i.folder = dir.parent().map(Path::to_path_buf);
            i.copies.retain(|c| c.id != entry.id);
            i.copies.push(Listed {
                id: entry.id.clone(),
                title: entry.title.clone(),
                dir: dir.clone(),
                paused: false,
            });
        })?;
        self.start();
        self.status(&entry.id)
            .ok_or_else(|| "the copy was not kept".into())
    }

    /// Change whether a copy is paused, without downloading here.
    pub(crate) fn set_paused(&self, id: &str, paused: bool) -> Result<(), String> {
        self.sync();
        if self.status(id).is_none() {
            return Err(format!("there is no local copy of {id}"));
        }
        self.edit(|i| {
            for c in i.copies.iter_mut().filter(|c| c.id == id) {
                c.paused = paused;
            }
        })
    }

    /// See what is in every copy's folder, without downloading.
    pub(crate) fn look(&self) {
        let all: Vec<_> = lock(&self.state)
            .copies
            .iter()
            .map(|c| (c.id.clone(), c.dir.clone(), c.rows.clone()))
            .collect();
        for (id, dir, rows) in all {
            self.check(&id, &dir, &rows);
        }
    }

    /// Pause a copy, or carry on (which also tries failed files again).
    pub fn pause(&self, id: &str, paused: bool) -> Result<CopyStatus, String> {
        self.set_paused(id, paused)?;
        if !paused {
            let mut st = lock(&self.state);
            st.net = None;
            if let Some(c) = st.get(id) {
                c.failed.clear();
                c.wait = None;
            }
        }
        self.start();
        self.status(id)
            .ok_or_else(|| format!("there is no local copy of {id}"))
    }

    /// Stop keeping a copy of `id`; its slides stream again. With `delete`
    /// its files are deleted too, in the background: only the study's own,
    /// never anything else in the folder.
    pub fn remove(&self, id: &str, delete: bool) -> Result<(), String> {
        self.sync();
        let (dir, busy, rows) = {
            let mut st = lock(&self.state);
            let c = st
                .get(id)
                .ok_or_else(|| format!("there is no local copy of {id}"))?;
            (c.dir.clone(), c.busy.clone(), c.rows.clone())
        };
        if delete && !dir.join(MANIFEST).is_file() {
            return Err(gone(&dir));
        }
        self.edit(|i| i.copies.retain(|c| c.id != id))?;
        if delete {
            lock(&self.state).deleting.insert(dir.clone());
            let me = self.me.clone();
            std::thread::spawn(move || {
                // Downloads in hand stop at their next bytes.
                let until = Instant::now() + Duration::from_secs(120);
                while busy.load(Ordering::SeqCst) > 0 && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(50));
                }
                // Another Patina may be downloading into it; it lets go once
                // it sees that the copy is off the list.
                let hold = File::create(dir.join(HOLD)).ok();
                while let Some(f) = &hold
                    && matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock))
                    && Instant::now() < until
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                delete_files(&dir, &rows);
                if let Some(me) = me.upgrade() {
                    lock(&me.state).deleting.remove(&dir);
                }
            });
        }
        Ok(())
    }

    /// [`Self::remove`] with its files, returning once they are gone.
    pub(crate) fn remove_now(&self, id: &str) -> Result<(), String> {
        self.remove(id, true)?;
        while !lock(&self.state).deleting.is_empty() {
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    /// Every copy and how far it has come.
    pub fn statuses(&self) -> Vec<CopyStatus> {
        let st = lock(&self.state);
        let net = st.net.as_ref().map(|(_, _, w)| w.as_str());
        let rate = st.rate();
        st.copies.iter().map(|c| c.status(net, rate)).collect()
    }

    pub fn status(&self, id: &str) -> Option<CopyStatus> {
        self.statuses().into_iter().find(|c| c.id == id)
    }

    /// The list could not be read: why.
    pub fn problem(&self) -> Option<String> {
        lock(&self.state).problem.clone()
    }

    /// How many of `rows` the copy of `id` does not keep yet, and their
    /// bytes.
    pub fn not_kept(&self, id: &str, rows: &[LockRow]) -> (usize, u64) {
        let mut st = lock(&self.state);
        let Some(c) = st.get(id) else {
            return (rows.len(), rows.iter().map(|r| r.size).sum());
        };
        rows.iter()
            .filter(|r| !c.by_url.contains_key(&r.url))
            .fold((0, 0), |(n, b), r| (n + 1, b + r.size))
    }

    /// Bytes on disk of the `rows` the copy of `id` does not keep yet.
    pub fn not_kept_disk(&self, id: &str, rows: &[LockRow]) -> u64 {
        let mut st = lock(&self.state);
        let Some(c) = st.get(id) else {
            return rows.iter().map(LockRow::disk_size).sum();
        };
        rows.iter()
            .filter(|r| !c.by_url.contains_key(&r.url))
            .map(LockRow::disk_size)
            .sum()
    }

    /// Whether the copy of `url` was there when last looked at; cheap
    /// enough for every row of a table.
    pub fn has(&self, id: &str, url: &str) -> bool {
        lock(&self.state)
            .get(id)
            .is_some_and(|c| c.by_url.get(url).is_some_and(|&i| c.done[i]))
    }

    /// Do one thing; false when there is nothing to do now.
    fn step(&self) -> bool {
        self.sync();
        match self.next() {
            Some(Task::Check(id, dir, rows)) => {
                self.check(&id, &dir, &rows);
                true
            }
            Some(Task::Fetch(job)) => {
                let r = self.fetch(&job);
                job.busy.fetch_sub(1, Ordering::SeqCst);
                self.fetched(&job, r);
                true
            }
            None => false,
        }
    }

    fn next(&self) -> Option<Task> {
        let now = Instant::now();
        let mut st = lock(&self.state);
        let offline = st.net.as_ref().is_some_and(|(until, _, _)| *until > now);
        for c in &mut st.copies {
            if c.checking || c.wait.as_ref().is_some_and(|(until, _)| *until > now) {
                continue;
            }
            c.settle &= c.busy.load(Ordering::SeqCst) > 0;
            if !c.checked {
                c.checking = true;
                return Some(Task::Check(c.id.clone(), c.dir.clone(), c.rows.clone()));
            }
            if c.paused || offline || c.settle || c.whole() {
                continue;
            }
            if let Some(i) = c.next(now) {
                c.wait = None;
                let others = c
                    .doing
                    .iter()
                    .map(|(j, b)| c.rows[*j].size.saturating_sub(*b))
                    .sum();
                // The download counts what is there already.
                c.partial.remove(&i);
                c.doing.insert(i, 0);
                c.busy.fetch_add(1, Ordering::SeqCst);
                return Some(Task::Fetch(Box::new(Job {
                    id: c.id.clone(),
                    dir: c.dir.clone(),
                    i,
                    row: c.rows[i].clone(),
                    others,
                    halt: c.halt.clone(),
                    busy: c.busy.clone(),
                })));
            }
        }
        None
    }

    /// See which of a copy's files are there, and take hold of its folder.
    fn check(&self, id: &str, dir: &Path, rows: &Arc<Vec<LockRow>>) {
        let there = dir.join(MANIFEST).is_file();
        let mut hold = None;
        let mut wait = None;
        if !there {
            wait = Some(gone(dir));
        } else if lock(&self.state).get(id).is_some_and(|c| c.hold.is_none()) {
            // Disks that cannot lock files are used without.
            if let Ok(f) = File::create(dir.join(HOLD)) {
                match f.try_lock() {
                    Err(std::fs::TryLockError::WouldBlock) => {
                        wait = Some("another Patina on this computer is downloading it".into());
                    }
                    _ => hold = Some(f),
                }
            }
        }
        // Bytes there of each file: all of them only when it is finished.
        let have: Vec<u64> = if there {
            rows.iter()
                .map(|r| match place(r, dir) {
                    Some(p) if crate::complete(r, &p) => r.size,
                    _ => (r.size - Self::needed(std::slice::from_ref(r), dir).min(r.size))
                        .min(r.size.saturating_sub(1)),
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut st = lock(&self.state);
        let Some(c) = st.get(id).filter(|c| Arc::ptr_eq(&c.rows, rows)) else {
            return;
        };
        c.checking = false;
        if hold.is_some() {
            c.hold = hold;
        }
        if there {
            c.done = vec![false; rows.len()];
            (c.files_done, c.bytes_done) = (0, 0);
            c.partial.clear();
            for (i, n) in have.into_iter().enumerate() {
                if n == rows[i].size {
                    c.finish(i);
                } else if n > 0 {
                    c.partial.insert(i, n);
                }
            }
        }
        let whole = there && c.whole();
        // One that another Patina fills is looked at again and again.
        c.checked = (wait.is_none() || whole) && c.manifest.is_some();
        c.wait = wait
            .filter(|_| !whole)
            .map(|w| (Instant::now() + DISK_WAIT, w));
        if there && c.manifest.is_none() {
            // The drive is back: read its rows.
            st.index = None;
        }
    }

    fn fetch(&self, job: &Job) -> Result<(), FetchError> {
        if job.halt.load(Ordering::SeqCst) {
            return Err(FetchError::Stopped);
        }
        // Without this, a missing drive's folder would be made anew on the
        // computer's own disk.
        if !job.dir.join(MANIFEST).is_file() {
            return Err(FetchError::Disk(gone(&job.dir)));
        }
        let bad = || FetchError::File(format!("bad key {:?}", job.row.key));
        let key = inside(&job.row.key).ok_or_else(bad)?;
        let to = job.dir.join(key.trim_end_matches('/'));
        let into = to.parent().ok_or_else(bad)?;
        let row = LockRow {
            key,
            ..job.row.clone()
        };
        let need = crate::bytes_needed(&[&row], into).saturating_add(job.others);
        crate::check_space(need, &job.dir).map_err(FetchError::Disk)?;
        let stop = || job.halt.load(Ordering::SeqCst);
        let landed = |n: u64| {
            let mut st = lock(&self.state);
            // Bigger steps are bytes that were on disk already.
            if n <= 1 << 20 {
                st.land(n);
                st.net = None;
            }
            if let Some(b) = st.get(&job.id).and_then(|c| c.doing.get_mut(&job.i)) {
                *b += n;
            }
        };
        crate::fetch_watched(
            &row,
            into,
            Watch {
                stop: &stop,
                bytes: &landed,
            },
        )
        .map(|_| ())
    }

    fn fetched(&self, job: &Job, r: Result<(), FetchError>) {
        let now = Instant::now();
        let mut st = lock(&self.state);
        match &r {
            Ok(()) => st.net = None,
            Err(FetchError::Network(e)) => {
                let tries = st.net.as_ref().map_or(0, |(until, n, _)| {
                    // Downloads that fail together count once.
                    if *until > now { *n } else { *n + 1 }
                });
                let wait = (NET_WAIT.0 * 2u32.pow(tries.min(6))).min(NET_WAIT.1);
                st.net = Some((now + wait, tries, e.clone()));
            }
            _ => {}
        }
        let Some(c) = st.get(&job.id) else { return };
        // The copy's rows may have changed under this download.
        let Some(i) = c.by_url.get(&job.row.url).copied() else {
            return;
        };
        if c.rows.get(job.i).is_some_and(|x| x.url == job.row.url) {
            let had = c.doing.remove(&job.i).unwrap_or(0);
            if r.is_err() && had > 0 {
                c.partial.insert(i, had);
            }
        }
        match r {
            Ok(()) if c.rows[i].size == job.row.size => c.finish(i),
            Ok(()) | Err(FetchError::Stopped | FetchError::Network(_)) => {}
            Err(FetchError::Disk(e)) => {
                c.wait = Some((now + DISK_WAIT, e));
            }
            Err(FetchError::File(e)) => {
                let tries = c.failed.get(&i).map_or(0, |f| f.tries) + 1;
                c.failed.insert(
                    i,
                    Failed {
                        tries,
                        again: now + FILE_WAIT * tries,
                        why: e,
                    },
                );
            }
        }
    }
}

fn gone(dir: &Path) -> String {
    format!("{} is not there (is its drive connected?)", dir.display())
}

/// Delete a copy's files, its own two, and the folders that leaves empty.
fn delete_files(dir: &Path, rows: &[LockRow]) {
    let mut folders: HashSet<PathBuf> = HashSet::new();
    for r in rows {
        let Some(p) = place(r, dir) else { continue };
        if r.key.ends_with('/') {
            for f in std::fs::read_dir(&p).into_iter().flatten().flatten() {
                let name = f.file_name().to_string_lossy().to_lowercase();
                if name.ends_with(".dcm") || name.ends_with(".part") {
                    let _ = std::fs::remove_file(f.path());
                }
            }
            folders.insert(p.clone());
        } else {
            let mut part = p.clone().into_os_string();
            part.push(".part");
            let part = PathBuf::from(part);
            // An Aspera download is a folder until it is whole.
            let _ = if part.is_dir() {
                std::fs::remove_dir_all(&part)
            } else {
                std::fs::remove_file(&part)
            };
            let _ = std::fs::remove_file(&p);
        }
        let mut up = p.parent();
        while let Some(d) = up.filter(|d| d.starts_with(dir) && *d != dir) {
            folders.insert(d.to_path_buf());
            up = d.parent();
        }
    }
    let _ = std::fs::remove_file(dir.join(HOLD));
    let _ = std::fs::remove_file(dir.join(MANIFEST));
    let mut folders: Vec<PathBuf> = folders.into_iter().collect();
    // Deepest first; `remove_dir` refuses one that still holds something.
    folders.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in folders {
        let _ = std::fs::remove_dir(d);
    }
    let _ = std::fs::remove_dir(dir);
}

#[cfg(test)]
mod tests;
