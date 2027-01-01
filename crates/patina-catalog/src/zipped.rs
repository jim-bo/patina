//! One file out of a zip archive at its publisher's, without the rest.
//!
//! A zip keeps its table of contents at the end and packs each file by
//! itself, so where the host answers range requests, a 95 MB slide can be had
//! from a 77 GB archive by asking for the table and then for that slide. Such
//! a file's address is the archive's with `#` and the file's name in it:
//! `https://host/valid.zip#valid/90_ER_val.tif`.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use crate::fetch::{FetchError, Watch, download_agent, no_page};

/// A file in an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Member {
    pub name: String,
    /// 0 stored, 8 deflated.
    method: u16,
    pub crc32: u32,
    /// Bytes in the archive.
    packed: u64,
    /// Bytes once unpacked.
    pub size: u64,
    /// Where its own header starts.
    offset: u64,
}

/// The longest end-of-archive record, with its comment.
const TAIL: u64 = 65_557 + 20;
/// An archive up to this size is had whole, once, when a file of it is asked
/// for: hundreds of slides' outlines then take one request, not three each.
const MOST_KEPT: u64 = 32 << 20;
/// More table than any archive in the catalog has, by far.
const MOST_TABLE: u64 = 64 << 20;

/// `https://host/a.zip#dir/b.tif` as the archive and the file in it.
pub(crate) fn split(url: &str) -> Option<(&str, &str)> {
    let (zip, member) = url.split_once('#')?;
    (zip.ends_with(".zip") && !member.is_empty()).then_some((zip, member))
}

fn le(b: &[u8], at: usize, n: usize) -> Option<u64> {
    let b = b.get(at..at.checked_add(n)?)?;
    Some(b.iter().rev().fold(0, |v, &x| v << 8 | u64::from(x)))
}

/// The archive a file was last taken from: all of it if it is small, or what is
/// in it, so that the next file of it asks for no more than that file.
#[derive(Clone)]
enum Kept {
    Whole(Arc<Vec<u8>>),
    Table(Arc<Vec<Member>>),
}
static KEPT: Mutex<Option<(String, Kept)>> = Mutex::new(None);

/// Get the archive at `zip` whole if it is small and not here yet. Others who
/// want a file of it meanwhile wait for it.
fn keep(zip: &str) -> Result<Kept, FetchError> {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((url, k)) = &*kept
        && url == zip
    {
        return Ok(k.clone());
    }
    *kept = None;
    let (_, len) = range(zip, 0, 1)?;
    let got = if len <= MOST_KEPT {
        Kept::Whole(Arc::new(range(zip, 0, len)?.0))
    } else {
        Kept::Table(Arc::new(members(zip)?))
    };
    *kept = Some((zip.to_owned(), got.clone()));
    Ok(got)
}

/// Bytes `from..to` of `url`, and how long the whole is. A connection that is
/// lost is tried again a few times, as some hosts drop every tenth or so.
fn range(url: &str, from: u64, to: u64) -> Result<(Vec<u8>, u64), FetchError> {
    let mut wait = if cfg!(test) { 1 } else { 1000 };
    let mut left = 3;
    loop {
        let got = ranged(url, from, to).and_then(|(reader, total)| {
            let mut out = Vec::new();
            reader
                .take(to - from)
                .read_to_end(&mut out)
                .map_err(|e| FetchError::Network(format!("{url}: {e}")))?;
            Ok((out, total))
        });
        match got {
            Err(FetchError::Network(_)) if left > 0 => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                (left, wait) = (left - 1, wait * 2);
            }
            got => return got,
        }
    }
}

/// The bytes as they come. A host that answers with the whole file is asked
/// again: 10x Genomics' does so for its largest archives when nobody asked for
/// them lately, and gives the part a moment later.
fn ranged(url: &str, from: u64, to: u64) -> Result<(impl Read + use<>, u64), FetchError> {
    let mut left = 3;
    let (resp, total) = loop {
        let resp = download_agent()
            .get(url)
            .header("Range", &format!("bytes={from}-{}", to.saturating_sub(1)))
            .call()
            .map_err(|e| FetchError::from_source(format!("{url}: {e}")))?;
        no_page(&resp, url)?;
        let total = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|v| v.parse().ok());
        match (resp.status().as_u16(), total) {
            (206, Some(total)) => break (resp, total),
            (200, _) if left > 0 => {
                left -= 1;
                let wait = if cfg!(test) { 1 } else { 1000 };
                std::thread::sleep(std::time::Duration::from_millis(wait));
            }
            _ => {
                return Err(FetchError::File(format!(
                    "{url}: the host does not give parts of a file, which this needs"
                )));
            }
        }
    };
    let body = resp.into_body().into_with_config().limit(u64::MAX);
    Ok((body.reader(), total))
}

/// The files in the archive at `url`.
pub(crate) fn members(url: &str) -> Result<Vec<Member>, FetchError> {
    let (_, len) = range(url, 0, 1)?;
    let (tail, _) = range(url, len.saturating_sub(TAIL), len)?;
    let bad = || FetchError::File(format!("{url}: not a zip archive Patina can read"));
    let (at, size) = table_place(&tail).ok_or_else(bad)?;
    if size > MOST_TABLE || at.checked_add(size).is_none_or(|end| end > len) {
        return Err(bad());
    }
    let (table, _) = range(url, at, at + size)?;
    parse_table(&table).ok_or_else(bad)
}

/// Where the table of contents is, from the archive's last bytes.
fn table_place(tail: &[u8]) -> Option<(u64, u64)> {
    let last = |sign: &[u8]| tail.windows(4).rposition(|w| w == sign);
    let end = last(b"PK\x05\x06")?;
    let (size, at) = (le(tail, end + 12, 4)?, le(tail, end + 16, 4)?);
    if size < u64::from(u32::MAX) && at < u64::from(u32::MAX) {
        return Some((at, size));
    }
    // Over 4 GB: the numbers are in the zip64 record before it.
    let end = last(b"PK\x06\x06")?;
    Some((le(tail, end + 48, 8)?, le(tail, end + 40, 8)?))
}

fn parse_table(b: &[u8]) -> Option<Vec<Member>> {
    let mut out = Vec::new();
    let mut p = 0;
    while b.get(p..p + 4) == Some(b"PK\x01\x02") {
        let (name_len, extra_len, note_len) = (
            le(b, p + 28, 2)? as usize,
            le(b, p + 30, 2)? as usize,
            le(b, p + 32, 2)? as usize,
        );
        let name = b.get(p + 46..p + 46 + name_len)?;
        let extra = b.get(p + 46 + name_len..p + 46 + name_len + extra_len)?;
        let mut size = le(b, p + 24, 4)?;
        let mut packed = le(b, p + 20, 4)?;
        let mut offset = le(b, p + 42, 4)?;
        // Numbers that do not fit are left full, and follow in this order.
        let mut long = zip64(extra);
        for v in [&mut size, &mut packed, &mut offset] {
            if *v == u64::from(u32::MAX) {
                *v = le(long, 0, 8)?;
                long = long.get(8..)?;
            }
        }
        out.push(Member {
            name: String::from_utf8_lossy(name).into_owned(),
            method: le(b, p + 10, 2)? as u16,
            crc32: le(b, p + 16, 4)? as u32,
            packed,
            size,
            offset,
        });
        p += 46 + name_len + extra_len + note_len;
    }
    (p > 0 && p <= b.len()).then_some(out)
}

/// The zip64 part of a file's extra fields, or nothing.
fn zip64(mut extra: &[u8]) -> &[u8] {
    while let (Some(id), Some(n)) = (le(extra, 0, 2), le(extra, 2, 2)) {
        let Some(body) = extra.get(4..4 + n as usize) else {
            break;
        };
        if id == 1 {
            return body;
        }
        extra = &extra[4 + n as usize..];
    }
    &[]
}

/// Find `member` in the archive at `zip`, whose files are `all`.
pub(crate) fn find<'a>(
    zip: &str,
    all: &'a [Member],
    member: &str,
) -> Result<&'a Member, FetchError> {
    all.iter()
        .find(|m| m.name == member)
        .ok_or_else(|| FetchError::File(format!("{zip}: {member} is no longer in it")))
}

/// Read `m` of the archive at `zip`, unpacked and checked against the
/// archive's own checksum.
pub(crate) fn open_member(zip: &str, m: &Member) -> Result<impl Read + use<>, FetchError> {
    // Its own header repeats the name, with extra fields of another length.
    let (head, _) = range(zip, m.offset, m.offset + 30)?;
    let from = m.offset + header_len(&head, zip, m)?;
    checked(Steady::part(zip, from, from + m.packed), zip, m)
}

/// How long a file's own header is, from its first 30 bytes.
fn header_len(head: &[u8], zip: &str, m: &Member) -> Result<u64, FetchError> {
    (head.starts_with(b"PK\x03\x04"))
        .then(|| Some(30 + le(head, 26, 2)? + le(head, 28, 2)?))
        .flatten()
        .ok_or_else(|| FetchError::File(format!("{zip}: {} is damaged", m.name)))
}

/// `body`, the packed bytes of `m`, unpacked and checked.
fn checked<'a>(
    body: impl Read + 'a,
    zip: &str,
    m: &Member,
) -> Result<Checked<Box<dyn Read + 'a>>, FetchError> {
    let body: Box<dyn Read + 'a> = match m.method {
        0 => Box::new(body),
        8 => Box::new(flate2::read::DeflateDecoder::new(body)),
        n => {
            return Err(FetchError::File(format!(
                "{zip}: {} is packed in a way Patina can't unpack (method {n})",
                m.name
            )));
        }
    };
    Ok(Checked {
        body: flate2::CrcReader::new(body),
        crc32: m.crc32,
        size: m.size,
    })
}

/// A file of an archive, which has to be as long as the archive says and
/// have its checksum.
struct Checked<R> {
    body: flate2::CrcReader<R>,
    crc32: u32,
    size: u64,
}

impl<R: Read> Read for Checked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.body.read(buf)?;
        self.size = self
            .size
            .checked_sub(n as u64)
            .ok_or_else(|| std::io::Error::other("a file is longer than the archive says"))?;
        if n == 0 && !buf.is_empty() && (self.size > 0 || self.body.crc().sum() != self.crc32) {
            return Err(std::io::Error::other("a file came damaged"));
        }
        Ok(n)
    }
}

/// Bytes of a file at its publisher's, asked for again from where they
/// stopped when the connection is lost: a file of many GB often comes in
/// more than one piece.
pub(crate) struct Steady {
    url: String,
    at: u64,
    to: u64,
    body: Option<Box<dyn Read>>,
    /// Tries since bytes last came.
    tries: u32,
}

impl Steady {
    /// Asks for the bytes when they are first read.
    pub fn part(url: &str, at: u64, to: u64) -> Self {
        Self {
            url: url.to_owned(),
            at,
            to,
            body: None,
            tries: 0,
        }
    }

    pub fn whole(url: &str) -> Result<Self, FetchError> {
        let (_, len) = range(url, 0, 1)?;
        Ok(Self::part(url, 0, len))
    }

    /// Bytes still to come.
    pub fn left(&self) -> u64 {
        self.to - self.at
    }
}

impl Read for Steady {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        const TRIES: u32 = 6;
        let most = buf
            .len()
            .min(usize::try_from(self.left()).unwrap_or(usize::MAX));
        if most == 0 {
            return Ok(0);
        }
        loop {
            let failed = match &mut self.body {
                Some(b) => match b.read(&mut buf[..most]) {
                    Ok(0) => "the connection was closed early".to_owned(),
                    Ok(n) => {
                        self.at += n as u64;
                        self.tries = 0;
                        return Ok(n);
                    }
                    Err(e) => e.to_string(),
                },
                None => String::new(),
            };
            self.body = None;
            if !failed.is_empty() {
                self.tries += 1;
                if self.tries >= TRIES {
                    return Err(std::io::Error::other(failed));
                }
                let wait = if cfg!(test) { 1 } else { 1000 << self.tries };
                std::thread::sleep(std::time::Duration::from_millis(wait));
            }
            match ranged(&self.url, self.at, self.to) {
                Ok((b, _)) => self.body = Some(Box::new(b)),
                Err(e @ FetchError::File(_)) => return Err(std::io::Error::other(e.to_string())),
                Err(e) => {
                    self.tries += 1;
                    if self.tries >= TRIES {
                        return Err(std::io::Error::other(e.to_string()));
                    }
                }
            }
        }
    }
}

/// Unpack `member` of an archive that is here whole.
fn unpack_from(bytes: &[u8], zip: &str, member: &str, to: &Path) -> Result<(), FetchError> {
    let bad = || FetchError::File(format!("{zip}: not a zip archive Patina can read"));
    let tail = &bytes[bytes.len().saturating_sub(TAIL as usize)..];
    let (at, size) = table_place(tail).ok_or_else(bad)?;
    let part = |from: u64, n: u64| {
        let from = usize::try_from(from).ok()?;
        bytes.get(from..from.checked_add(usize::try_from(n).ok()?)?)
    };
    let all = part(at, size).and_then(parse_table).ok_or_else(bad)?;
    let m = find(zip, &all, member)?;
    let head = part(m.offset, 30).ok_or_else(bad)?;
    let from = m.offset + header_len(head, zip, m)?;
    let packed = part(from, m.packed).ok_or_else(bad)?;
    let mut body = checked(std::io::Cursor::new(packed), zip, m)?;
    let disk = |e: std::io::Error| FetchError::Disk(format!("{}: {e}", to.display()));
    let mut got = Vec::new();
    body.read_to_end(&mut got)
        .map_err(|e| FetchError::File(format!("{zip}: {member}: {e}")))?;
    std::fs::write(to, got).map_err(disk)
}

/// Unpack `member` of the archive at `zip` into the file `to`, which is
/// started afresh: a packed file cannot be taken up in the middle.
pub(crate) fn unpack(zip: &str, member: &str, to: &Path, w: Watch<'_>) -> Result<(), FetchError> {
    let all = match keep(zip)? {
        Kept::Whole(bytes) => return unpack_from(&bytes, zip, member, to),
        Kept::Table(all) => all,
    };
    let mut body = open_member(zip, find(zip, &all, member)?)?;
    let disk = |e: std::io::Error| FetchError::Disk(format!("{}: {e}", to.display()));
    let mut out = std::fs::File::create(to).map_err(disk)?;
    let mut buf = vec![0u8; 256 << 10];
    loop {
        if (w.stop)() {
            return Err(FetchError::Stopped);
        }
        let n = match body.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(FetchError::Network(format!("{zip}: {e}"))),
        };
        out.write_all(&buf[..n]).map_err(disk)?;
        (w.bytes)(n as u64);
    }
    out.sync_all().map_err(disk)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::LockRow;
    use std::io::{BufRead, BufReader};

    /// A zip of `files`: (name, bytes, packed?).
    pub(crate) fn zip(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let (mut out, mut table) = (Vec::new(), Vec::new());
        for (name, data, pack) in files {
            let body = if *pack {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
                e.write_all(data).unwrap();
                e.finish().unwrap()
            } else {
                data.to_vec()
            };
            let mut crc = flate2::Crc::new();
            crc.update(data);
            let mut same = Vec::new();
            same.extend(20u16.to_le_bytes());
            same.extend(0u16.to_le_bytes());
            same.extend((if *pack { 8u16 } else { 0 }).to_le_bytes());
            same.extend([0; 4]);
            same.extend(crc.sum().to_le_bytes());
            same.extend((body.len() as u32).to_le_bytes());
            let mut head = same.clone();
            head.extend((data.len() as u32).to_le_bytes());
            head.extend((name.len() as u16).to_le_bytes());
            let at = out.len() as u32;
            out.extend(b"PK\x03\x04");
            out.extend(&head);
            out.extend(3u16.to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(b"xyz");
            out.extend(&body);
            // In the table the size is given the long way, as over 4 GB.
            table.extend(b"PK\x01\x02");
            table.extend(20u16.to_le_bytes());
            table.extend(&same);
            table.extend(u32::MAX.to_le_bytes());
            table.extend((name.len() as u16).to_le_bytes());
            table.extend(12u16.to_le_bytes());
            table.extend([0; 10]);
            table.extend(at.to_le_bytes());
            table.extend(name.as_bytes());
            table.extend([1, 0, 8, 0]);
            table.extend((data.len() as u64).to_le_bytes());
        }
        let at = out.len() as u32;
        out.extend(&table);
        out.extend(b"PK\x05\x06");
        out.extend([0; 8]);
        out.extend((table.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend([0; 2]);
        out
    }

    /// Serve `data` by ranges on this computer, for as long as the test runs.
    fn serve(data: Vec<u8>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.zip", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut want = (0, data.len() - 1);
                for line in BufReader::new(s.try_clone().unwrap()).lines() {
                    let line = line.unwrap().to_ascii_lowercase();
                    if let Some(r) = line.strip_prefix("range: bytes=") {
                        let (a, b) = r.split_once('-').unwrap();
                        want = (a.parse().unwrap(), b.parse().unwrap());
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                let part = &data[want.0..=want.1.min(data.len() - 1)];
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                    part.len(),
                    want.0,
                    want.1,
                    data.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(part);
            }
        });
        url
    }

    #[test]
    fn one_file_comes_out_of_an_archive() {
        let slide: Vec<u8> = (0..200_000u32).map(|i| (i / 300) as u8).collect();
        let url = serve(zip(&[
            ("valid/1_HE_val.tif", b"first", false),
            ("valid/2_ER_val.tif", &slide, true),
        ]));
        let found = members(&url).unwrap();
        assert_eq!(found.len(), 2);
        assert!(found[1].packed < found[1].size);
        let row = |name: &str, m: &Member| LockRow {
            key: name.into(),
            url: format!("{url}#{name}"),
            size: m.size,
            checksum: format!("crc32:{:08x}", m.crc32),
            role: "slide".into(),
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        for (m, want) in found.iter().zip([&b"first"[..], &slide]) {
            let got = crate::fetch(&row(&m.name, m), dir.path()).unwrap();
            assert_eq!(got.checked, "size+crc32");
            assert_eq!(std::fs::read(&got.path).unwrap(), want);
            // Kept, not fetched again.
            assert!(
                !crate::fetch(&row(&m.name, m), dir.path())
                    .unwrap()
                    .downloaded
            );
        }
        let gone = crate::fetch(&row("valid/3_HE_val.tif", &found[0]), dir.path());
        assert!(gone.unwrap_err().contains("no longer in it"));
        let mut wrong = row("valid/1_HE_val.tif", &found[0]);
        wrong.checksum = "crc32:00000000".into();
        assert!(crate::fetch(&wrong, tempfile::tempdir().unwrap().path()).is_err());
    }

    /// A web page with a success code is not the file, and is asked again.
    #[test]
    fn a_web_page_is_not_the_file() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.h5", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for (n, s) in l.incoming().enumerate() {
                let mut s = s.unwrap();
                for line in BufReader::new(s.try_clone().unwrap()).lines() {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let (kind, total) = match n {
                    0 => ("Content-Type: text/html;charset=UTF-8\r\n", 949),
                    _ => ("", 9_954_970),
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 206 Partial Content\r\n{kind}Content-Length: 1\r\n\
                     Content-Range: bytes 0-0/{total}\r\nConnection: close\r\n\r\nx"
                );
            }
        });
        assert_eq!(range(&url, 0, 1).map(|(_, n)| n).unwrap(), 9_954_970);
    }

    /// A host that stops sending but keeps the connection open is given up,
    /// and asked again.
    #[test]
    fn a_host_that_goes_quiet_is_asked_again() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.zip", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for (n, s) in l.incoming().enumerate() {
                let mut s = s.unwrap();
                for line in BufReader::new(s.try_clone().unwrap()).lines() {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let _ = s.write_all(
                    b"HTTP/1.1 206 Partial Content\r\nContent-Length: 8\r\n\
                      Content-Range: bytes 0-7/8\r\nConnection: close\r\n\r\nhalf",
                );
                if n > 0 {
                    let _ = s.write_all(b"full");
                }
                open.push(s);
            }
        });
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || tell.send(range(&url, 0, 8).map_err(|e| e.to_string())));
        let got = told
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("still waiting for the rest");
        assert_eq!(got, Ok((b"halffull".to_vec(), 8)));
    }

    #[test]
    fn addresses() {
        assert_eq!(
            split("https://h/a.zip#v/b.tif"),
            Some(("https://h/a.zip", "v/b.tif"))
        );
        assert_eq!(split("https://h/a.tif#x"), None);
        assert_eq!(split("s3://b/a#1.zip"), None);
    }
}
