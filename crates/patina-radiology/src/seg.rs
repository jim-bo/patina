//! Published masks: a DICOM Segmentation (SEG) read into outlines on the
//! slices of the scan it was drawn on.
//!
//! A SEG holds one or more structures (a kidney, a mass) as frames of
//! pixels, each frame at a place in the patient. [`Segmentation::read`]
//! reads one; [`Segmentation::place`] finds the slice under each frame, and
//! [`Placed::outlines`] traces a structure's edge there in the slice's own
//! pixels. The frame's own position, orientation and pixel size are used,
//! never the order of its rows: many files store them back to front.
//!
//! A mask is only placed on the series it names. Nothing is measured,
//! filled in or smoothed: the edge runs around the mask's pixels.

use std::collections::{BTreeMap, BTreeSet};

use dicom_core::Tag;
use dicom_dictionary_std::{tags, uids};
use dicom_object::{FileDicomObject, InMemDicomObject};
use serde::Serialize;

use crate::{Error, Result, Series, normal, open_bytes};

/// The most frames one file may have.
const MAX_FRAMES: usize = 50_000;

/// A frame further than this from every slice lies on none of them: a share
/// of the distance between slices, and at most this many mm.
const OFF_SLICE: f64 = 0.25;
const OFF_SLICE_MM: f64 = 1.0;

/// One structure in a mask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Structure {
    pub number: u16,
    /// The file's own name for it.
    pub name: String,
    /// `AUTOMATIC`, `SEMIAUTOMATIC` or `MANUAL`, as the file says.
    pub made: String,
    /// The program that drew it, if the file names one.
    pub program: String,
}

impl Structure {
    /// Who or what drew it, as far as the file says.
    pub fn drawn_by(&self) -> String {
        let how = match self.made.as_str() {
            "MANUAL" => "A person",
            "SEMIAUTOMATIC" => "A person with a program",
            "AUTOMATIC" => "A program",
            _ => "Not stated",
        };
        match self.program.as_str() {
            "" => how.to_owned(),
            p => format!("{how}: {p}"),
        }
    }
}

/// What to call each structure of a file: its own name or, where the file
/// has several of that name, who drew it or a number too.
pub fn told_apart(all: &[Structure]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(all.len());
    for (i, s) in all.iter().enumerate() {
        let same = |x: &&Structure| x.name.eq_ignore_ascii_case(&s.name);
        let twins: Vec<_> = all.iter().filter(same).collect();
        let alone = twins.iter().filter(|x| x.made == s.made).count() == 1;
        out.push(match s.made.as_str() {
            _ if twins.len() == 1 => s.name.clone(),
            "MANUAL" if alone => format!("{} (by hand)", s.name),
            "AUTOMATIC" if alone => format!("{} (by software)", s.name),
            _ => {
                let n = all[..=i].iter().filter(same).count();
                format!("{} ({n})", s.name)
            }
        });
    }
    out
}

/// The structure of a file called `name` ([`told_apart`]), with its number in
/// the list. An error, saying what to ask for, where several have that name.
pub fn named(all: &[Structure], name: &str) -> std::result::Result<Option<usize>, String> {
    let names = told_apart(all);
    if let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case(name)) {
        return Ok(Some(i));
    }
    let twins: Vec<&str> = (all.iter().zip(&names))
        .filter(|(s, _)| s.name.eq_ignore_ascii_case(name))
        .map(|(_, n)| n.as_str())
        .collect();
    if twins.is_empty() {
        return Ok(None);
    }
    Err(format!(
        "{name} is outlined more than once in one file: ask for {}",
        twins.join(" or ")
    ))
}

/// Where a frame's pixels sit in the patient.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Grid {
    position: [f64; 3],
    orientation: [f64; 6],
    /// Row spacing, then column spacing, in mm.
    spacing: [f64; 2],
}

#[derive(Debug, Clone)]
struct Frame {
    grid: Grid,
    /// The structure it is of; none in a label map, whose pixels say.
    structure: Option<u16>,
    /// The slice it says it was drawn on.
    instance: Option<String>,
}

/// How pixels are kept: eight to a byte, or one number each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Packing {
    Bits,
    Bytes,
    Words,
}

/// A mask as its file has it.
#[derive(Debug, Clone)]
pub struct Segmentation {
    /// Series Instance UID of the scan it was drawn on. Empty if the file
    /// names none, but only where it is in the patient.
    pub series: String,
    /// Frame of Reference UID: what its positions are measured from.
    frame_of_reference: String,
    pub description: String,
    /// Who made the program that wrote the file.
    pub maker: String,
    pub structures: Vec<Structure>,
    rows: usize,
    cols: usize,
    frames: Vec<Frame>,
    packing: Packing,
    pixels: Vec<u8>,
}

/// A closed edge, [column, row] in the slice's pixels. One of a single point
/// marks a place.
pub type Loop = Vec<[f64; 2]>;

/// Published outlines on the slices of their scan.
#[derive(Debug, Clone)]
pub struct Placed {
    pub(crate) description: String,
    pub(crate) maker: String,
    pub(crate) structures: Vec<Structure>,
    /// Slices of the scan, and how far apart they are in mm.
    pub(crate) depth: (usize, Option<f64>),
    /// How many pixels of each structure each slice shows, for those not
    /// empty.
    pub(crate) at: BTreeMap<(usize, u16), u64>,
    /// Frames or contours, not empty, that lie on no slice of the series.
    pub unplaced: usize,
    pub(crate) edges: Edges,
}

/// Where the edges come from.
#[derive(Debug, Clone)]
pub(crate) enum Edges {
    /// A mask's pixels, traced when asked for.
    Mask {
        seg: Box<Segmentation>,
        /// The frame that has a structure on a slice.
        frames: BTreeMap<(usize, u16), usize>,
        /// Of the scan: what frames are turned into.
        grids: Vec<Grid>,
    },
    /// Contours, already edges.
    Drawn(BTreeMap<(usize, u16), Vec<Loop>>),
}

/// The scan's pixel size, which outlines given in mm need to be put on it.
pub(crate) fn pixel_size(series: &Series) -> Result<[f64; 2]> {
    let none = "the scan gives no pixel size, so there is no telling where they go";
    series.pixel_spacing.ok_or_else(|| bad(none))
}

/// Where each slice of the scan is: its position, and how far along the
/// normal that is. Outlines are put on slices by it.
pub(crate) fn places(series: &Series) -> Result<Vec<([f64; 3], f64)>> {
    facing(series)?;
    let none = "the scan doesn't say where its slices are, so there is no telling where they go";
    let all = series.slices.iter().map(|s| s.position.zip(s.location));
    all.collect::<Option<_>>().ok_or_else(|| bad(none))
}

/// Which way the scan's slices face, as Image Orientation gives it.
pub(crate) fn facing(series: &Series) -> Result<[f64; 6]> {
    let none =
        "the scan doesn't say which way its slices face, so there is no telling where they go";
    series.orientation.ok_or_else(|| bad(none))
}

/// How many slices the scan has, and how far apart they are on average.
pub(crate) fn depth(series: &Series) -> (usize, Option<f64>) {
    let n = series.slices.len();
    let at = |k: usize| series.slices.get(k).and_then(|s| s.location);
    let length = at(0).zip(at(n.saturating_sub(1))).map(|(a, b)| b - a);
    let apart = length.filter(|_| n > 1).map(|l| l.abs() / (n - 1) as f64);
    (n, apart)
}

/// How far from a slice something may lie and still be on it, in mm.
pub(crate) fn near(series: &Series) -> f64 {
    (series.slice_spacing.unwrap_or(1.0).abs() * OFF_SLICE).min(OFF_SLICE_MM)
}

pub(crate) type Obj = InMemDicomObject;

pub(crate) fn bad(why: impl std::fmt::Display) -> Error {
    Error::Unsupported(format!("These outlines can't be shown: {why}"))
}

pub(crate) fn items(o: &Obj, tag: Tag) -> &[Obj] {
    o.get(tag).and_then(|e| e.items()).unwrap_or_default()
}

pub(crate) fn text(o: &Obj, tag: Tag) -> Option<String> {
    let s = o.get(tag)?.to_str().ok()?;
    let s = s.trim_matches(['\0', ' ']);
    (!s.is_empty()).then(|| s.to_owned())
}

pub(crate) fn int(o: &Obj, tag: Tag) -> Option<u32> {
    o.get(tag)?.to_int().ok()
}

fn floats<const N: usize>(o: &Obj, tag: Tag) -> Option<[f64; N]> {
    let v = o.get(tag)?.to_multi_float64().ok()?;
    v.get(..N)?
        .try_into()
        .ok()
        .filter(|v: &[f64; N]| v.iter().all(|x| x.is_finite()))
}

pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn axes(o: &[f64; 6]) -> ([f64; 3], [f64; 3]) {
    ([o[0], o[1], o[2]], [o[3], o[4], o[5]])
}

/// What the I-SPY trials call the masks of their functional tumour volume.
/// Each pixel holds the numbers of the steps that took it out, so 0 is what
/// is in the volume (UCSF, "Analysis masks from FTV processing", 2021).
const FTV_MASK: &str = "VOLSER Analysis Mask";

/// A fractional segmentation whose pixels are each all in or all out, as
/// bits. Many are stored so: with one value besides 0, whichever it is.
/// `inverse` says that 0 is what is in.
fn whole(shares: &[u8], inverse: bool) -> Result<Vec<u8>> {
    let mut values = shares.iter().filter(|v| **v != 0);
    if !inverse
        && let Some(one) = values.next()
        && values.any(|v| v != one)
    {
        return Err(bad(
            "it gives each pixel a probability or a share, not an edge",
        ));
    }
    let bits = shares.chunks(8).map(|c| {
        let of = c.iter().enumerate();
        of.fold(0, |b, (i, v)| b | u8::from((*v == 0) == inverse) << i)
    });
    Ok(bits.collect())
}

impl Segmentation {
    /// Read a SEG file held in memory.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        Self::of(&open_bytes(bytes, false).map_err(bad)?)
    }

    pub(crate) fn of(file: &FileDicomObject<Obj>) -> Result<Self> {
        let class = file.meta().media_storage_sop_class_uid();
        if ![
            uids::SEGMENTATION_STORAGE,
            uids::LABEL_MAP_SEGMENTATION_STORAGE,
        ]
        .contains(&class.trim_end_matches('\0'))
        {
            return Err(bad("the file is not a DICOM Segmentation"));
        }
        let o: &Obj = file;
        let packing = match (
            text(o, tags::SEGMENTATION_TYPE).as_deref(),
            int(o, tags::BITS_ALLOCATED),
        ) {
            (Some("BINARY"), Some(1)) => Packing::Bits,
            (Some("LABELMAP"), Some(8)) => Packing::Bytes,
            (Some("LABELMAP"), Some(16)) => Packing::Words,
            // Read a byte a pixel, and made an ordinary mask below if it can be.
            (Some("FRACTIONAL"), Some(8)) => Packing::Bytes,
            (kind, bits) => {
                return Err(bad(format!(
                    "unknown kind {} with {} bits",
                    kind.unwrap_or("(none)"),
                    bits.unwrap_or(0)
                )));
            }
        };
        let rows = int(o, tags::ROWS).unwrap_or(0) as usize;
        let cols = int(o, tags::COLUMNS).unwrap_or(0) as usize;
        let series = items(o, tags::REFERENCED_SERIES_SEQUENCE)
            .first()
            .and_then(|s| text(s, tags::SERIES_INSTANCE_UID))
            .unwrap_or_default();
        let frame_of_reference = text(o, tags::FRAME_OF_REFERENCE_UID).unwrap_or_default();
        if series.is_empty() && frame_of_reference.is_empty() {
            return Err(bad("it doesn't say which scan it was drawn on"));
        }
        let mut structures = items(o, tags::SEGMENT_SEQUENCE)
            .iter()
            .filter_map(|s| {
                // A label map may list its background, as number 0.
                let number = u16::try_from(int(s, tags::SEGMENT_NUMBER)?).ok()?;
                if number == 0 {
                    return None;
                }
                Some(Structure {
                    number,
                    name: text(s, tags::SEGMENT_LABEL)
                        .unwrap_or_else(|| format!("Structure {number}")),
                    made: text(s, tags::SEGMENT_ALGORITHM_TYPE).unwrap_or_default(),
                    program: text(s, tags::SEGMENT_ALGORITHM_NAME).unwrap_or_default(),
                })
            })
            .collect::<Vec<_>>();
        if structures.is_empty() {
            return Err(bad("it names no structures"));
        }
        let shares = text(o, tags::SEGMENTATION_TYPE).as_deref() == Some("FRACTIONAL");
        let frames = frames(o, if shares { Packing::Bits } else { packing })?;
        let pixels = o
            .get(tags::PIXEL_DATA)
            .and_then(|e| e.to_bytes().ok())
            .ok_or_else(|| bad("its pixels are packed in a way Patina doesn't read"))?
            .into_owned();
        let need = rows
            .checked_mul(cols)
            .and_then(|n| n.checked_mul(frames.len()))
            .and_then(|n| match packing {
                Packing::Bits => Some(n.div_ceil(8)),
                Packing::Bytes => Some(n),
                Packing::Words => n.checked_mul(2),
            })
            .filter(|n| *n > 0)
            .ok_or_else(|| bad("it holds no pixels"))?;
        if pixels.len() < need {
            return Err(bad("the file is cut short"));
        }
        let (packing, pixels) = if shares {
            let inverse = matches!(structures.as_mut_slice(), [s] if s.name.contains(FTV_MASK));
            if inverse {
                structures[0].name = "Functional tumour volume".into();
            }
            (Packing::Bits, whole(&pixels[..need], inverse)?)
        } else {
            (packing, pixels)
        };
        Ok(Self {
            series,
            frame_of_reference,
            description: text(o, tags::SERIES_DESCRIPTION).unwrap_or_default(),
            maker: text(o, tags::MANUFACTURER).unwrap_or_default(),
            structures,
            rows,
            cols,
            frames,
            packing,
            pixels,
        })
    }

    /// Whether pixel (`x`, `y`) of `frame` is in structure `number`.
    fn holds(&self, frame: usize, number: u16, x: usize, y: usize) -> bool {
        let i = (frame * self.rows + y) * self.cols + x;
        match self.packing {
            Packing::Bits => self.pixels[i / 8] >> (i % 8) & 1 == 1,
            Packing::Bytes => u16::from(self.pixels[i]) == number,
            Packing::Words => {
                u16::from_le_bytes([self.pixels[2 * i], self.pixels[2 * i + 1]]) == number
            }
        }
    }

    /// How many pixels of `frame` are in each structure.
    fn counts(&self, frame: usize) -> BTreeMap<u16, u64> {
        let n = self.rows * self.cols;
        let (from, to) = (frame * n, (frame + 1) * n);
        let mut out = BTreeMap::new();
        match self.packing {
            Packing::Bits => {
                let whole = from.div_ceil(8)..to / 8;
                let bit = |i: usize| u64::from(self.pixels[i / 8] >> (i % 8) & 1);
                let count = if whole.start > whole.end {
                    (from..to).map(bit).sum()
                } else {
                    (from..whole.start * 8)
                        .chain(whole.end * 8..to)
                        .map(bit)
                        .sum::<u64>()
                        + self.pixels[whole]
                            .iter()
                            .map(|b| u64::from(b.count_ones()))
                            .sum::<u64>()
                };
                if let Some(s) = self.frames[frame].structure {
                    out.insert(s, count);
                }
            }
            Packing::Bytes => {
                for b in &self.pixels[from..to] {
                    *out.entry(u16::from(*b)).or_default() += 1;
                }
            }
            Packing::Words => {
                for w in self.pixels[2 * from..2 * to].as_chunks::<2>().0 {
                    *out.entry(u16::from_le_bytes(*w)).or_default() += 1;
                }
            }
        }
        out.retain(|s, n| *n > 0 && self.structures.iter().any(|x| x.number == *s));
        out
    }

    /// The same mask on the pixels of `series`, for one kept on a grid that
    /// lies another way: each pixel is in what the nearest one of the mask is
    /// in, so an edge can move by up to half a pixel of the coarser.
    fn turned_to(&self, series: &Series) -> Result<Self> {
        let first = self
            .frames
            .first()
            .ok_or_else(|| bad("it holds no pixels"))?;
        let Grid {
            orientation,
            spacing,
            ..
        } = first.grid;
        let near = |a: &[f64], b: &[f64]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
        if self.packing != Packing::Bits
            || !(self.frames.iter())
                .all(|f| near(&f.grid.orientation, &orientation) && near(&f.grid.spacing, &spacing))
        {
            return Err(bad("its slices run another way than the scan's"));
        }
        let (mr, mc) = axes(&orientation);
        let mn = normal(&orientation);
        let [row, col] = pixel_size(series)?;
        let facing = facing(series)?;
        let (r, c) = axes(&facing);
        let along = |p: [f64; 3], a: [f64; 3], mm: f64| [0, 1, 2].map(|i| p[i] + a[i] * mm);
        let (rows, cols) = (series.rows as usize, series.cols as usize);
        let bytes = (rows * cols).div_ceil(8);
        let places = places(series)?;
        let numbers: BTreeSet<u16> = self.frames.iter().filter_map(|f| f.structure).collect();
        let (mut frames, mut pixels) = (Vec::new(), Vec::new());
        for number in numbers {
            // Its frames in order, and how far apart they are.
            let mut stack: Vec<(f64, usize)> = (self.frames.iter().enumerate())
                .filter(|(_, f)| f.structure == Some(number))
                .map(|(i, f)| (dot(f.grid.position, mn), i))
                .collect();
            stack.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut gaps: Vec<f64> = stack.windows(2).map(|w| w[1].0 - w[0].0).collect();
            gaps.sort_by(f64::total_cmp);
            let gap = gaps.get(gaps.len() / 2).copied().unwrap_or(1.0);
            // Its corners: only pixels between them can be in it.
            let corners: Vec<[f64; 3]> = [stack.first(), stack.last()]
                .into_iter()
                .flatten()
                .zip([-gap, gap])
                .flat_map(|((_, i), more)| {
                    let p = along(self.frames[*i].grid.position, mn, more);
                    let (w, h) = (self.cols as f64 * spacing[1], self.rows as f64 * spacing[0]);
                    [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)]
                        .map(|(x, y)| along(along(p, mr, x), mc, y))
                })
                .collect();
            let span = |axis: [f64; 3], from: [f64; 3], mm: f64, most: usize| {
                let at = corners
                    .iter()
                    .map(|p| (dot(*p, axis) - dot(from, axis)) / mm);
                let (lo, hi) = at.fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
                (lo.floor().max(0.0) as usize)..((hi.ceil() + 1.0).clamp(0.0, most as f64) as usize)
            };
            for (k, (origin, _)) in places.iter().enumerate() {
                let mut bits = vec![0u8; bytes];
                let mut any = false;
                for y in span(c, *origin, row, rows) {
                    for x in span(r, *origin, col, cols) {
                        let p = along(along(*origin, r, x as f64 * col), c, y as f64 * row);
                        let d = dot(p, mn);
                        let i = stack.partition_point(|s| s.0 < d);
                        let nearest = [i.checked_sub(1), Some(i)]
                            .into_iter()
                            .filter_map(|i| stack.get(i?))
                            .min_by(|a, b| (a.0 - d).abs().total_cmp(&(b.0 - d).abs()));
                        let Some((_, f)) = nearest.filter(|s| (s.0 - d).abs() <= gap / 2.0 + 1e-6)
                        else {
                            continue;
                        };
                        let from = self.frames[*f].grid.position;
                        let u = ((dot(p, mr) - dot(from, mr)) / spacing[1]).round();
                        let v = ((dot(p, mc) - dot(from, mc)) / spacing[0]).round();
                        if u >= 0.0
                            && v >= 0.0
                            && (u as usize) < self.cols
                            && (v as usize) < self.rows
                            && self.holds(*f, number, u as usize, v as usize)
                        {
                            let at = y * cols + x;
                            bits[at / 8] |= 1 << (at % 8);
                            any = true;
                        }
                    }
                }
                if any {
                    frames.push(Frame {
                        grid: Grid {
                            position: *origin,
                            orientation: facing,
                            spacing: [row, col],
                        },
                        structure: Some(number),
                        instance: Some(series.slices[k].sop_instance_uid.clone()),
                    });
                    pixels.push(bits);
                }
            }
        }
        if frames.is_empty() {
            return Err(bad("none of it lies on a slice of this scan"));
        }
        // Frames follow each other without a gap, whatever their size in bits.
        let n = rows * cols;
        let mut packed = vec![0u8; (n * frames.len()).div_ceil(8)];
        for (f, bits) in pixels.iter().enumerate() {
            for i in (0..n).filter(|i| bits[i / 8] >> (i % 8) & 1 == 1) {
                let at = f * n + i;
                packed[at / 8] |= 1 << (at % 8);
            }
        }
        Ok(Self {
            rows,
            cols,
            frames,
            packing: Packing::Bits,
            pixels: packed,
            series: self.series.clone(),
            frame_of_reference: self.frame_of_reference.clone(),
            description: self.description.clone(),
            maker: self.maker.clone(),
            structures: self.structures.clone(),
        })
    }

    /// Put the mask on `series`, or say why it doesn't go there.
    pub fn place(self, series: &Series) -> Result<Placed> {
        self.put(series, false)
    }

    /// The same where a list has it down for this scan (`listed`): one that
    /// names a scan nobody published, or none, then goes by its frame of
    /// reference.
    pub(crate) fn put(self, series: &Series, listed: bool) -> Result<Placed> {
        let named = self.series == series.series_instance_uid;
        let shares = !self.frame_of_reference.is_empty()
            && self.frame_of_reference == series.frame_of_reference;
        if !named && !(listed && shares) {
            return Err(bad(if self.series.is_empty() {
                "it doesn't say which scan it was drawn on"
            } else {
                "it was drawn on another scan"
            }));
        }
        let spacing = pixel_size(series)?;
        let places = places(series)?;
        let orientation = facing(series)?;
        let n = normal(&orientation);
        let askew = |f: &Frame| {
            let (r, c) = axes(&f.grid.orientation);
            dot(r, n).abs() > 1e-3 || dot(c, n).abs() > 1e-3
        };
        if !named && self.frames.iter().any(askew) {
            let turned = self.turned_to(series)?;
            return turned.put(series, listed);
        }
        let near = near(series);
        // How far each frame placed is from its slice: a mask finer than the
        // scan has several near one, and the nearest is that slice's.
        let mut at: BTreeMap<(usize, u16), (f64, usize, u64)> = BTreeMap::new();
        let mut unplaced = 0;
        for (f, frame) in self.frames.iter().enumerate() {
            let counts = self.counts(f);
            if counts.is_empty() {
                continue;
            }
            let (r, c) = axes(&frame.grid.orientation);
            if dot(r, n).abs() > 1e-3 || dot(c, n).abs() > 1e-3 {
                return Err(bad("its slices run another way than the scan's"));
            }
            let there = dot(frame.grid.position, n);
            let off = |k: &usize| (places[*k].1 - there).abs();
            // The slice it names, where that is where it sits: a series can
            // hold two slices at one place.
            let slice = frame
                .instance
                .as_ref()
                .and_then(|i| series.slices.iter().position(|s| s.sop_instance_uid == *i))
                .filter(|k| off(k) <= near)
                .or_else(|| {
                    (0..series.slices.len())
                        .min_by(|a, b| off(a).total_cmp(&off(b)))
                        .filter(|k| off(k) <= near)
                });
            let Some(k) = slice else {
                unplaced += 1;
                continue;
            };
            for (s, count) in counts {
                let here = (off(&k), f, count);
                at.entry((k, s))
                    .and_modify(|was| {
                        if here.0 < was.0 {
                            *was = here;
                        }
                    })
                    .or_insert(here);
            }
        }
        // Its slices lie between the scan's.
        if !named && unplaced > 0 {
            return self.turned_to(series)?.put(series, listed);
        }
        if at.is_empty() {
            return Err(bad(if unplaced > 0 {
                "none of it lies on a slice of this scan"
            } else {
                "it is empty"
            }));
        }
        Ok(Placed {
            description: self.description.clone(),
            maker: self.maker.clone(),
            structures: self.structures.clone(),
            depth: depth(series),
            at: at.iter().map(|(k, (_, _, n))| (*k, *n)).collect(),
            unplaced,
            edges: Edges::Mask {
                frames: at.into_iter().map(|(k, (_, f, _))| (k, f)).collect(),
                seg: Box::new(self),
                grids: places
                    .into_iter()
                    .map(|(position, _)| Grid {
                        position,
                        orientation,
                        spacing,
                    })
                    .collect(),
            },
        })
    }
}

/// Where each frame sits and what it is of: from its own functional groups,
/// or the ones all frames share.
fn frames(o: &Obj, packing: Packing) -> Result<Vec<Frame>> {
    let each = items(o, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
    let count = int(o, tags::NUMBER_OF_FRAMES).unwrap_or(1) as usize;
    if each.len() != count || count > MAX_FRAMES {
        return Err(bad("it doesn't say where each of its frames is"));
    }
    let shared = items(o, tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE).first();
    let group = |f: &'_ Obj, tag| -> Option<Obj> {
        items(f, tag)
            .first()
            .or_else(|| items(shared?, tag).first())
            .cloned()
    };
    each.iter()
        .map(|f| {
            let position = group(f, tags::PLANE_POSITION_SEQUENCE)
                .and_then(|g| floats::<3>(&g, tags::IMAGE_POSITION_PATIENT));
            let orientation = group(f, tags::PLANE_ORIENTATION_SEQUENCE)
                .and_then(|g| floats::<6>(&g, tags::IMAGE_ORIENTATION_PATIENT));
            let spacing = group(f, tags::PIXEL_MEASURES_SEQUENCE)
                .and_then(|g| floats::<2>(&g, tags::PIXEL_SPACING))
                .filter(|s| s.iter().all(|v| *v > 0.0));
            let (Some(position), Some(orientation), Some(spacing)) =
                (position, orientation, spacing)
            else {
                return Err(bad("it doesn't say where each of its frames is"));
            };
            let structure = group(f, tags::SEGMENT_IDENTIFICATION_SEQUENCE)
                .and_then(|g| int(&g, tags::REFERENCED_SEGMENT_NUMBER))
                .and_then(|n| u16::try_from(n).ok());
            if packing == Packing::Bits && structure.is_none() {
                return Err(bad("a frame doesn't say which structure it is of"));
            }
            let instance = group(f, tags::DERIVATION_IMAGE_SEQUENCE).and_then(|d| {
                let source = items(&d, tags::SOURCE_IMAGE_SEQUENCE).first()?;
                text(source, tags::REFERENCED_SOP_INSTANCE_UID)
            });
            Ok(Frame {
                grid: Grid {
                    position,
                    orientation,
                    spacing,
                },
                structure,
                instance,
            })
        })
        .collect()
}

impl Placed {
    /// The file's own title.
    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn structures(&self) -> &[Structure] {
        &self.structures
    }

    /// Whether Patina wrote the file.
    pub fn by_patina(&self) -> bool {
        self.maker == crate::anatomy::MAKER
    }

    /// Volume of structure `number`: its pixels, each as deep as slices are
    /// apart. None where the file holds edges and no pixels, or the scan
    /// doesn't say how far apart its slices are.
    pub fn volume_ml(&self, number: u16) -> Option<f64> {
        let Edges::Mask { seg, frames, .. } = &self.edges else {
            return None;
        };
        let mm2: f64 = self
            .at
            .iter()
            .filter(|((_, s), _)| *s == number)
            .map(|(at, n)| {
                let [down, across] = seg.frames[frames[at]].grid.spacing;
                *n as f64 * down * across
            })
            .sum();
        Some(mm2 * self.depth.1? / 1000.0)
    }

    /// Whether structure `number` reaches the first or the last slice, so
    /// that part of it may lie outside the scan.
    pub fn cut_off(&self, number: u16) -> bool {
        let last = self.depth.0.saturating_sub(1);
        self.at.contains_key(&(0, number)) || self.at.contains_key(&(last, number))
    }

    /// The slices that show structure `number`, in order.
    pub fn slices(&self, number: u16) -> impl Iterator<Item = usize> + '_ {
        self.at
            .keys()
            .filter(move |(_, s)| *s == number)
            .map(|(k, _)| *k)
    }

    /// The slice that shows most of structure `number`.
    pub fn best_slice(&self, number: u16) -> Option<usize> {
        self.at
            .iter()
            .filter(|((_, s), _)| *s == number)
            .max_by_key(|((k, _), n)| (**n, std::cmp::Reverse(*k)))
            .map(|((k, _), _)| *k)
    }

    /// The edges of structure `number` on slice `k`: one for each piece,
    /// and one for each hole in a piece.
    pub fn outlines(&self, k: usize, number: u16) -> Vec<Loop> {
        let (seg, frames, grids) = match &self.edges {
            Edges::Drawn(all) => return all.get(&(k, number)).cloned().unwrap_or_default(),
            Edges::Mask { seg, frames, grids } => (seg, frames, grids),
        };
        let Some(&f) = frames.get(&(k, number)) else {
            return Vec::new();
        };
        let (from, to) = (seg.frames[f].grid, grids[k]);
        let ((r, c), (tr, tc)) = (axes(&from.orientation), axes(&to.orientation));
        let place = |[x, y]: [i64; 2]| {
            // A corner of the mask's pixels, half a pixel before its centre.
            let (u, v) = (
                (x as f64 - 0.5) * from.spacing[1],
                (y as f64 - 0.5) * from.spacing[0],
            );
            let p: [f64; 3] =
                std::array::from_fn(|i| from.position[i] + r[i] * u + c[i] * v - to.position[i]);
            [
                dot(p, tr) / to.spacing[1] + 0.5,
                dot(p, tc) / to.spacing[0] + 0.5,
            ]
        };
        let (w, h) = (seg.cols as i64, seg.rows as i64);
        trace(w, h, |x, y| seg.holds(f, number, x as usize, y as usize))
            .into_iter()
            .map(|l| l.into_iter().map(place).collect())
            .collect()
    }
}

/// The closed edges around the pixels of a `w` × `h` image that `inside`
/// says are in, as pixel corners, with a point only where the edge turns.
/// Pixels that touch at a corner alone are separate pieces.
fn trace(w: i64, h: i64, inside: impl Fn(i64, i64) -> bool) -> Vec<Vec<[i64; 2]>> {
    let is = |x: i64, y: i64| x >= 0 && y >= 0 && x < w && y < h && inside(x, y);
    // Directions: right, down, left, up. An edge keeps the inside on its
    // right, so each has a stretch that runs right along the top of a pixel.
    const STEP: [[i64; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
    // The pixels ahead of a corner, on the right and on the left.
    const RIGHT: [[i64; 2]; 4] = [[0, 0], [-1, 0], [-1, -1], [0, -1]];
    const LEFT: [[i64; 2]; 4] = [[0, -1], [0, 0], [-1, 0], [-1, -1]];
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if !is(x, y) || is(x, y - 1) || seen.contains(&[x, y]) {
                continue;
            }
            let (mut at, mut d) = ([x, y], 0);
            let mut points = Vec::new();
            loop {
                if d == 0 && !seen.insert(at) {
                    break;
                }
                at = [at[0] + STEP[d][0], at[1] + STEP[d][1]];
                let ahead = |o: [i64; 2]| is(at[0] + o[0], at[1] + o[1]);
                let turn = match (ahead(RIGHT[d]), ahead(LEFT[d])) {
                    (true, true) => 3,
                    (true, false) => 0,
                    (false, _) => 1,
                };
                if turn != 0 {
                    points.push(at);
                    d = (d + turn) % 4;
                }
            }
            out.push(points);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Structure, named, told_apart, trace};

    #[test]
    fn structures_of_one_name_are_told_apart() {
        let all: Vec<Structure> = [
            ("Liver", "MANUAL"),
            ("liver", "AUTOMATIC"),
            ("Airway", "AUTOMATIC"),
            ("Airway", "AUTOMATIC"),
            ("Spleen", "AUTOMATIC"),
        ]
        .iter()
        .map(|(name, made)| Structure {
            number: 1,
            name: (*name).into(),
            made: (*made).into(),
            program: String::new(),
        })
        .collect();
        let names = [
            "Liver (by hand)",
            "liver (by software)",
            "Airway (1)",
            "Airway (2)",
            "Spleen",
        ];
        assert_eq!(told_apart(&all), names);
        assert_eq!(named(&all, "airway (2)"), Ok(Some(3)));
        assert_eq!(named(&all, "spleen"), Ok(Some(4)));
        assert_eq!(named(&all, "Heart"), Ok(None));
        let why = named(&all, "Airway").unwrap_err();
        assert!(why.ends_with("ask for Airway (1) or Airway (2)"), "{why}");
    }

    fn edges(rows: &[&str]) -> Vec<Vec<[i64; 2]>> {
        let at = |x: i64, y: i64| rows[y as usize].as_bytes()[x as usize] == b'#';
        trace(rows[0].len() as i64, rows.len() as i64, at)
    }

    /// Twice the area inside, negative for a hole.
    fn twice(l: &[[i64; 2]]) -> i64 {
        (0..l.len())
            .map(|i| (l[i], l[(i + 1) % l.len()]))
            .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
            .sum()
    }

    #[test]
    fn edges_follow_the_pixels() {
        let one = edges(&["...", ".#.", "..."]);
        assert_eq!(one, [[[2, 1], [2, 2], [1, 2], [1, 1]]]);
        // A ring: its outside, and the hole in it.
        let ring = edges(&["###", "#.#", "###"]);
        assert_eq!(ring.iter().map(|l| twice(l)).collect::<Vec<_>>(), [18, -2]);
        // Touching at a corner: two pieces. Holes that do: one hole.
        assert_eq!(edges(&["#.", ".#"]).len(), 2);
        assert_eq!(edges(&["####", "#.##", "##.#", "####"]).len(), 2);
        assert_eq!(edges(&["###", "###"]), [[[3, 0], [3, 2], [0, 2], [0, 0]]]);
        assert!(edges(&["...", "..."]).is_empty());
    }

    #[test]
    fn edges_enclose_exactly_the_pixels() {
        // A fixed scramble of every shape a mask can have.
        let mut n = 7u32;
        for _ in 0..200 {
            let bits: Vec<bool> = (0..63)
                .map(|_| {
                    n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    n >> 16 & 3 != 0
                })
                .collect();
            let l = trace(9, 7, |x, y| bits[(y * 9 + x) as usize]);
            let count = bits.iter().filter(|b| **b).count() as i64;
            assert_eq!(l.iter().map(|l| twice(l)).sum::<i64>(), 2 * count);
        }
    }
}
