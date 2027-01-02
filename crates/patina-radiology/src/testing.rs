//! Synthetic CT series for tests: real DICOM files (Explicit VR Little
//! Endian) of a phantom, so tests need no downloads.
//!
//! The phantom is air (−1000 HU) around a water cylinder (0 HU) with a bone
//! rod (+1000 HU) whose centre moves with the slice, so a test can tell
//! slices apart and check they come out in patient order.

use std::path::{Path, PathBuf};

use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

/// How to write the phantom.
#[derive(Debug, Clone)]
pub struct Phantom {
    pub slices: usize,
    pub size: u32,
    pub spacing_mm: f64,
    pub thickness_mm: f64,
    pub study_uid: String,
    pub series_uid: String,
    pub description: String,
    pub series_number: i32,
    /// Write files in this order of slice index, named `0001.dcm`...,
    /// so file order is not slice order.
    pub shuffle: bool,
    /// Slices run left to right through the body rather than foot to head.
    pub sagittal: bool,
    /// Pixel Spacing, the same both ways; none leaves it out of the files.
    pub pixel_mm: Option<f64>,
    /// Give each slice its Image Position; false leaves it out of the files.
    pub positions: bool,
    /// Say which way the slices face (Image Orientation); false leaves it
    /// out of the files.
    pub oriented: bool,
    pub modality: String,
    /// Write PET as scanners do: no window in the files, and each slice with
    /// a Rescale Slope of its own, this times its number from 1. Air is 0,
    /// the cylinder 1000 slopes and the rod 2000.
    pub pet_slope: Option<f64>,
    /// The code of what the values are in (Units); none leaves it out.
    pub units: Option<String>,
    /// Frame of Reference UID, of the scan and of a mask on it.
    pub frame_of_reference: String,
    /// Leave the patient out, and what is said of the study but its UID, as
    /// some tools do in a file they add to a study.
    pub nameless: bool,
    pub study_date: String,
    pub patient_id: String,
}

impl Default for Phantom {
    fn default() -> Self {
        Self {
            slices: 12,
            size: 64,
            spacing_mm: 2.5,
            thickness_mm: 2.5,
            study_uid: "1.2.826.0.1.3680043.10.1234".into(),
            series_uid: "1.2.826.0.1.3680043.10.1234.1".into(),
            description: "Phantom".into(),
            series_number: 1,
            shuffle: true,
            sagittal: false,
            pixel_mm: Some(0.8),
            positions: true,
            oriented: true,
            modality: "CT".into(),
            pet_slope: None,
            units: None,
            frame_of_reference: "1.2.826.0.1.3680043.10.1234.5".into(),
            nameless: false,
            study_date: "20261221".into(),
            patient_id: "PHANTOM-001".into(),
        }
    }
}

/// The phantom's value in HU at pixel (x, y) of slice `k`.
pub fn phantom_hu(p: &Phantom, k: usize, x: u32, y: u32) -> i16 {
    let s = f64::from(p.size);
    let (cx, cy) = (s / 2.0, s / 2.0);
    let (dx, dy) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
    let r = (dx * dx + dy * dy).sqrt();
    let rod_x = s * 0.25 + (k as f64) * s * 0.5 / p.slices.max(1) as f64;
    let (bx, by) = (f64::from(x) + 0.5 - rod_x, f64::from(y) + 0.5 - cy);
    if (bx * bx + by * by).sqrt() < s * 0.06 {
        1000
    } else if r < s * 0.4 {
        0
    } else {
        -1000
    }
}

/// Write the phantom into `dir`, one file per slice. Returns the paths in
/// slice order (foot to head along +z).
pub fn write_phantom(dir: &Path, p: &Phantom) -> std::io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let order: Vec<usize> = if p.shuffle {
        // A fixed permutation: odd slices first, then even, reversed.
        let mut v: Vec<usize> = (0..p.slices).filter(|k| k % 2 == 1).collect();
        v.extend((0..p.slices).filter(|k| k % 2 == 0).rev());
        v
    } else {
        (0..p.slices).collect()
    };
    let mut paths = vec![PathBuf::new(); p.slices];
    for (file_no, &k) in order.iter().enumerate() {
        let path = dir.join(format!("{:04}.dcm", file_no + 1));
        write_slice(&path, p, k).map_err(std::io::Error::other)?;
        paths[k] = path;
    }
    Ok(paths)
}

fn write_slice(path: &Path, p: &Phantom, k: usize) -> Result<(), String> {
    let sop = format!("{}.{}", p.series_uid, k + 1);
    let mut obj = InMemDicomObject::new_empty();
    let mut put = |tag, vr, v: PrimitiveValue| {
        obj.put(DataElement::new(tag, vr, v));
    };
    let s = |x: &str| PrimitiveValue::from(x);
    put(tags::SOP_CLASS_UID, VR::UI, s(uids::CT_IMAGE_STORAGE));
    put(tags::SOP_INSTANCE_UID, VR::UI, s(&sop));
    put(tags::STUDY_INSTANCE_UID, VR::UI, s(&p.study_uid));
    put(
        tags::FRAME_OF_REFERENCE_UID,
        VR::UI,
        s(&p.frame_of_reference),
    );
    put(tags::SERIES_INSTANCE_UID, VR::UI, s(&p.series_uid));
    put(tags::MODALITY, VR::CS, s(&p.modality));
    put(tags::SERIES_DESCRIPTION, VR::LO, s(&p.description));
    put(tags::BODY_PART_EXAMINED, VR::CS, s("CHEST"));
    put(tags::SERIES_NUMBER, VR::IS, s(&p.series_number.to_string()));
    // A made-up patient, so archive tests have study fields to compare.
    if p.nameless {
        // One is empty and the others are missing: both happen.
        put(tags::PATIENT_ID, VR::LO, s(""));
    } else {
        put(tags::PATIENT_NAME, VR::PN, s("Phantom^Test"));
        put(tags::PATIENT_ID, VR::LO, s(&p.patient_id));
        put(tags::PATIENT_BIRTH_DATE, VR::DA, s("19700101"));
        put(tags::PATIENT_SEX, VR::CS, s("O"));
        put(tags::STUDY_DATE, VR::DA, s(&p.study_date));
        put(tags::STUDY_TIME, VR::TM, s("101500"));
        put(tags::ACCESSION_NUMBER, VR::SH, s("ACC-0001"));
        put(tags::STUDY_ID, VR::SH, s("1"));
        put(tags::STUDY_DESCRIPTION, VR::LO, s("Phantom study"));
    }
    put(tags::REFERRING_PHYSICIAN_NAME, VR::PN, s(""));
    // Instance numbers run backwards, so sorting by them would be wrong.
    put(
        tags::INSTANCE_NUMBER,
        VR::IS,
        s(&(p.slices - k).to_string()),
    );
    let z = k as f64 * p.spacing_mm;
    if p.positions {
        put(
            tags::IMAGE_POSITION_PATIENT,
            VR::DS,
            s(&if p.sagittal {
                format!("{z}\\-100\\100")
            } else {
                format!("-100\\-100\\{z}")
            }),
        );
    }
    if p.oriented {
        put(
            tags::IMAGE_ORIENTATION_PATIENT,
            VR::DS,
            s(if p.sagittal {
                "0\\1\\0\\0\\0\\-1"
            } else {
                "1\\0\\0\\0\\1\\0"
            }),
        );
    }
    if let Some(mm) = p.pixel_mm {
        put(tags::PIXEL_SPACING, VR::DS, s(&format!("{mm}\\{mm}")));
    }
    put(
        tags::SLICE_THICKNESS,
        VR::DS,
        s(&p.thickness_mm.to_string()),
    );
    put(tags::SAMPLES_PER_PIXEL, VR::US, PrimitiveValue::from(1u16));
    put(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, s("MONOCHROME2"));
    put(tags::ROWS, VR::US, PrimitiveValue::from(p.size as u16));
    put(tags::COLUMNS, VR::US, PrimitiveValue::from(p.size as u16));
    put(tags::BITS_ALLOCATED, VR::US, PrimitiveValue::from(16u16));
    put(tags::BITS_STORED, VR::US, PrimitiveValue::from(12u16));
    put(tags::HIGH_BIT, VR::US, PrimitiveValue::from(11u16));
    // Unsigned stored values with intercept −1024, as many scanners write.
    put(
        tags::PIXEL_REPRESENTATION,
        VR::US,
        PrimitiveValue::from(0u16),
    );
    let zero = if let Some(slope) = p.pet_slope {
        put(tags::RESCALE_INTERCEPT, VR::DS, s("0"));
        let own = slope * (k + 1) as f64;
        put(tags::RESCALE_SLOPE, VR::DS, s(&format!("{own:e}")));
        1000
    } else {
        put(tags::RESCALE_INTERCEPT, VR::DS, s("-1024"));
        put(tags::RESCALE_SLOPE, VR::DS, s("1"));
        put(tags::WINDOW_CENTER, VR::DS, s("40"));
        put(tags::WINDOW_WIDTH, VR::DS, s("400"));
        1024
    };
    if let Some(units) = &p.units {
        put(tags::UNITS, VR::CS, s(units));
    }
    let mut bytes = Vec::with_capacity((p.size * p.size * 2) as usize);
    for y in 0..p.size {
        for x in 0..p.size {
            let stored = (i32::from(phantom_hu(p, k, x, y)) + zero) as u16;
            bytes.extend_from_slice(&stored.to_le_bytes());
        }
    }
    put(tags::PIXEL_DATA, VR::OW, PrimitiveValue::from(bytes));
    // with_meta fills in the SOP class and instance from the dataset.
    let meta = FileMetaTableBuilder::new().transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    obj.with_meta(meta)
        .map_err(|e| e.to_string())?
        .write_to_file(path)
        .map_err(|e| e.to_string())
}

/// Write radiotherapy contours on the phantom to `path`: a DICOM RT Structure
/// Set with a square "Box", 20 mm wide round (0, 0), on every slice, a point
/// "Mark" at its corner on slice 3, and a "Heart" that was never drawn.
pub fn write_contours(path: &Path, p: &Phantom) -> Result<(), String> {
    let item = |all: &[(Tag, VR, &str)]| {
        InMemDicomObject::from_element_iter(
            all.iter()
                .map(|(t, vr, v)| DataElement::new(*t, *vr, PrimitiveValue::from(*v))),
        )
    };
    let seq = |tag, items: Vec<InMemDicomObject>| {
        DataElement::new(tag, VR::SQ, DataSetSequence::from(items))
    };
    let line = |kind: &str, points: &str| {
        item(&[
            (tags::CONTOUR_GEOMETRIC_TYPE, VR::CS, kind),
            (tags::CONTOUR_DATA, VR::DS, points),
        ])
    };
    let at = |k: usize| k as f64 * p.spacing_mm;
    let boxes = (0..p.slices).map(|k| {
        let z = at(k);
        line(
            "CLOSED_PLANAR",
            &format!("-10\\-10\\{z}\\10\\-10\\{z}\\10\\10\\{z}\\-10\\10\\{z}"),
        )
    });
    let drawn = |number: &str, lines: Vec<InMemDicomObject>| {
        let mut o = item(&[(tags::REFERENCED_ROI_NUMBER, VR::IS, number)]);
        if !lines.is_empty() {
            o.put(seq(tags::CONTOUR_SEQUENCE, lines));
        }
        o
    };
    let named = |number: &str, name: &str| {
        item(&[
            (tags::ROI_NUMBER, VR::IS, number),
            (tags::ROI_NAME, VR::LO, name),
            (tags::ROI_GENERATION_ALGORITHM, VR::CS, "MANUAL"),
        ])
    };
    let mut study = InMemDicomObject::new_empty();
    study.put(seq(
        tags::RT_REFERENCED_SERIES_SEQUENCE,
        vec![item(&[(tags::SERIES_INSTANCE_UID, VR::UI, &p.series_uid)])],
    ));
    let mut frame = InMemDicomObject::new_empty();
    frame.put(seq(tags::RT_REFERENCED_STUDY_SEQUENCE, vec![study]));
    let mut obj = item(&[
        (tags::SOP_CLASS_UID, VR::UI, uids::RT_STRUCTURE_SET_STORAGE),
        (
            tags::SOP_INSTANCE_UID,
            VR::UI,
            &format!("{}.800", p.series_uid),
        ),
        (tags::STUDY_INSTANCE_UID, VR::UI, &p.study_uid),
        (
            tags::SERIES_INSTANCE_UID,
            VR::UI,
            &format!("{}.8", p.series_uid),
        ),
        (tags::MODALITY, VR::CS, "RTSTRUCT"),
        (tags::STRUCTURE_SET_LABEL, VR::SH, "Phantom contours"),
    ]);
    obj.put(seq(
        tags::REFERENCED_FRAME_OF_REFERENCE_SEQUENCE,
        vec![frame],
    ));
    // Numbers as planning systems leave them, and not in one order.
    obj.put(seq(
        tags::STRUCTURE_SET_ROI_SEQUENCE,
        vec![
            named("12", "Heart"),
            named("70001", "Box"),
            named("4", "Mark"),
        ],
    ));
    obj.put(seq(
        tags::ROI_CONTOUR_SEQUENCE,
        vec![
            drawn("4", vec![line("POINT", &format!("10\\10\\{}", at(3)))]),
            drawn("12", Vec::new()),
            drawn("70001", boxes.collect()),
        ],
    ));
    let meta = FileMetaTableBuilder::new().transfer_syntax(uids::IMPLICIT_VR_LITTLE_ENDIAN);
    obj.with_meta(meta)
        .map_err(|e| e.to_string())?
        .write_to_file(path)
        .map_err(|e| e.to_string())
}

/// Write a mask of the phantom to `path`, as published ones come: a DICOM
/// Segmentation of its "Body" (1, cylinder and rod) and its "Rod" (2), one
/// frame for each structure on each slice, with rows stored back to front.
/// `made` is its Segment Algorithm Type.
pub fn write_mask(path: &Path, p: &Phantom, made: &str) -> Result<(), String> {
    write_named_mask(path, p, made, ["Body", "Rod"])
}

/// The same, with other names for its two structures.
pub fn write_named_mask(
    path: &Path,
    p: &Phantom,
    made: &str,
    names: [&str; 2],
) -> Result<(), String> {
    let s = |x: &str| PrimitiveValue::from(x);
    let us = |x: u16| PrimitiveValue::from(x);
    let item = |all: Vec<(Tag, VR, PrimitiveValue)>| {
        InMemDicomObject::from_element_iter(
            all.into_iter().map(|(t, vr, v)| DataElement::new(t, vr, v)),
        )
    };
    let seq = |tag, items: Vec<InMemDicomObject>| {
        DataElement::new(tag, VR::SQ, DataSetSequence::from(items))
    };
    let structure = |n: u16, name: &str| {
        item(vec![
            (tags::SEGMENT_NUMBER, VR::US, us(n)),
            (tags::SEGMENT_LABEL, VR::LO, s(name)),
            (tags::SEGMENT_ALGORITHM_TYPE, VR::CS, s(made)),
        ])
    };
    let mut frames = Vec::new();
    let mut bits = Vec::new();
    // The last row first: the first pixel is the one at the bottom left.
    let bottom = -100.0 + f64::from(p.size - 1) * 0.8;
    for (n, least) in [(1u16, 0i16), (2, 1000)] {
        for k in 0..p.slices {
            for y in (0..p.size).rev() {
                bits.extend((0..p.size).map(|x| phantom_hu(p, k, x, y) >= least));
            }
            let z = k as f64 * p.spacing_mm;
            let mut frame = InMemDicomObject::new_empty();
            frame.put(seq(
                tags::PLANE_POSITION_SEQUENCE,
                vec![item(vec![(
                    tags::IMAGE_POSITION_PATIENT,
                    VR::DS,
                    s(&format!("-100\\{bottom}\\{z}")),
                )])],
            ));
            frame.put(seq(
                tags::SEGMENT_IDENTIFICATION_SEQUENCE,
                vec![item(vec![(tags::REFERENCED_SEGMENT_NUMBER, VR::US, us(n))])],
            ));
            frames.push(frame);
        }
    }
    let count = frames.len();
    let mut shared = InMemDicomObject::new_empty();
    shared.put(seq(
        tags::PLANE_ORIENTATION_SEQUENCE,
        vec![item(vec![(
            tags::IMAGE_ORIENTATION_PATIENT,
            VR::DS,
            s("1\\0\\0\\0\\-1\\0"),
        )])],
    ));
    shared.put(seq(
        tags::PIXEL_MEASURES_SEQUENCE,
        vec![item(vec![(tags::PIXEL_SPACING, VR::DS, s("0.8\\0.8"))])],
    ));
    let mut obj = item(vec![
        (tags::SOP_CLASS_UID, VR::UI, s(uids::SEGMENTATION_STORAGE)),
        (
            tags::SOP_INSTANCE_UID,
            VR::UI,
            s(&format!("{}.900", p.series_uid)),
        ),
        (tags::STUDY_INSTANCE_UID, VR::UI, s(&p.study_uid)),
        (
            tags::FRAME_OF_REFERENCE_UID,
            VR::UI,
            s(&p.frame_of_reference),
        ),
        (
            tags::SERIES_INSTANCE_UID,
            VR::UI,
            s(&format!("{}.9", p.series_uid)),
        ),
        (tags::PATIENT_ID, VR::LO, s("PHANTOM-001")),
        (tags::MODALITY, VR::CS, s("SEG")),
        (tags::SERIES_DESCRIPTION, VR::LO, s("Phantom mask")),
        (tags::SEGMENTATION_TYPE, VR::CS, s("BINARY")),
        (tags::SAMPLES_PER_PIXEL, VR::US, us(1)),
        (tags::ROWS, VR::US, us(p.size as u16)),
        (tags::COLUMNS, VR::US, us(p.size as u16)),
        (tags::NUMBER_OF_FRAMES, VR::IS, s(&count.to_string())),
        (tags::BITS_ALLOCATED, VR::US, us(1)),
        (
            tags::PIXEL_DATA,
            VR::OB,
            PrimitiveValue::from(
                bits.chunks(8)
                    .map(|c| {
                        c.iter()
                            .enumerate()
                            .fold(0u8, |b, (i, on)| b | u8::from(*on) << i)
                    })
                    .collect::<Vec<u8>>(),
            ),
        ),
    ]);
    obj.put(seq(
        tags::REFERENCED_SERIES_SEQUENCE,
        vec![item(vec![(
            tags::SERIES_INSTANCE_UID,
            VR::UI,
            s(&p.series_uid),
        )])],
    ));
    obj.put(seq(
        tags::SEGMENT_SEQUENCE,
        vec![structure(1, names[0]), structure(2, names[1])],
    ));
    obj.put(seq(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]));
    obj.put(seq(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames));
    let meta = FileMetaTableBuilder::new().transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    obj.with_meta(meta)
        .map_err(|e| e.to_string())?
        .write_to_file(path)
        .map_err(|e| e.to_string())
}

/// 64-bit FNV-1a: a digest of pixel values two builds can compare.
pub fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}
