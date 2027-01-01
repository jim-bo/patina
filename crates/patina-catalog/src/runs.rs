//! Spatial runs (Xenium and Visium HD): many files that are one slide with
//! its cells and genes.
//!
//! An instrument or pipeline writes a folder for each section. Studies publish
//! it file by file, or as archives, under names of their own and seldom
//! complete. A run's address says where the files are that Patina reads and
//! what the layout needs, and fetching it puts the folder back together, which
//! `patina_analysis::xenium` or `patina_analysis::visium_hd` then opens:
//!
//! - `https://host/GSM1_a_{cells.parquet=cells.parquet.gz,cell_feature_matrix.h5}`:
//!   files that share the beginning of their address. Before the `=` is the
//!   name in the run, after it the rest of the address where that differs.
//!   A file that is gzipped there and not in the run is unpacked.
//! - `https://host/a.zip#outs/{cells.parquet,...}`: files in a zip archive,
//!   of which only these are downloaded. A run in two archives is
//!   `https://host/a_{cells.parquet=cells.zip#cells.parquet,...}`.
//! - `https://host/a_{tissue_image.btf=tissue_image.btf,outs/segmented_outputs/cell_segmentations.geojson=segmented_outputs.tar.gz#segmented_outputs/cell_segmentations.geojson,...}`:
//!   files mixed with named members of one or more tar archives. Each tar
//!   archive is streamed once, unwanted members (such as `cloupe.cloupe`) are
//!   never written to disk, and streaming stops as soon as every named member
//!   has been extracted.
//! - `https://host/a.tar.gz#{}`: an archive that can't be read in parts. All
//!   of it is downloaded, and what a run needs is kept.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};

use crate::LockRow;
use crate::fetch::{FetchError, FetchOutcome, Watch, https};
use crate::zipped::{Member, Steady, find, members, open_member};

/// Written last into the folder of a run: the address it came from.
const DONE: &str = "patina-run.txt";

/// What a run needs of an archive, by the end of the names there. The stack
/// of focal planes is not among them, as a whole run has the image in focus.
const NEEDED: [&str; 9] = [
    "experiment.xenium",
    "cells.parquet",
    "cells.csv.gz",
    "cell_boundaries.parquet",
    "cell_boundaries.csv.gz",
    "nucleus_boundaries.parquet",
    "nucleus_boundaries.csv.gz",
    "cell_feature_matrix.h5",
    "transcripts.parquet",
];

/// The address of a run, taken apart.
#[derive(Debug, PartialEq, Eq)]
enum Run<'a> {
    /// Each file's name in the run, and its address: of a file, or of a file
    /// in a zip or tar archive (`<archive>#<name there>`).
    Files(Vec<(&'a str, String)>),
    /// A tar archive, and what the names in it start with.
    Tar(&'a str, &'a str),
}

impl LockRow {
    /// Whether this is a spatial run (Xenium or Visium HD), which is fetched
    /// whole and then opened with its cells.
    pub fn is_run(&self) -> bool {
        self.role == "slide" && split(&self.url).is_some()
    }

    /// Whether opening this means fetching it whole first: a run, or a CT,
    /// MR or PET scan.
    pub fn opens_whole(&self) -> bool {
        self.role == "series" || self.is_run()
    }

    /// The files on the web that a run comes from, each archive once.
    pub(crate) fn run_files(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut files = Vec::new();
        match split(&self.url) {
            Some(Run::Files(entries)) => {
                for (_, url) in entries {
                    let base = url.split('#').next().unwrap_or(&url).to_owned();
                    if seen.insert(base.clone()) {
                        files.push(base);
                    }
                }
            }
            Some(Run::Tar(tar, _)) => files.push(tar.to_owned()),
            None => {}
        }
        files
    }
}

fn split(url: &str) -> Option<Run<'_>> {
    let (base, files) = url.strip_suffix('}')?.split_once('{')?;
    if !base.starts_with("https://") && !(cfg!(test) && base.starts_with("http://")) {
        return None;
    }
    if files.is_empty() {
        // Only of a tar archive can the names be left open.
        let (tar, inside) = base.split_once('#')?;
        return is_tar(tar).then_some(Run::Tar(tar, inside));
    }
    let plain = |name: &str| {
        let mut parts = Path::new(name).components();
        !name.is_empty()
            && !name.contains(['\\', ':'])
            && parts.all(|c| matches!(c, Component::Normal(_)))
    };
    let files = files.split(',').map(|f| {
        let (to, rest) = f.split_once('=').unwrap_or((f, f));
        plain(to).then(|| (to, format!("{base}{rest}")))
    });
    files.collect::<Option<_>>().map(Run::Files)
}

/// An archive that can only be read from its start.
fn is_tar(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    url.contains(".tar") || url.contains(".tgz")
}

/// The name in the run of a file that a tar archive has under `path`.
fn needed(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    // What a Mac adds to an archive for each file.
    if name.starts_with("._") {
        return None;
    }
    let folder = path.parent().and_then(Path::file_name);
    if folder.is_some_and(|f| f == "morphology_focus") && name.ends_with(".ome.tif") {
        return Some(Path::new("morphology_focus").join(name));
    }
    if name.ends_with("morphology_focus.ome.tif") {
        return Some("morphology_focus.ome.tif".into());
    }
    let is = |n: &&&str| {
        // `P1_cells.csv.gz`, but not `tumour-cells.csv.gz` of some analysis
        // in a folder further down.
        name.strip_suffix(**n)
            .is_some_and(|before| before.is_empty() || before.ends_with('_'))
    };
    NEEDED.iter().find(is).map(PathBuf::from)
}

/// Whether all of the run at `row`'s address is in `folder`.
pub(crate) fn complete(row: &LockRow, folder: &Path) -> bool {
    let from = std::fs::read_to_string(folder.join(DONE));
    from.is_ok_and(|from| from.lines().next() == Some(row.url.as_str()))
}

/// What the catalog calls the run that `image` is the image of, if it was
/// fetched from there: the file's own name is the same in every run.
pub fn run_name(image: &Path) -> Option<String> {
    let of = image.ancestors().skip(1).take(2);
    let mut from = of.filter_map(|d| std::fs::read_to_string(d.join(DONE)).ok());
    let name = from.next()?.lines().nth(1)?.trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// The dataset that the run of `image` is from, and what the catalog calls
/// it there, if it was fetched from the catalog.
pub fn run_dataset(image: &Path) -> Option<(String, String)> {
    let of = image.ancestors().skip(1).take(2);
    let mut from = of.filter_map(|d| std::fs::read_to_string(d.join(DONE)).ok());
    let text = from.next()?;
    let url = text.lines().next()?;
    crate::builtin().iter().find_map(|e| {
        if e.source.adapter != "xenium" {
            return None;
        }
        let table = crate::table::table(e).ok()??;
        let row = table.find("url", url)?;
        Some((e.id.clone(), table.get(row, "slide").to_owned()))
    })
}

fn on_disk(p: &Path, e: impl std::fmt::Display) -> FetchError {
    FetchError::Disk(format!("{}: {e}", p.display()))
}

/// Fetch the run into the folder `dest`. Files that are there from an
/// earlier try are kept.
pub(crate) fn fetch(row: &LockRow, dest: &Path, w: Watch<'_>) -> Result<FetchOutcome, FetchError> {
    let done = |downloaded, checked: &str| FetchOutcome {
        path: dest.to_owned(),
        downloaded,
        checked: checked.into(),
    };
    if complete(row, dest) {
        (w.bytes)(row.size);
        return Ok(done(false, "fetched before"));
    }
    let run = split(&row.url)
        .ok_or_else(|| FetchError::File(format!("{}: not the address of a run", row.url)))?;
    std::fs::create_dir_all(dest).map_err(|e| on_disk(dest, e))?;
    match run {
        Run::Tar(tar, inside) => from_tar(tar, inside, dest, w)?,
        Run::Files(files) => {
            let mut zips = Zips::default();
            let mut done_tars = BTreeSet::new();
            for (to, url) in &files {
                let to_path = dest.join(to);
                if let Some((archive, name)) = url.split_once('#') {
                    if is_tar(archive) {
                        if !done_tars.insert(archive.to_owned()) {
                            continue;
                        }
                        let wanted: Vec<(&str, &str)> = files
                            .iter()
                            .filter_map(|(t, u)| {
                                u.split_once('#')
                                    .filter(|(a, _)| *a == archive)
                                    .map(|(_, m)| (*t, m))
                            })
                            .collect();
                        from_tar_members(archive, &wanted, dest, w)?;
                        continue;
                    }
                    let m = zips.find(archive, name)?;
                    file(&to_path, m.size, w, |out| {
                        copy(open_member(archive, &m)?, out, w, archive, true)
                    })?;
                    continue;
                }
                let url = https(url).map_err(FetchError::File)?;
                let packed = url.ends_with(".gz") && to_path.extension().is_none_or(|e| e != "gz");
                let from = Steady::whole(&url)?;
                file(&to_path, from.left(), w, |out| {
                    let from = Counted(from, w);
                    match packed {
                        true => copy(flate2::read::MultiGzDecoder::new(from), out, w, &url, false),
                        false => copy(from, out, w, &url, false),
                    }
                })?;
            }
        }
    }
    let at = dest.join(DONE);
    std::fs::write(&at, format!("{}\n{}\n", row.url, row.slide)).map_err(|e| on_disk(&at, e))?;
    Ok(done(true, "size, and the archives' own checksums"))
}

/// What is in the zip archives of a run, each listed once.
#[derive(Default)]
struct Zips(BTreeMap<String, Vec<Member>>);

impl Zips {
    fn find(&mut self, zip: &str, name: &str) -> Result<Member, FetchError> {
        if !self.0.contains_key(zip) {
            self.0.insert(zip.to_owned(), members(zip)?);
        }
        find(zip, &self.0[zip], name).cloned()
    }
}

/// Make the file `to` with `fill`, under another name until it is whole.
fn file(
    to: &Path,
    size: u64,
    w: Watch<'_>,
    fill: impl FnOnce(&mut std::fs::File) -> Result<(), FetchError>,
) -> Result<(), FetchError> {
    if to.is_file() {
        (w.bytes)(size);
        return Ok(());
    }
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder).map_err(|e| on_disk(folder, e))?;
    }
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let mut out = std::fs::File::create(&part).map_err(|e| on_disk(&part, e))?;
    fill(&mut out)?;
    out.sync_all().map_err(|e| on_disk(&part, e))?;
    std::fs::rename(&part, to).map_err(|e| on_disk(to, e))
}

/// Copy all of `from`; `count` its bytes, if they are not counted already.
fn copy(
    mut from: impl Read,
    out: &mut std::fs::File,
    w: Watch<'_>,
    url: &str,
    count: bool,
) -> Result<(), FetchError> {
    let mut buf = vec![0u8; 256 << 10];
    loop {
        if (w.stop)() {
            return Err(FetchError::Stopped);
        }
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(FetchError::Network(format!("{url}: {e}"))),
        };
        out.write_all(&buf[..n])
            .map_err(|e| FetchError::Disk(e.to_string()))?;
        if count {
            (w.bytes)(n as u64);
        }
    }
}

/// Counts the bytes that come through it as downloaded.
struct Counted<'a, R>(R, Watch<'a>);

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if (self.1.stop)() {
            return Err(std::io::Error::other("stopped"));
        }
        let n = self.0.read(buf)?;
        (self.1.bytes)(n as u64);
        Ok(n)
    }
}

/// Go through a tar archive and keep what a run needs.
fn from_tar(url: &str, inside: &str, dest: &Path, w: Watch<'_>) -> Result<(), FetchError> {
    let e = |e: std::io::Error| match (w.stop)() {
        true => FetchError::Stopped,
        false => FetchError::Network(format!("{url}: {e}")),
    };
    let mut from = BufReader::with_capacity(256 << 10, Counted(Steady::whole(url)?, w));
    // Some are called .tar.gz and are not gzipped.
    let packed = from.fill_buf().map_err(e)?.starts_with(&[0x1f, 0x8b]);
    let from: Box<dyn Read> = match packed {
        true => Box::new(flate2::bufread::MultiGzDecoder::new(from)),
        false => Box::new(from),
    };
    let mut tar = tar::Archive::new(from);
    // The folder there that the run is.
    let mut folder: Option<PathBuf> = None;
    for f in tar.entries().map_err(e)? {
        let mut f = f.map_err(e)?;
        let path = f.path().map_err(e)?.into_owned();
        let under = path.to_string_lossy().starts_with(inside);
        let Some(name) = needed(&path).filter(|_| under && f.header().entry_type().is_file())
        else {
            continue;
        };
        let of = path.ancestors().nth(name.components().count());
        let of = of.unwrap_or(Path::new("")).to_owned();
        if *folder.get_or_insert_with(|| of.clone()) != of {
            return Err(FetchError::File(format!(
                "{url}: there is more than one Xenium run in it"
            )));
        }
        file(&dest.join(name), 0, w, |out| {
            copy(&mut f, out, w, url, false)
        })?;
    }
    if folder.is_none() {
        return Err(FetchError::File(format!(
            "{url}: there is no Xenium run in it"
        )));
    }
    Ok(())
}

/// Stream a tar archive once, keeping only the named `wanted` members
/// (`(dest_rel_path, archive_member_path)`), and stopping as soon as every
/// requested member has been extracted.
fn from_tar_members(
    url: &str,
    wanted: &[(&str, &str)],
    dest: &Path,
    w: Watch<'_>,
) -> Result<(), FetchError> {
    let url = https(url).map_err(FetchError::File)?;
    let steady = Steady::whole(&url)?;
    let total = steady.left();
    let mut remaining: BTreeMap<&str, &str> = BTreeMap::new();
    for &(to, member) in wanted {
        if !dest.join(to).is_file() {
            remaining.insert(member.trim_start_matches("./"), to);
        }
    }
    if remaining.is_empty() {
        (w.bytes)(total);
        return Ok(());
    }
    let e = |e: std::io::Error| match (w.stop)() {
        true => FetchError::Stopped,
        false => FetchError::Network(format!("{url}: {e}")),
    };
    let mut from = BufReader::with_capacity(256 << 10, Counted(steady, w));
    let packed = from.fill_buf().map_err(e)?.starts_with(&[0x1f, 0x8b]);
    let from: Box<dyn Read> = match packed {
        true => Box::new(flate2::bufread::MultiGzDecoder::new(from)),
        false => Box::new(from),
    };
    let mut tar = tar::Archive::new(from);
    for f in tar.entries().map_err(e)? {
        let mut f = f.map_err(e)?;
        let path = f.path().map_err(e)?.into_owned();
        if !f.header().entry_type().is_file() {
            continue;
        }
        let key = path.to_string_lossy();
        let norm = key.trim_start_matches("./");
        let Some(to) = remaining.remove(norm) else {
            continue;
        };
        file(&dest.join(to), 0, w, |out| {
            copy(&mut f, out, w, &url, false)
        })?;
        if remaining.is_empty() {
            break;
        }
    }
    if !remaining.is_empty() {
        let missing: Vec<&str> = remaining.into_keys().collect();
        return Err(FetchError::File(format!(
            "{url}: missing {} in archive",
            missing.join(", ")
        )));
    }
    Ok(())
}

/// How many bytes the run at `url` is now, at its publisher's; none if it
/// is not the address of a run.
pub(crate) fn size(url: &str) -> Option<Result<u64, FetchError>> {
    let whole = |url: &str| Ok(Steady::whole(&https(url).map_err(FetchError::File)?)?.left());
    Some(match split(url)? {
        Run::Tar(tar, _) => whole(tar),
        Run::Files(files) => {
            let mut zips = Zips::default();
            let mut seen_tars = BTreeSet::new();
            let mut size = |(_, url): &(&str, String)| match url.split_once('#') {
                Some((archive, _)) if is_tar(archive) => {
                    if seen_tars.insert(archive.to_owned()) {
                        whole(archive)
                    } else {
                        Ok(0)
                    }
                }
                Some((zip, name)) => zips.find(zip, name).map(|m| m.size),
                None => whole(url),
            };
            files.iter().map(&mut size).sum()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Serve `files` by ranges, giving up in the middle of every third long
    /// answer, as a publisher's connection may.
    fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let files: HashMap<String, Vec<u8>> = (files.into_iter())
            .map(|(n, d)| (format!("/{n}"), d))
            .collect();
        std::thread::spawn(move || {
            let mut long = 0;
            for (n, s) in l.incoming().enumerate() {
                let mut s = s.unwrap();
                // As the BioImage Archive's does at times: no answer at all.
                if n % 4 == 0 {
                    continue;
                }
                let mut lines = BufReader::new(s.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                let Some(data) = files.get(first.split(' ').nth(1).unwrap()) else {
                    let _ = s.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                };
                let mut want = (0, data.len() - 1);
                for line in lines.map_while(Result::ok) {
                    if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        let (a, b) = r.split_once('-').unwrap();
                        want = (a.parse().unwrap(), b.parse().unwrap());
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                // As 10x Genomics' does at times: all of it, not the part.
                if n % 4 == 2 {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len()
                    );
                    let _ = s.write_all(head.as_bytes());
                    continue;
                }
                let mut part = &data[want.0..=want.1.min(data.len() - 1)];
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                    part.len(),
                    want.0,
                    want.1,
                    data.len()
                );
                if part.len() > 50_000 {
                    long += 1;
                    if long % 3 == 1 {
                        part = &part[..part.len() / 2];
                    }
                }
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(part);
            }
        });
        url
    }

    fn gz(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    /// An image that does not pack well.
    fn image() -> Vec<u8> {
        (0..200_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect()
    }

    fn row(url: String, size: u64) -> LockRow {
        LockRow {
            key: "study/one/".into(),
            url,
            size,
            slide: "Patient 1, before".into(),
            role: "slide".into(),
            action: "download".into(),
            ..Default::default()
        }
    }

    /// Fetch the run and read back its files; how many bytes were counted.
    fn fetched(row: &LockRow) -> (HashMap<String, Vec<u8>>, u64) {
        assert!(row.is_run(), "{}", row.url);
        let dir = tempfile::tempdir().unwrap();
        let bytes = AtomicU64::new(0);
        let w = Watch {
            stop: &|| false,
            bytes: &|n| {
                bytes.fetch_add(n, Ordering::Relaxed);
            },
        };
        let got = crate::fetch_watched(row, dir.path(), w).unwrap();
        assert_eq!(got.path, dir.path().join("one"));
        assert!(got.downloaded && crate::complete(row, &got.path));
        let again = crate::fetch(row, dir.path()).unwrap();
        assert!(!again.downloaded);
        // One made of other files is another run.
        let other = self::row(row.url.replace('{', "{x,"), 1);
        assert!(!crate::complete(&other, &got.path));
        // Its image is called what the catalog calls the run.
        for image in ["a.ome.tif", "morphology_focus/a.ome.tif"] {
            let name = run_name(&got.path.join(image));
            assert_eq!(name.as_deref(), Some("Patient 1, before"));
        }
        assert_eq!(run_name(&dir.path().join("a.ome.tif")), None);
        let mut files = HashMap::new();
        for folder in ["", "morphology_focus"] {
            for f in std::fs::read_dir(got.path.join(folder))
                .into_iter()
                .flatten()
            {
                let f = f.unwrap();
                if f.path().is_file() {
                    let name = Path::new(folder).join(f.file_name());
                    let name = name.to_string_lossy().into_owned();
                    files.insert(name, std::fs::read(f.path()).unwrap());
                }
            }
        }
        assert!(files.remove(DONE).is_some());
        (files, bytes.into_inner())
    }

    #[test]
    fn a_run_is_put_together_from_single_files() {
        let (packed, cells) = (gz(&image()), gz(b"cell_id\na-1\n"));
        let size = (packed.len() + cells.len() + 6) as u64;
        let host = serve(vec![
            ("GSM1_P1_morphology.ome.tif.gz", packed),
            ("GSM1_P1_cells.csv.gz", cells.clone()),
            ("GSM1_P1_cell_feature_matrix.h5", b"counts".to_vec()),
        ]);
        let url = format!(
            "{host}/GSM1_P1_{{morphology.ome.tif=morphology.ome.tif.gz,cells.csv.gz,cell_feature_matrix.h5}}"
        );
        assert_eq!(super::size(&url).unwrap().unwrap(), size);
        let (files, bytes) = fetched(&row(url.clone(), size));
        assert_eq!(files["morphology.ome.tif"], image());
        // Left packed, as the instrument writes it.
        assert_eq!(files["cells.csv.gz"], cells);
        assert_eq!((files.len(), bytes), (3, size));

        let gone = row(url.replace("h5}", "h5,gone.csv}"), size);
        let dir = tempfile::tempdir().unwrap();
        assert!(crate::fetch(&gone, dir.path()).unwrap_err().contains("404"));
        assert!(!crate::complete(&gone, &dir.path().join("one")));
    }

    #[test]
    fn a_run_comes_out_of_a_zip() {
        let data = crate::zipped::tests::zip(&[
            (
                "outs/morphology_focus/morphology_focus_0000.ome.tif",
                &image(),
                true,
            ),
            ("outs/cells.parquet", b"cells", false),
            ("outs/analysis.html", b"not needed", true),
        ]);
        let host = serve(vec![("a.zip", data)]);
        let focus = "morphology_focus/morphology_focus_0000.ome.tif";
        let url = format!("{host}/a.zip#outs/{{{focus},cells.parquet}}");
        assert_eq!(super::size(&url).unwrap().unwrap(), 200_005);
        let (files, bytes) = fetched(&row(url, 200_005));
        assert_eq!(files[focus], image());
        assert_eq!(files["cells.parquet"], b"cells");
        assert_eq!((files.len(), bytes), (2, 200_005));
    }

    #[test]
    fn a_run_is_picked_out_of_a_tar_archive() {
        let mut tar = tar::Builder::new(Vec::new());
        let image = image();
        let files: [(&str, &[u8]); 7] = [
            ("P1/._cells.csv.gz", b"a Mac's"),
            ("P1/morphology.ome.tif", b"the stack"),
            ("P1/P1_cells.csv.gz", b"cells"),
            ("P1/morphology_focus/morphology_focus_0000.ome.tif", &image),
            ("P1/transcripts.csv.gz", b"the other form"),
            ("P1/aux_outputs/overview_scan.png", b"overview"),
            ("P2/cells.csv.gz", b"another run's"),
        ];
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            tar.append_data(&mut h, name, data).unwrap();
        }
        let plain = tar.into_inner().unwrap();
        let packed = gz(&plain);
        let (size, unpacked) = (packed.len() as u64, plain.len() as u64);
        let host = serve(vec![("a.tar.gz", packed), ("plain.tar.gz", plain)]);
        let url = format!("{host}/a.tar.gz#P1/{{}}");
        assert_eq!(super::size(&url).unwrap().unwrap(), size);
        let (files, bytes) = fetched(&row(url, size));
        assert_eq!(files["cells.csv.gz"], b"cells");
        assert_eq!(
            files["morphology_focus/morphology_focus_0000.ome.tif"],
            image
        );
        assert_eq!((files.len(), bytes), (2, size));

        let (files, _) = fetched(&row(format!("{host}/plain.tar.gz#P1/{{}}"), unpacked));
        assert_eq!(files["cells.csv.gz"], b"cells");

        // Which of the two runs is meant has to be said.
        let dir = tempfile::tempdir().unwrap();
        let both = row(format!("{host}/a.tar.gz#{{}}"), size);
        let e = crate::fetch(&both, dir.path()).unwrap_err();
        assert!(e.contains("more than one"), "{e}");
    }

    #[test]
    fn a_visium_hd_run_mixes_image_and_named_tar_members() {
        let mut tar = tar::Builder::new(Vec::new());
        let img = image();
        let cloupe = vec![b'x'; 50_000];
        let trailing = vec![b'z'; 50_000];
        let entries: [(&str, &[u8]); 6] = [
            ("segmented_outputs/analysis/pca.csv", b"skip-analysis"),
            (
                "segmented_outputs/cell_segmentations.geojson",
                b"cells-json",
            ),
            ("segmented_outputs/cloupe.cloupe", &cloupe),
            (
                "segmented_outputs/filtered_feature_cell_matrix.h5",
                b"counts-h5",
            ),
            (
                "segmented_outputs/spatial/scalefactors_json.json",
                b"{\"microns_per_pixel\":0.27}",
            ),
            ("segmented_outputs/zzz_trailing_unused.bin", &trailing),
        ];
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            tar.append_data(&mut h, name, data).unwrap();
        }
        let packed = gz(&tar.into_inner().unwrap());
        let expected_size = (img.len() + packed.len()) as u64;
        let host = serve(vec![
            ("Run_tissue_image.btf", img.clone()),
            ("Run_segmented_outputs.tar.gz", packed),
        ]);
        let url = format!(
            "{host}/Run_{{tissue_image.btf=tissue_image.btf,\
             outs/segmented_outputs/cell_segmentations.geojson=segmented_outputs.tar.gz#segmented_outputs/cell_segmentations.geojson,\
             outs/segmented_outputs/filtered_feature_cell_matrix.h5=segmented_outputs.tar.gz#segmented_outputs/filtered_feature_cell_matrix.h5,\
             outs/segmented_outputs/spatial/scalefactors_json.json=segmented_outputs.tar.gz#segmented_outputs/spatial/scalefactors_json.json}}"
        );
        // Size counts the shared tar archive once, not once per member.
        assert_eq!(super::size(&url).unwrap().unwrap(), expected_size);
        let r = row(url.clone(), expected_size);
        assert_eq!(r.run_files().len(), 2);

        let dir = tempfile::tempdir().unwrap();
        let bytes = AtomicU64::new(0);
        let w = Watch {
            stop: &|| false,
            bytes: &|n| {
                bytes.fetch_add(n, Ordering::Relaxed);
            },
        };
        let got = crate::fetch_watched(&r, dir.path(), w).unwrap();
        assert!(got.downloaded && crate::complete(&r, &got.path));
        assert_eq!(
            std::fs::read(got.path.join("tissue_image.btf")).unwrap(),
            img
        );
        assert_eq!(
            std::fs::read(
                got.path
                    .join("outs/segmented_outputs/cell_segmentations.geojson")
            )
            .unwrap(),
            b"cells-json"
        );
        assert_eq!(
            std::fs::read(
                got.path
                    .join("outs/segmented_outputs/filtered_feature_cell_matrix.h5")
            )
            .unwrap(),
            b"counts-h5"
        );
        assert_eq!(
            std::fs::read(
                got.path
                    .join("outs/segmented_outputs/spatial/scalefactors_json.json")
            )
            .unwrap(),
            b"{\"microns_per_pixel\":0.27}"
        );
        // cloupe.cloupe and analysis files are never written to disk.
        assert!(
            !got.path
                .join("outs/segmented_outputs/cloupe.cloupe")
                .exists()
        );
        assert!(
            !got.path
                .join("outs/segmented_outputs/analysis/pca.csv")
                .exists()
        );
        assert_eq!(
            run_name(&got.path.join("tissue_image.btf")).as_deref(),
            Some("Patient 1, before")
        );
        assert!(bytes.into_inner() <= expected_size);

        // Partial resume: if patina-run.txt and one extracted tar member are
        // missing, fetching again keeps already-landed files and restores only
        // the missing member.
        std::fs::remove_file(got.path.join(DONE)).unwrap();
        std::fs::remove_file(
            got.path
                .join("outs/segmented_outputs/filtered_feature_cell_matrix.h5"),
        )
        .unwrap();
        assert!(!crate::complete(&r, &got.path));
        let resumed = crate::fetch(&r, dir.path()).unwrap();
        assert!(resumed.downloaded && crate::complete(&r, &resumed.path));
        assert_eq!(
            std::fs::read(
                resumed
                    .path
                    .join("outs/segmented_outputs/filtered_feature_cell_matrix.h5")
            )
            .unwrap(),
            b"counts-h5"
        );
        assert!(
            !resumed
                .path
                .join("outs/segmented_outputs/cloupe.cloupe")
                .exists()
        );

        // A missing member in the archive fails cleanly.
        let missing = row(
            url.replace(
                "scalefactors_json.json}",
                "scalefactors_json.json,outs/segmented_outputs/nope.geojson=segmented_outputs.tar.gz#segmented_outputs/nope.geojson}",
            ),
            expected_size,
        );
        let dir2 = tempfile::tempdir().unwrap();
        let err = crate::fetch(&missing, dir2.path()).unwrap_err();
        assert!(
            err.contains("missing") && err.contains("nope.geojson"),
            "{err}"
        );
    }

    #[test]
    fn addresses() {
        assert!(split("https://h/a_{b,c=d}").is_some());
        for bad in [
            "https://h/a.tif",
            "https://h/a_{}",
            "https://h/a.zip#x/{}",
            "https://h/{../b}",
            "https://h/{/etc/b}",
            "https://h/{c:\\b}",
            "s3://b/a_{b}",
            "file:///a_{b}",
        ] {
            assert_eq!(split(bad), None, "{bad}");
        }
    }
}
