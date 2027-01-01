//! Published contours: a DICOM RT Structure Set (RTSTRUCT), the format
//! radiotherapy planning draws in, put on the slices of the scan it was
//! drawn on.
//!
//! It holds structures (a tumour, an organ at risk) as closed lines, each a
//! list of points in the patient. [`Contours::read`] reads one;
//! [`Contours::place`] finds the slice each line lies in and turns its points
//! into that slice's pixels. The lines are drawn as they are: nothing is
//! filled in between slices, smoothed or measured.

use std::collections::BTreeMap;

use dicom_dictionary_std::{tags, uids};
use dicom_object::FileDicomObject;

use crate::seg::{self, Edges, Loop, Obj, Placed, Segmentation, Structure, axes, bad, depth, dot};
use crate::{Result, Series, normal, open_bytes};

#[derive(Debug, Clone)]
struct Contour {
    structure: u16,
    /// In the patient, in mm.
    points: Vec<[f64; 3]>,
    /// The slice it says it was drawn on.
    instance: Option<String>,
}

/// Contours as their file has them.
#[derive(Debug, Clone)]
pub struct Contours {
    /// Series Instance UID of the scan they were drawn on.
    pub series: String,
    pub description: String,
    /// Those with something drawn, numbered from 1 in the file's order.
    pub structures: Vec<Structure>,
    drawn: Vec<Contour>,
    /// Lines of a kind that is not drawn, such as open ones.
    other: usize,
}

impl Contours {
    /// Read an RTSTRUCT file held in memory.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        Self::of(&open_bytes(bytes, false).map_err(bad)?)
    }

    fn of(o: &FileDicomObject<Obj>) -> Result<Self> {
        if !is_structure_set(o) {
            return Err(bad("the file is not a DICOM RT Structure Set"));
        }
        let scans: Vec<String> = seg::items(o, tags::REFERENCED_FRAME_OF_REFERENCE_SEQUENCE)
            .iter()
            .flat_map(|f| seg::items(f, tags::RT_REFERENCED_STUDY_SEQUENCE))
            .flat_map(|s| seg::items(s, tags::RT_REFERENCED_SERIES_SEQUENCE))
            .filter_map(|s| seg::text(s, tags::SERIES_INSTANCE_UID))
            .collect();
        let series = scans
            .first()
            .cloned()
            .ok_or_else(|| bad("the file doesn't say which scan it was drawn on"))?;
        if scans.iter().any(|s| *s != series) {
            return Err(bad("they were drawn on more than one scan"));
        }
        let lines: BTreeMap<u32, &[Obj]> = seg::items(o, tags::ROI_CONTOUR_SEQUENCE)
            .iter()
            .filter_map(|r| {
                let number = seg::int(r, tags::REFERENCED_ROI_NUMBER)?;
                Some((number, seg::items(r, tags::CONTOUR_SEQUENCE)))
            })
            .collect();
        let (mut structures, mut drawn, mut other) = (Vec::new(), Vec::new(), 0);
        for r in seg::items(o, tags::STRUCTURE_SET_ROI_SEQUENCE) {
            // One planned for but never drawn is no outline.
            let Some(lines) = seg::int(r, tags::ROI_NUMBER)
                .and_then(|n| lines.get(&n))
                .filter(|l| !l.is_empty())
            else {
                continue;
            };
            let number = u16::try_from(structures.len() + 1)
                .map_err(|_| bad("the file has too many structures"))?;
            for l in *lines {
                match contour(l, number)? {
                    Some(c) => drawn.push(c),
                    None => other += 1,
                }
            }
            structures.push(Structure {
                number,
                name: seg::text(r, tags::ROI_NAME).unwrap_or_else(|| format!("Structure {number}")),
                made: seg::text(r, tags::ROI_GENERATION_ALGORITHM).unwrap_or_default(),
                program: String::new(),
            });
        }
        Ok(Self {
            series,
            description: seg::text(o, tags::SERIES_DESCRIPTION)
                .or_else(|| seg::text(o, tags::STRUCTURE_SET_LABEL))
                .unwrap_or_default(),
            structures,
            drawn,
            other,
        })
    }

    /// Put the contours on `series`, or say why they don't go there.
    pub fn place(self, series: &Series) -> Result<Placed> {
        if self.series != series.series_instance_uid {
            return Err(bad("they were drawn on another scan"));
        }
        let [row, col] = seg::pixel_size(series)?;
        let places = seg::places(series)?;
        let orientation = seg::facing(series)?;
        let n = normal(&orientation);
        let (r, c) = axes(&orientation);
        let near = seg::near(series);
        let mut edges: BTreeMap<(usize, u16), Vec<Loop>> = BTreeMap::new();
        let mut unplaced = self.other;
        for line in &self.drawn {
            // How far its furthest point is from slice `k`.
            let off = |k: usize| {
                let there = places[k].1;
                line.points
                    .iter()
                    .map(|p| (dot(*p, n) - there).abs())
                    .fold(0.0, f64::max)
            };
            // The slice it names, where that is where it lies: a series can
            // hold two slices at one place.
            let slice = line
                .instance
                .as_ref()
                .and_then(|i| series.slices.iter().position(|s| s.sop_instance_uid == *i))
                .filter(|k| off(*k) <= near)
                .or_else(|| {
                    (0..series.slices.len())
                        .map(|k| (k, off(k)))
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .filter(|(_, d)| *d <= near)
                        .map(|(k, _)| k)
                });
            let Some(k) = slice else {
                unplaced += 1;
                continue;
            };
            let from = places[k].0;
            let points = line.points.iter().map(|p| {
                let d: [f64; 3] = std::array::from_fn(|i| p[i] - from[i]);
                // From the centre of the first pixel, half a pixel in.
                [dot(d, r) / col + 0.5, dot(d, c) / row + 0.5]
            });
            edges
                .entry((k, line.structure))
                .or_default()
                .push(points.collect());
        }
        if edges.is_empty() {
            return Err(bad(if unplaced > 0 {
                "none of them lies on a slice of this scan"
            } else {
                "it is empty"
            }));
        }
        Ok(Placed {
            description: self.description,
            maker: String::new(),
            structures: self.structures,
            depth: depth(series),
            at: edges
                .iter()
                .map(|(at, l)| (*at, l.iter().map(covers).sum::<f64>().ceil() as u64))
                .collect(),
            unplaced,
            edges: Edges::Drawn(edges),
        })
    }
}

/// One line of structure `structure`; none if it is not one that is drawn.
fn contour(o: &Obj, structure: u16) -> Result<Option<Contour>> {
    let kind = seg::text(o, tags::CONTOUR_GEOMETRIC_TYPE).unwrap_or_default();
    if !["CLOSED_PLANAR", "CLOSEDPLANAR_XOR", "POINT"].contains(&kind.as_str()) {
        return Ok(None);
    }
    let numbers = o
        .get(tags::CONTOUR_DATA)
        .and_then(|e| e.to_multi_float64().ok())
        .filter(|v| !v.is_empty() && v.iter().all(|x| x.is_finite()))
        .ok_or_else(|| bad("a contour has no points"))?;
    let (points, []) = numbers.as_chunks::<3>() else {
        return Err(bad("a contour's points are cut short"));
    };
    Ok(Some(Contour {
        structure,
        points: points.to_vec(),
        instance: seg::items(o, tags::CONTOUR_IMAGE_SEQUENCE)
            .first()
            .and_then(|i| seg::text(i, tags::REFERENCED_SOP_INSTANCE_UID)),
    }))
}

/// About how many pixels a line runs around: only to find the slice that
/// shows most of a structure.
fn covers(l: &Loop) -> f64 {
    let twice: f64 = (0..l.len())
        .map(|i| (l[i], l[(i + 1) % l.len()]))
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum();
    (twice / 2.0).abs()
}

fn is_structure_set(o: &FileDicomObject<Obj>) -> bool {
    o.meta()
        .media_storage_sop_class_uid()
        .trim_end_matches('\0')
        == uids::RT_STRUCTURE_SET_STORAGE
}

/// Outlines in either format they are published in.
#[derive(Debug, Clone)]
pub enum Published {
    Mask(Segmentation),
    Contours(Contours),
}

impl Published {
    /// Read a DICOM Segmentation or RT Structure Set held in memory.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let file = open_bytes(bytes, false).map_err(bad)?;
        if is_structure_set(&file) {
            Contours::of(&file).map(Self::Contours)
        } else {
            Segmentation::of(&file).map(Self::Mask)
        }
    }

    /// Series Instance UID of the scan they were drawn on.
    pub fn series(&self) -> &str {
        match self {
            Self::Mask(m) => &m.series,
            Self::Contours(c) => &c.series,
        }
    }

    /// Put them on `series`, or say why they don't go there.
    pub fn place(self, series: &Series) -> Result<Placed> {
        match self {
            Self::Mask(m) => m.place(series),
            Self::Contours(c) => c.place(series),
        }
    }

    /// The same where their publisher or a list says they are of this scan:
    /// a mask that names a scan nobody published, or none, then goes by its
    /// frame of reference.
    pub fn place_listed(self, series: &Series) -> Result<Placed> {
        match self {
            Self::Mask(m) => m.put(series, true),
            Self::Contours(c) => c.place(series),
        }
    }
}
