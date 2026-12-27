//! Writing outlines made here as a DICOM Segmentation other viewers read.
//!
//! The file is a label map (DICOM PS3.3 A.51, Supplement 243): one frame for
//! each slice, each pixel holding the number of its structure. A mask with a
//! frame for each structure on each slice, the older kind, takes hundreds of
//! megabytes for a hundred structures; this one is also deflated.

use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::FileMetaTableBuilder;

use crate::seg::{Obj, facing, pixel_size, places};
use crate::{Error, Result, Series, open_bytes};

/// A SNOMED CT concept: its code and what it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Concept(pub &'static str, pub &'static str);

/// A structure of a new label map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Label {
    /// What its pixels hold, above 0.
    pub number: u8,
    pub name: &'static str,
    /// Such as an anatomical structure, or an altered one.
    pub category: Concept,
    pub kind: Concept,
    /// Left or right.
    pub side: Option<Concept>,
    /// The organ it lies in; `side` is then the organ's.
    pub lies_in: Option<Concept>,
}

/// What a new label map says of itself.
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    /// Name of its series.
    pub description: &'a str,
    /// The model that drew it, and its version.
    pub model: &'a str,
    pub model_version: &'a str,
    /// The version of Patina.
    pub version: &'a str,
    /// When it was made, as `YYYYMMDD` and `HHMMSS`.
    pub date: &'a str,
    pub time: &'a str,
    /// Series and SOP Instance UIDs, never used before.
    pub series_uid: &'a str,
    pub instance_uid: &'a str,
}

/// A label map drawn by a program on `series`, as the bytes of its file.
///
/// `slice` is the file of any slice of the series: the patient and the study
/// are taken from it. `pixels` gives a slice's numbers, row by row, or None
/// for a slice with no structure, which gets no frame.
pub fn label_map<'p>(
    series: &Series,
    slice: &[u8],
    about: &About,
    labels: &[Label],
    pixels: impl Fn(usize) -> Option<&'p [u8]>,
) -> Result<Vec<u8>> {
    let bad = |why: String| Error::Unsupported(format!("the outlines can't be saved: {why}"));
    let from = open_bytes(slice, true).map_err(bad)?;
    let class = from.meta().media_storage_sop_class_uid();
    let class = class.trim_end_matches('\0').to_owned();
    let [row_mm, col_mm] = pixel_size(series)?;
    let places = places(series)?;
    let orientation = facing(series)?;
    let area = series.rows as usize * series.cols as usize;

    let mut frames = Vec::new();
    let mut instances = Vec::new();
    let mut bytes = Vec::new();
    for (k, s) in series.slices.iter().enumerate() {
        let Some(p) = pixels(k) else { continue };
        if p.len() != area {
            return Err(bad(format!("slice {k} has {} pixels", p.len())));
        }
        bytes.extend_from_slice(p);
        let instance = item([
            text(tags::REFERENCED_SOP_CLASS_UID, VR::UI, &class),
            text(
                tags::REFERENCED_SOP_INSTANCE_UID,
                VR::UI,
                &s.sop_instance_uid,
            ),
        ]);
        let mut source = instance.clone();
        source.put(text(tags::SPATIAL_LOCATIONS_PRESERVED, VR::CS, "YES"));
        source.put(seq(
            tags::PURPOSE_OF_REFERENCE_CODE_SEQUENCE,
            [code(
                "DCM",
                Concept("121322", "Source image for image processing operation"),
            )],
        ));
        instances.push(instance);
        frames.push(item([
            seq(
                tags::FRAME_CONTENT_SEQUENCE,
                [item([DataElement::new(
                    tags::DIMENSION_INDEX_VALUES,
                    VR::UL,
                    PrimitiveValue::from(frames.len() as u32 + 1),
                )])],
            ),
            seq(
                tags::PLANE_POSITION_SEQUENCE,
                [item([decimals(tags::IMAGE_POSITION_PATIENT, &places[k].0)])],
            ),
            seq(
                tags::DERIVATION_IMAGE_SEQUENCE,
                [item([
                    seq(
                        tags::DERIVATION_CODE_SEQUENCE,
                        [code("DCM", Concept("113076", "Segmentation"))],
                    ),
                    seq(tags::SOURCE_IMAGE_SEQUENCE, [source]),
                ])],
            ),
        ]));
    }
    if frames.is_empty() {
        return Err(bad("no structure was found".into()));
    }
    let count = frames.len();
    if bytes.len() % 2 == 1 {
        bytes.push(0);
    }

    let mut o = Obj::new_empty();
    // The patient and the study, as the scan has them.
    for tag in [
        tags::SPECIFIC_CHARACTER_SET,
        tags::PATIENT_NAME,
        tags::PATIENT_ID,
        tags::ISSUER_OF_PATIENT_ID,
        tags::PATIENT_BIRTH_DATE,
        tags::PATIENT_SEX,
        tags::PATIENT_AGE,
        tags::PATIENT_IDENTITY_REMOVED,
        tags::DEIDENTIFICATION_METHOD,
        tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE,
        tags::STUDY_INSTANCE_UID,
        tags::STUDY_ID,
        tags::STUDY_DATE,
        tags::STUDY_TIME,
        tags::STUDY_DESCRIPTION,
        tags::ACCESSION_NUMBER,
        tags::REFERRING_PHYSICIAN_NAME,
        tags::FRAME_OF_REFERENCE_UID,
        tags::POSITION_REFERENCE_INDICATOR,
        tags::BODY_PART_EXAMINED,
    ] {
        if let Some(e) = from.get(tag) {
            o.put(e.clone());
        }
    }
    // Those a file must have, if only empty.
    for (tag, vr) in [
        (tags::PATIENT_NAME, VR::PN),
        (tags::PATIENT_ID, VR::LO),
        (tags::PATIENT_BIRTH_DATE, VR::DA),
        (tags::PATIENT_SEX, VR::CS),
        (tags::STUDY_ID, VR::SH),
        (tags::STUDY_DATE, VR::DA),
        (tags::STUDY_TIME, VR::TM),
        (tags::ACCESSION_NUMBER, VR::SH),
        (tags::REFERRING_PHYSICIAN_NAME, VR::PN),
        (tags::POSITION_REFERENCE_INDICATOR, VR::LO),
        (tags::CONTENT_CREATOR_NAME, VR::PN),
    ] {
        if o.get(tag).is_none() {
            o.put(DataElement::empty(tag, vr));
        }
    }
    let sop = uids::LABEL_MAP_SEGMENTATION_STORAGE;
    for (tag, vr, value) in [
        (tags::SOP_CLASS_UID, VR::UI, sop),
        (tags::SOP_INSTANCE_UID, VR::UI, about.instance_uid),
        (tags::SERIES_INSTANCE_UID, VR::UI, about.series_uid),
        (tags::MODALITY, VR::CS, "SEG"),
        (tags::SERIES_DESCRIPTION, VR::LO, about.description),
        (tags::SERIES_NUMBER, VR::IS, "900"),
        (tags::INSTANCE_NUMBER, VR::IS, "1"),
        (tags::SERIES_DATE, VR::DA, about.date),
        (tags::SERIES_TIME, VR::TM, about.time),
        (tags::CONTENT_DATE, VR::DA, about.date),
        (tags::CONTENT_TIME, VR::TM, about.time),
        (tags::CONTENT_LABEL, VR::CS, "ANATOMY"),
        (tags::CONTENT_DESCRIPTION, VR::LO, about.description),
        (tags::MANUFACTURER, VR::LO, "Patina"),
        (tags::MANUFACTURER_MODEL_NAME, VR::LO, "Patina"),
        (tags::DEVICE_SERIAL_NUMBER, VR::LO, "0"),
        (tags::SOFTWARE_VERSIONS, VR::LO, about.version),
        (tags::IMAGE_TYPE, VR::CS, "DERIVED\\PRIMARY"),
        (tags::SEGMENTATION_TYPE, VR::CS, "LABELMAP"),
        (tags::SEGMENTS_OVERLAP, VR::CS, "NO"),
        (tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2"),
        (tags::LOSSY_IMAGE_COMPRESSION, VR::CS, "00"),
        (tags::NUMBER_OF_FRAMES, VR::IS, &count.to_string()),
    ] {
        o.put(text(tag, vr, value));
    }
    for (tag, value) in [
        (tags::ROWS, series.rows as u16),
        (tags::COLUMNS, series.cols as u16),
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::BITS_ALLOCATED, 8),
        (tags::BITS_STORED, 8),
        (tags::HIGH_BIT, 7),
        (tags::PIXEL_REPRESENTATION, 0),
        // What a pixel in no structure holds.
        (tags::PIXEL_PADDING_VALUE, 0),
    ] {
        o.put(short(tag, value));
    }
    let organization = text(
        tags::DIMENSION_ORGANIZATION_UID,
        VR::UI,
        &format!("{}.1", about.instance_uid),
    );
    o.put(seq(
        tags::DIMENSION_ORGANIZATION_SEQUENCE,
        [item([organization.clone()])],
    ));
    let pointer =
        |tag, to: Tag| DataElement::new(tag, VR::AT, PrimitiveValue::Tags(vec![to].into()));
    o.put(seq(
        tags::DIMENSION_INDEX_SEQUENCE,
        [item([
            organization,
            pointer(tags::DIMENSION_INDEX_POINTER, tags::IMAGE_POSITION_PATIENT),
            pointer(
                tags::FUNCTIONAL_GROUP_POINTER,
                tags::PLANE_POSITION_SEQUENCE,
            ),
        ])],
    ));
    o.put(seq(
        tags::REFERENCED_SERIES_SEQUENCE,
        [item([
            text(
                tags::SERIES_INSTANCE_UID,
                VR::UI,
                &series.series_instance_uid,
            ),
            seq(tags::REFERENCED_INSTANCE_SEQUENCE, instances),
        ])],
    ));
    o.put(seq(
        tags::SEGMENT_SEQUENCE,
        std::iter::once(background()).chain(labels.iter().map(|l| segment(l, about))),
    ));
    let mut measures = vec![decimals(tags::PIXEL_SPACING, &[row_mm, col_mm])];
    if let Some(mm) = series.slice_thickness.or(series.slice_spacing) {
        measures.push(decimals(tags::SLICE_THICKNESS, &[mm]));
    }
    if let Some(mm) = series.slice_spacing {
        measures.push(decimals(tags::SPACING_BETWEEN_SLICES, &[mm]));
    }
    o.put(seq(
        tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
        [item([
            seq(
                tags::PLANE_ORIENTATION_SEQUENCE,
                [item([decimals(
                    tags::IMAGE_ORIENTATION_PATIENT,
                    &orientation,
                )])],
            ),
            seq(tags::PIXEL_MEASURES_SEQUENCE, [item(measures)]),
        ])],
    ));
    o.put(seq(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames));
    o.put(DataElement::new(
        tags::PIXEL_DATA,
        VR::OB,
        PrimitiveValue::from(bytes),
    ));
    let meta =
        FileMetaTableBuilder::new().transfer_syntax(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN);
    let mut out = Vec::new();
    o.with_meta(meta)
        .map_err(|e| bad(e.to_string()))?
        .write_all(&mut out)
        .map_err(|e| bad(e.to_string()))?;
    Ok(out)
}

/// What a pixel in no structure is: number 0, as highdicom describes it.
fn background() -> Obj {
    let of = || code("DCM", Concept("125040", "Background"));
    item([
        short(tags::SEGMENT_NUMBER, 0),
        text(tags::SEGMENT_LABEL, VR::LO, "Background"),
        text(tags::SEGMENT_ALGORITHM_TYPE, VR::CS, "AUTOMATIC"),
        text(tags::SEGMENT_ALGORITHM_NAME, VR::LO, "Patina"),
        seq(tags::SEGMENTED_PROPERTY_CATEGORY_CODE_SEQUENCE, [of()]),
        seq(tags::SEGMENTED_PROPERTY_TYPE_CODE_SEQUENCE, [of()]),
    ])
}

fn segment(l: &Label, about: &About) -> Obj {
    let mut kind = code("SCT", l.kind);
    let mut organ = l.lies_in.map(|c| code("SCT", c));
    if let Some(side) = l.side {
        let side = |tag| seq(tag, [code("SCT", side)]);
        match &mut organ {
            Some(o) => o.put(side(tags::ANATOMIC_REGION_MODIFIER_SEQUENCE)),
            None => kind.put(side(tags::SEGMENTED_PROPERTY_TYPE_MODIFIER_CODE_SEQUENCE)),
        };
    }
    let mut o = item([
        short(tags::SEGMENT_NUMBER, l.number.into()),
        text(tags::SEGMENT_LABEL, VR::LO, l.name),
        text(tags::SEGMENT_ALGORITHM_TYPE, VR::CS, "AUTOMATIC"),
        text(tags::SEGMENT_ALGORITHM_NAME, VR::LO, about.model),
        seq(
            tags::SEGMENTATION_ALGORITHM_IDENTIFICATION_SEQUENCE,
            [item([
                seq(
                    tags::ALGORITHM_FAMILY_CODE_SEQUENCE,
                    [code("DCM", Concept("123110", "Artificial Intelligence"))],
                ),
                text(tags::ALGORITHM_NAME, VR::LO, about.model),
                text(tags::ALGORITHM_VERSION, VR::LO, about.model_version),
            ])],
        ),
        seq(
            tags::SEGMENTED_PROPERTY_CATEGORY_CODE_SEQUENCE,
            [code("SCT", l.category)],
        ),
        seq(tags::SEGMENTED_PROPERTY_TYPE_CODE_SEQUENCE, [kind]),
    ]);
    if let Some(organ) = organ {
        o.put(seq(tags::ANATOMIC_REGION_SEQUENCE, [organ]));
    }
    o
}

type Element = DataElement<Obj>;

fn item(all: impl IntoIterator<Item = Element>) -> Obj {
    Obj::from_element_iter(all)
}

fn seq(tag: Tag, items: impl IntoIterator<Item = Obj>) -> Element {
    let items: Vec<Obj> = items.into_iter().collect();
    DataElement::new(tag, VR::SQ, DataSetSequence::from(items))
}

fn text(tag: Tag, vr: VR, value: &str) -> Element {
    DataElement::new(tag, vr, PrimitiveValue::from(value))
}

fn short(tag: Tag, value: u16) -> Element {
    DataElement::new(tag, VR::US, PrimitiveValue::from(value))
}

fn code(scheme: &str, Concept(value, meaning): Concept) -> Obj {
    item([
        text(tags::CODE_VALUE, VR::SH, value),
        text(tags::CODING_SCHEME_DESIGNATOR, VR::SH, scheme),
        text(tags::CODE_MEANING, VR::LO, meaning),
    ])
}

/// Numbers as DICOM writes them: at most 16 characters each.
fn decimals(tag: Tag, values: &[f64]) -> Element {
    let one = |v: &f64| {
        (0..=14)
            .rev()
            .map(|places| format!("{v:.places$}"))
            .find(|s| s.len() <= 16)
            .unwrap_or_else(|| format!("{v:.8e}"))
    };
    let all: Vec<String> = values.iter().map(one).collect();
    text(tag, VR::DS, &all.join("\\"))
}
