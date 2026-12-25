//! Writing small HDF5 files: datasets of numbers in the root group, with
//! attributes. It is the part of the format that h5py's
//! `create_dataset(name, data=...)` needs, in its oldest version, which every
//! reader knows. Reading is [`hdf5_reader`]'s.
//!
//! The layout follows the HDF5 File Format Specification 3.0: a version 0
//! superblock, one symbol table for the group, a version 1 object header for
//! each dataset, and the numbers in one piece each.

use std::io::{self, Write};

/// A dataset's numbers, row by row.
#[derive(Debug, Clone, Copy)]
pub enum Numbers<'a> {
    F32(&'a [f32]),
    I64(&'a [i64]),
}

impl Numbers<'_> {
    fn len(self) -> usize {
        match self {
            Numbers::F32(v) => v.len(),
            Numbers::I64(v) => v.len(),
        }
    }

    fn bytes(self) -> usize {
        match self {
            Numbers::F32(v) => v.len() * 4,
            Numbers::I64(v) => v.len() * 8,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Attribute {
    Int(i64),
    Float(f64),
    Text(String),
}

pub struct Dataset<'a> {
    pub name: &'a str,
    pub shape: Vec<usize>,
    pub data: Numbers<'a>,
    pub attributes: Vec<(&'a str, Attribute)>,
}

/// "No address".
const NONE: u64 = u64::MAX;
/// Entries of a symbol table node are at most twice this.
const LEAF_K: u16 = 4;
const INTERNAL_K: u16 = 16;
const SUPERBLOCK: usize = 96;
/// The root group's object header: its prefix and the one message.
const ROOT: usize = 16 + 8 + 16;
const TREE: usize = 24 + 8 * (4 * INTERNAL_K as usize + 1);
const HEAP: usize = 32;
const NODE: usize = 8 + 40 * 2 * LEAF_K as usize;

fn pad(v: &mut Vec<u8>) {
    v.resize(v.len().next_multiple_of(8), 0);
}

fn float_type(bytes: u32) -> Vec<u8> {
    // Little-endian IEEE: the sign's place, then where the exponent and the
    // mantissa are and how large.
    let (sign, exponent_at, exponent, mantissa, bias) = match bytes {
        4 => (31, 23, 8, 23, 127u32),
        _ => (63, 52, 11, 52, 1023),
    };
    let mut v = vec![0x11, 0x20, sign, 0];
    v.extend(bytes.to_le_bytes());
    v.extend(0u16.to_le_bytes());
    v.extend((bytes as u16 * 8).to_le_bytes());
    v.extend([exponent_at, exponent, 0, mantissa]);
    v.extend(bias.to_le_bytes());
    v
}

fn int_type() -> Vec<u8> {
    let mut v = vec![0x10, 0x08, 0, 0];
    v.extend(8u32.to_le_bytes());
    v.extend(0u16.to_le_bytes());
    v.extend(64u16.to_le_bytes());
    v
}

/// UTF-8, filled up with zeros.
fn text_type(len: usize) -> Vec<u8> {
    let mut v = vec![0x13, 0x11, 0, 0];
    v.extend((len as u32).to_le_bytes());
    v
}

fn space(shape: &[usize]) -> Vec<u8> {
    let mut v = vec![1, shape.len() as u8, 0, 0, 0, 0, 0, 0];
    for n in shape {
        v.extend((*n as u64).to_le_bytes());
    }
    v
}

fn message(out: &mut Vec<u8>, kind: u16, mut body: Vec<u8>) {
    pad(&mut body);
    out.extend(kind.to_le_bytes());
    out.extend((body.len() as u16).to_le_bytes());
    out.extend([0; 4]);
    out.extend(body);
}

fn attribute(name: &str, value: &Attribute) -> io::Result<Vec<u8>> {
    let (kind, data) = match value {
        Attribute::Int(v) => (int_type(), v.to_le_bytes().to_vec()),
        Attribute::Float(v) => (float_type(8), v.to_le_bytes().to_vec()),
        Attribute::Text(s) => {
            // A text of no length is not allowed.
            let mut b = s.as_bytes().to_vec();
            b.resize(b.len().max(1), 0);
            (text_type(b.len()), b)
        }
    };
    if name.len() + data.len() > 60_000 {
        return Err(io::Error::other(format!(
            "the attribute {name} is too long"
        )));
    }
    let scalar = space(&[]);
    let mut v = vec![1, 0];
    v.extend((name.len() as u16 + 1).to_le_bytes());
    v.extend((kind.len() as u16).to_le_bytes());
    v.extend((scalar.len() as u16).to_le_bytes());
    v.extend(name.as_bytes());
    v.push(0);
    for part in [Vec::new(), kind, scalar] {
        v.extend(part);
        pad(&mut v);
    }
    v.extend(data);
    Ok(v)
}

/// An object header with the messages in `body`.
fn header(messages: u16, body: &[u8]) -> Vec<u8> {
    let mut v = vec![1, 0];
    v.extend(messages.to_le_bytes());
    v.extend(1u32.to_le_bytes());
    v.extend((body.len() as u32).to_le_bytes());
    v.extend([0; 4]);
    v.extend(body);
    v
}

fn dataset_header(d: &Dataset, at: u64) -> io::Result<Vec<u8>> {
    let mut m = Vec::new();
    message(&mut m, 0x0001, space(&d.shape));
    let kind = match d.data {
        Numbers::F32(_) => float_type(4),
        Numbers::I64(_) => int_type(),
    };
    message(&mut m, 0x0003, kind);
    // Fill value: none, space given when the file was made.
    message(&mut m, 0x0005, vec![2, 1, 2, 0]);
    let bytes = d.data.bytes() as u64;
    let mut layout = vec![3, 1];
    layout.extend(if bytes == 0 { NONE } else { at }.to_le_bytes());
    layout.extend(bytes.to_le_bytes());
    message(&mut m, 0x0008, layout);
    for (name, value) in &d.attributes {
        message(&mut m, 0x000C, attribute(name, value)?);
    }
    Ok(header(4 + d.attributes.len() as u16, &m))
}

/// Write a file with these datasets, at most eight of them.
pub fn write(out: &mut dyn Write, datasets: &[Dataset]) -> io::Result<()> {
    let bad = |m: String| Err(io::Error::other(m));
    if datasets.is_empty() || datasets.len() > 2 * LEAF_K as usize {
        return bad(format!("{} datasets", datasets.len()));
    }
    // The group lists them by name.
    let mut sorted: Vec<&Dataset> = datasets.iter().collect();
    sorted.sort_by_key(|d| d.name);
    for d in &sorted {
        if d.shape.iter().product::<usize>() != d.data.len() || d.shape.is_empty() {
            return bad(format!("{}: {:?} is not its shape", d.name, d.shape));
        }
    }
    let mut names = vec![0u8; 8];
    let mut name_at = Vec::new();
    for d in &sorted {
        name_at.push(names.len() as u64);
        names.extend(d.name.as_bytes());
        names.push(0);
        pad(&mut names);
    }

    // Where everything goes.
    let tree = SUPERBLOCK + ROOT;
    let heap = tree + TREE;
    let node = heap + HEAP + names.len();
    let mut at = node + NODE;
    let mut header_at = Vec::new();
    for d in &sorted {
        header_at.push(at as u64);
        at += dataset_header(d, 0)?.len();
    }
    let mut data_at = Vec::new();
    for d in &sorted {
        data_at.push(at as u64);
        at += d.data.bytes().next_multiple_of(8);
    }
    let end = at as u64;

    let mut v = b"\x89HDF\r\n\x1a\n".to_vec();
    v.extend([0, 0, 0, 0, 0, 8, 8, 0]);
    v.extend(LEAF_K.to_le_bytes());
    v.extend(INTERNAL_K.to_le_bytes());
    v.extend(0u32.to_le_bytes());
    for a in [0, NONE, end, NONE] {
        v.extend(a.to_le_bytes());
    }
    // The root group, whose tree and names a reader may go to at once.
    v.extend(0u64.to_le_bytes());
    v.extend((SUPERBLOCK as u64).to_le_bytes());
    v.extend(1u32.to_le_bytes());
    v.extend(0u32.to_le_bytes());
    v.extend((tree as u64).to_le_bytes());
    v.extend((heap as u64).to_le_bytes());

    let mut m = Vec::new();
    let mut table = (tree as u64).to_le_bytes().to_vec();
    table.extend((heap as u64).to_le_bytes());
    message(&mut m, 0x0011, table);
    v.extend(header(1, &m));

    debug_assert_eq!(v.len(), tree);
    v.extend(b"TREE");
    v.extend([0, 0]);
    v.extend(1u16.to_le_bytes());
    v.extend(NONE.to_le_bytes());
    v.extend(NONE.to_le_bytes());
    v.extend(0u64.to_le_bytes());
    v.extend((node as u64).to_le_bytes());
    v.extend(name_at.last().copied().unwrap_or(0).to_le_bytes());
    v.resize(heap, 0);

    v.extend(b"HEAP");
    v.extend([0; 4]);
    v.extend((names.len() as u64).to_le_bytes());
    // No free space in it.
    v.extend(1u64.to_le_bytes());
    v.extend(((heap + HEAP) as u64).to_le_bytes());
    v.extend(&names);

    v.extend(b"SNOD");
    v.extend([1, 0]);
    v.extend((sorted.len() as u16).to_le_bytes());
    for (name, header) in name_at.iter().zip(&header_at) {
        v.extend(name.to_le_bytes());
        v.extend(header.to_le_bytes());
        v.extend([0; 24]);
    }
    v.resize(node + NODE, 0);
    for (d, at) in sorted.iter().zip(&data_at) {
        v.extend(dataset_header(d, *at)?);
    }
    out.write_all(&v)?;

    for d in &sorted {
        let mut piece = Vec::with_capacity(1 << 20);
        match d.data {
            Numbers::F32(v) => {
                for part in v.chunks(1 << 18) {
                    piece.clear();
                    part.iter().for_each(|x| piece.extend(x.to_le_bytes()));
                    out.write_all(&piece)?;
                }
            }
            Numbers::I64(v) => {
                for part in v.chunks(1 << 17) {
                    piece.clear();
                    part.iter().for_each(|x| piece.extend(x.to_le_bytes()));
                    out.write_all(&piece)?;
                }
            }
        }
        let bytes = d.data.bytes();
        out.write_all(&[0; 8][..bytes.next_multiple_of(8) - bytes])?;
    }
    Ok(())
}
