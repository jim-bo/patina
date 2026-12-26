//! One file out of a zip archive at its publisher's, without the rest.
//!
//! A zip keeps its table of contents at the end and packs each file by
//! itself, so where the host answers range requests, a 95 MB slide can be had
//! from a 77 GB archive by asking for the table and then for that slide. Such
//! a file's address is the archive's with `#` and the file's name in it:
//! `https://host/valid.zip#valid/90_ER_val.tif`.

use std::io::{Read, Write};
use std::path::Path;

use crate::fetch::{FetchError, Watch, download_agent};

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

/// Bytes `from..to` of `url`, and how long the whole is.
fn range(url: &str, from: u64, to: u64) -> Result<(Vec<u8>, u64), FetchError> {
    let (reader, total) = ranged(url, from, to)?;
    let mut out = Vec::new();
    reader
        .take(to - from)
        .read_to_end(&mut out)
        .map_err(|e| FetchError::Network(format!("{url}: {e}")))?;
    Ok((out, total))
}

fn ranged(url: &str, from: u64, to: u64) -> Result<(impl Read + use<>, u64), FetchError> {
    let resp = download_agent()
        .get(url)
        .header("Range", &format!("bytes={from}-{}", to.saturating_sub(1)))
        .call()
        .map_err(|e| FetchError::from_source(format!("{url}: {e}")))?;
    let total = resp
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit('/').next())
        .and_then(|v| v.parse().ok());
    let (206, Some(total)) = (resp.status().as_u16(), total) else {
        return Err(FetchError::File(format!(
            "{url}: the host does not give parts of a file, which taking one slide out of an archive needs"
        )));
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

/// Find `member` in the archive at `zip`.
pub(crate) fn find(zip: &str, member: &str) -> Result<Member, FetchError> {
    members(zip)?
        .into_iter()
        .find(|m| m.name == member)
        .ok_or_else(|| FetchError::File(format!("{zip}: {member} is no longer in it")))
}

/// Unpack `member` of the archive at `zip` into the file `to`, which is
/// started afresh: a packed file cannot be taken up in the middle.
pub(crate) fn unpack(zip: &str, member: &str, to: &Path, w: Watch<'_>) -> Result<(), FetchError> {
    let m = find(zip, member)?;
    // Its own header repeats the name, with extra fields of another length.
    let (head, _) = range(zip, m.offset, m.offset + 30)?;
    let skip = (head.starts_with(b"PK\x03\x04"))
        .then(|| Some(30 + le(&head, 26, 2)? + le(&head, 28, 2)?))
        .flatten()
        .ok_or_else(|| FetchError::File(format!("{zip}: {member} is damaged")))?;
    let from = m.offset + skip;
    let (body, _) = ranged(zip, from, from + m.packed)?;
    let body = body.take(m.packed);
    let mut body: Box<dyn Read> = match m.method {
        0 => Box::new(body),
        8 => Box::new(flate2::read::DeflateDecoder::new(body)),
        n => {
            return Err(FetchError::File(format!(
                "{zip}: {member} is packed in a way Patina can't unpack (method {n})"
            )));
        }
    };
    let disk = |e: std::io::Error| FetchError::Disk(format!("{}: {e}", to.display()));
    let mut out = std::fs::File::create(to).map_err(disk)?;
    let mut buf = vec![0u8; 256 << 10];
    let mut got = 0u64;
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
        got += n as u64;
        if got > m.size {
            return Err(FetchError::File(format!(
                "{zip}: {member} is longer than the archive says"
            )));
        }
        out.write_all(&buf[..n]).map_err(disk)?;
        (w.bytes)(n as u64);
    }
    out.sync_all().map_err(disk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LockRow;
    use std::io::{BufRead, BufReader};

    /// A zip of `files`: (name, bytes, packed?).
    fn zip(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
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
