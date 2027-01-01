//! The PHI check on synthetic slides with planted, made-up PHI.

use std::path::Path;

use patina_phi::synth::{Page, Tag, aperio_description, ome_xml, write_tiff};
use patina_phi::{Report, Rules, Status, check};

fn dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("phi-test-")
        .tempdir()
        .unwrap()
}

fn kinds(r: &Report) -> Vec<(String, String)> {
    r.findings
        .iter()
        .map(|f| (f.location.clone(), f.kind.clone()))
        .collect()
}

fn has(r: &Report, loc_end: &str, kind: &str) -> bool {
    r.findings
        .iter()
        .any(|f| f.location.ends_with(loc_end) && f.kind == kind)
}

/// The report, as stored and sent, never holds a planted value.
fn assert_masked(r: &Report, planted: &[&str]) {
    let json = serde_json::to_string(r).unwrap();
    for p in planted {
        assert!(!json.contains(p), "report holds {p}: {json}");
    }
}

#[test]
fn aperio_fields_and_file_names_are_found_and_masked() {
    let d = dir();
    let path = d.path().join("Doe_Jane_S24-01234.svs");
    let desc = aperio_description(&[
        ("AppMag", "20"),
        ("MPP", "0.4990"),
        ("Filename", "S24-01234 A1"),
        ("Date", "03/05/24"),
        ("User", "jdoe"),
        ("Mystery Field", "abc"),
    ]);
    write_tiff(&path, &[Page::grey(16, 16, vec![Tag::Ascii(270, desc)])]).unwrap();
    let r = check(&path, &Rules::default_rules());
    assert_eq!(r.status, Status::Flagged);
    assert!(has(&r, "aperio/Filename", "identifier"), "{:?}", kinds(&r));
    assert!(has(&r, "aperio/Date", "date"));
    assert!(has(&r, "aperio/User", "person"));
    assert!(has(&r, "name", "accession"));
    assert!(has(&r, "aperio/Mystery Field", "unclassified"));
    assert!(
        !r.findings
            .iter()
            .any(|f| f.location.ends_with("aperio/MPP"))
    );
    assert_masked(&r, &["S24-01234", "jdoe", "Doe_Jane", "03/05/24"]);
}

#[test]
fn a_clean_ome_tiff_has_no_findings() {
    let d = dir();
    let path = d.path().join("tile-a.ome.tif");
    let xml = ome_xml("tile-a", 16, 16, "");
    write_tiff(
        &path,
        &[Page::grey(
            16,
            16,
            vec![
                Tag::Ascii(270, xml),
                Tag::Ascii(305, "patina-phi synth".into()),
            ],
        )],
    )
    .unwrap();
    let r = check(&path, &Rules::default_rules());
    assert_eq!(r.status, Status::NoFindings, "{:?}", kinds(&r));
    assert_eq!(r.format, "tiff");
    assert!(r.counts.items > 10);
    assert_eq!(r.file.size, std::fs::metadata(&path).unwrap().len());
}

#[test]
fn ome_people_dates_and_original_metadata_are_found() {
    let d = dir();
    let path = d.path().join("cycle-1.ome.tif");
    let extra = r#"<Experimenter ID="Experimenter:0" FirstName="Jane" LastName="Doe"/>
<StructuredAnnotations><XMLAnnotation ID="Annotation:0"><Value><OriginalMetadata><Key>Patient ID</Key><Value>MRN 0099123</Value></OriginalMetadata></Value></XMLAnnotation>
<XMLAnnotation ID="Annotation:1"><Value><OriginalMetadata><Key>Exposure time</Key><Value>120</Value></OriginalMetadata></Value></XMLAnnotation></StructuredAnnotations>"#;
    let xml = ome_xml("cycle 1", 16, 16, extra).replace(
        "<Pixels",
        "<AcquisitionDate>2024-03-05T10:00:00</AcquisitionDate><Pixels",
    );
    write_tiff(&path, &[Page::grey(16, 16, vec![Tag::Ascii(270, xml)])]).unwrap();
    let r = check(&path, &Rules::default_rules());
    assert!(
        has(&r, "OME/Experimenter@FirstName", "person"),
        "{:?}",
        kinds(&r)
    );
    assert!(has(&r, "OME/Image/AcquisitionDate", "date"));
    assert!(has(&r, "OriginalMetadata[Patient ID]", "original-metadata"));
    assert!(!r.findings.iter().any(|f| f.location.contains("Exposure")));
    assert_masked(&r, &["Jane", "0099123"]);
}

#[test]
fn private_tags_and_philips_xml_are_read() {
    let d = dir();
    let path = d.path().join("philips.tiff");
    let xml = r#"<?xml version="1.0" encoding="UTF-8" ?><DataObject ObjectType="DPUfsImport">
<Attribute Name="DICOM_PATIENT_NAME" Group="0x0010" Element="0x0010" PMSVR="IString">Doe^Jane</Attribute>
<Attribute Name="PIM_DP_UFS_BARCODE" Group="0x301D" Element="0x1002" PMSVR="IString">UzI0LTAxMjM0</Attribute>
<Attribute Name="DICOM_MANUFACTURER" Group="0x0008" Element="0x0070" PMSVR="IString">PHILIPS</Attribute>
</DataObject>"#;
    write_tiff(
        &path,
        &[Page::grey(
            16,
            16,
            vec![
                Tag::Ascii(270, xml.into()),
                // A private tag nobody knows, holding an accession number.
                Tag::Ascii(65000, "case S24-01234".into()),
                Tag::Ascii(315, "Dr Example".into()),
            ],
        )],
    )
    .unwrap();
    let r = check(&path, &Rules::default_rules());
    assert!(
        has(&r, "Attribute[DICOM_PATIENT_NAME]", "philips-field"),
        "{:?}",
        kinds(&r)
    );
    assert!(has(&r, "Attribute[PIM_DP_UFS_BARCODE]", "philips-field"));
    assert!(has(&r, "tag 65000", "accession"));
    assert!(has(&r, "tag 315", "person"));
    assert!(
        !r.findings
            .iter()
            .any(|f| f.location.contains("MANUFACTURER"))
    );
    assert_masked(&r, &["Doe^Jane", "S24-01234", "Dr Example"]);
}

#[test]
fn dicom_attributes_and_label_instances_are_found() {
    use dicom_core::{DataElement, PrimitiveValue, VR};
    use dicom_dictionary_std::{tags, uids};
    use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

    let d = dir();
    let folder = d.path().join("case");
    std::fs::create_dir(&folder).unwrap();
    for (i, kind) in [
        "ORIGINAL\\PRIMARY\\VOLUME\\NONE",
        "ORIGINAL\\PRIMARY\\LABEL\\NONE",
    ]
    .iter()
    .enumerate()
    {
        let mut o = InMemDicomObject::new_empty();
        o.put_str(
            tags::SOP_CLASS_UID,
            VR::UI,
            uids::VL_WHOLE_SLIDE_MICROSCOPY_IMAGE_STORAGE,
        );
        o.put_str(tags::SOP_INSTANCE_UID, VR::UI, format!("2.25.1234567{i}"));
        o.put_str(tags::PATIENT_NAME, VR::PN, "Doe^Jane");
        o.put_str(tags::PATIENT_ID, VR::LO, "0099123");
        o.put_str(tags::ACCESSION_NUMBER, VR::SH, "S24-01234");
        o.put_str(tags::STUDY_DATE, VR::DA, "20240305");
        o.put_str(tags::MODALITY, VR::CS, "SM");
        o.put_str(tags::CONTAINER_IDENTIFIER, VR::LO, "S24-01234 A1");
        o.put_str(tags::IMAGE_TYPE, VR::CS, *kind);
        o.put(DataElement::new(
            tags::ROWS,
            VR::US,
            PrimitiveValue::from(16_u16),
        ));
        let f = o
            .with_meta(FileMetaTableBuilder::new().transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN))
            .unwrap();
        f.write_to_file(folder.join(format!("{i}.dcm"))).unwrap();
    }
    let r = check(&folder, &Rules::default_rules());
    assert_eq!(r.format, "dicom");
    assert!(has(&r, "(0010,0010)", "patient"), "{:?}", kinds(&r));
    assert!(has(&r, "(0010,0020)", "patient"));
    assert!(has(&r, "(0008,0050)", "identifier"));
    assert!(has(&r, "(0008,0020)", "date"));
    assert!(has(&r, "(0040,0512)", "specimen"));
    assert!(has(&r, "image/label", "label-image"));
    assert!(
        !r.findings
            .iter()
            .any(|f| f.location.ends_with("(0008,0060)"))
    );
    // Both instances hold the same patient name: one finding, two places.
    let name = r
        .findings
        .iter()
        .find(|f| f.location.ends_with("(0010,0010)"))
        .unwrap();
    assert_eq!(name.repeats, 2);
    assert_masked(&r, &["Doe^Jane", "0099123", "S24-01234"]);
}

/// N5: a DICOM pyramid of several instances, each with its own UIDs and
/// times, gave one high finding per UID per file. Each field is now one
/// finding however many files hold it, and UIDs are low.
#[test]
fn dicom_uids_and_times_count_once_per_field() {
    use dicom_core::VR;
    use dicom_dictionary_std::{tags, uids};
    use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

    let d = dir();
    let folder = d.path().join("pyramid");
    std::fs::create_dir(&folder).unwrap();
    let files = 6;
    for i in 0..files {
        let mut o = InMemDicomObject::new_empty();
        o.put_str(
            tags::SOP_CLASS_UID,
            VR::UI,
            uids::VL_WHOLE_SLIDE_MICROSCOPY_IMAGE_STORAGE,
        );
        o.put_str(
            tags::SOP_INSTANCE_UID,
            VR::UI,
            format!("1.2.276.0.7230010.3.1.4.{i}11"),
        );
        o.put_str(
            tags::STUDY_INSTANCE_UID,
            VR::UI,
            "1.2.276.0.7230010.3.1.2.8",
        );
        o.put_str(
            tags::SERIES_INSTANCE_UID,
            VR::UI,
            "1.2.276.0.7230010.3.1.3.9",
        );
        o.put_str(
            tags::FRAME_OF_REFERENCE_UID,
            VR::UI,
            "1.2.276.0.7230010.3.1.5.7",
        );
        o.put_str(
            tags::DIMENSION_ORGANIZATION_UID,
            VR::UI,
            format!("1.2.276.0.7230010.3.1.6.{i}"),
        );
        o.put_str(
            tags::ACQUISITION_DATE_TIME,
            VR::DT,
            format!("2019052114{i}000"),
        );
        o.put_str(tags::CONTENT_TIME, VR::TM, format!("14{i}000"));
        o.put_str(tags::STUDY_DATE, VR::DA, "20190521");
        o.put_str(tags::MODALITY, VR::CS, "SM");
        o.put_str(tags::IMAGE_TYPE, VR::CS, "ORIGINAL\\PRIMARY\\VOLUME\\NONE");
        let f = o
            .with_meta(
                FileMetaTableBuilder::new()
                    .transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN)
                    .media_storage_sop_instance_uid(format!("1.2.276.0.7230010.3.1.4.{i}11")),
            )
            .unwrap();
        f.write_to_file(folder.join(format!("{i}.dcm"))).unwrap();
    }
    let r = check(&folder, &Rules::default_rules());
    assert_eq!(r.format, "dicom");
    // One finding per field, each counting every file.
    let instance = r
        .findings
        .iter()
        .find(|f| f.location.ends_with("(0008,0018)"))
        .unwrap_or_else(|| panic!("{:?}", kinds(&r)));
    assert_eq!(instance.kind, "uid");
    assert_eq!(instance.severity, patina_phi::Severity::Low);
    assert_eq!(instance.repeats, files);
    let acquired = r
        .findings
        .iter()
        .find(|f| f.location.ends_with("(0008,002A)"))
        .unwrap();
    assert_eq!((acquired.kind.as_str(), acquired.repeats), ("date", files));
    let mut fields: Vec<&str> = r
        .findings
        .iter()
        .map(|f| f.location.rsplit('/').next().unwrap())
        .collect();
    fields.sort_unstable();
    let n = fields.len();
    fields.dedup();
    assert_eq!(n, fields.len(), "one finding per field: {:?}", kinds(&r));
    // Before: 6 files x 7 fields = 42 high findings. Now only the three
    // dates are high, once each.
    assert_eq!(r.high(), 3, "{:?}", kinds(&r));
    assert!(r.findings.len() <= 10, "{:?}", kinds(&r));
}

/// #605: the check stopped at 500 files without saying so, and which ones
/// it read was up to the disk.
#[test]
fn every_file_of_a_large_dicom_series_is_read() {
    use dicom_core::VR;
    use dicom_dictionary_std::{tags, uids};
    use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

    let d = dir();
    let folder = d.path().join("series");
    std::fs::create_dir(&folder).unwrap();
    let files = 1200;
    for i in 0..files {
        let mut o = InMemDicomObject::new_empty();
        o.put_str(tags::SOP_CLASS_UID, VR::UI, uids::CT_IMAGE_STORAGE);
        o.put_str(tags::SOP_INSTANCE_UID, VR::UI, format!("2.25.{i}"));
        o.put_str(tags::MODALITY, VR::CS, "CT");
        if i == files - 1 {
            o.put_str(tags::PATIENT_NAME, VR::PN, "Doe^Jane");
        }
        let f = o
            .with_meta(FileMetaTableBuilder::new().transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN))
            .unwrap();
        f.write_to_file(folder.join(format!("{i:04}.dcm"))).unwrap();
    }
    let r = check(&folder, &Rules::default_rules());
    assert_eq!(r.status, patina_phi::Status::Flagged);
    assert!(has(&r, "(0010,0010)", "patient"), "{:?}", kinds(&r));
    let uid = r
        .findings
        .iter()
        .find(|f| f.location.ends_with("(0008,0018)"))
        .unwrap();
    assert_eq!(uid.repeats, files);
}

#[test]
fn mrxs_slidedat_is_read() {
    let d = dir();
    let mrxs = d.path().join("slide.mrxs");
    std::fs::write(&mrxs, b"").unwrap();
    let data = d.path().join("slide");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(
        data.join("Slidedat.ini"),
        "[GENERAL]\nSLIDE_VERSION = 01.02\nSLIDE_ID = S24-01234\nSLIDE_CREATIONDATETIME = 20240305103000\nOBJECTIVE_MAGNIFICATION = 20\n[HIERARCHICAL]\nHIER_COUNT = 4\n",
    )
    .unwrap();
    let r = check(&mrxs, &Rules::default_rules());
    assert_eq!(r.format, "mrxs");
    assert!(
        has(&r, "[GENERAL]/SLIDE_ID", "mrxs-field"),
        "{:?}",
        kinds(&r)
    );
    assert!(has(&r, "[GENERAL]/SLIDE_CREATIONDATETIME", "mrxs-field"));
    assert!(!r.findings.iter().any(|f| f.location.contains("HIER_COUNT")));
}

#[test]
fn zarr_names_are_checked() {
    let d = dir();
    let z = d.path().join("cycif.zarr");
    std::fs::create_dir(&z).unwrap();
    let attrs = serde_json::json!({
        "multiscales": [{"version": "0.4", "axes": [{"name": "c"}, {"name": "y"}, {"name": "x"}], "datasets": [{"path": "0"}]}],
        "omero": {"name": "S24-01234 cycle 1", "channels": [{"label": "DAPI", "color": "0000FF", "window": {"start": 0, "end": 1000}}]}
    });
    std::fs::write(z.join(".zattrs"), attrs.to_string()).unwrap();
    let r = check(&z, &Rules::default_rules());
    assert_eq!(r.format, "zarr");
    assert_eq!(
        kinds(&r),
        [("zarr/.zattrs/omero/name".to_owned(), "accession".to_owned())]
    );
}

#[test]
fn site_patterns_and_rules_apply() {
    let d = dir();
    let path = d.path().join("block QX12345.tif");
    write_tiff(
        &path,
        &[Page::grey(8, 8, vec![Tag::Ascii(285, "page".into())])],
    )
    .unwrap();
    let plain = check(&path, &Rules::default_rules());
    assert_eq!(plain.status, Status::NoFindings, "{:?}", kinds(&plain));
    let site = Rules::with_site(
        "version = \"site-1\"\n[[pattern]]\nname = \"block\"\nregex = 'QX\\d{5}'\n",
    )
    .unwrap();
    let r = check(&path, &site);
    assert!(has(&r, "name", "site:block"), "{:?}", kinds(&r));
    assert!(r.rules_version.ends_with("+site:site-1"));
}

#[test]
fn unreadable_files_are_never_clean() {
    let d = dir();
    let path = d.path().join("broken.svs");
    std::fs::write(&path, b"II*\0garbage").unwrap();
    let r = check(&path, &Rules::default_rules());
    assert_eq!(r.status, Status::Flagged);
    assert!(has(&r, "error/scan", "unreadable"), "{:?}", kinds(&r));
    let other = d.path().join("notes.txt");
    std::fs::write(&other, b"hello").unwrap();
    assert_eq!(
        check(&other, &Rules::default_rules()).status,
        Status::Flagged
    );
    assert!(Path::new(&other).exists());
}

/// A text reader that finds nothing: the image was looked at and is blank.
struct Blank;
impl patina_phi::images::TextReader for Blank {
    fn engine(&self) -> String {
        "blank".into()
    }
    fn read(&self, _: &[u8], _: u32, _: u32) -> Result<Vec<patina_phi::images::Found>, String> {
        Ok(Vec::new())
    }
}

/// A bioformats2raw OME-Zarr as a de-identification pipeline might leave
/// it: a 2-channel slide in `0/`, and a blank label and a thumbnail it
/// forgot to drop in `1/` and `2/`.
fn converted_zarr(root: &Path) {
    use serde_json::json;
    let write = |p: &Path, b: &[u8]| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    };
    let image = |dir: &Path, c: u64, h: u64, w: u64, labels: &[&str]| {
        let attrs = json!({
            "multiscales": [{"version": "0.4",
                "axes": [{"name": "c", "type": "channel"}, {"name": "y", "type": "space"}, {"name": "x", "type": "space"}],
                "datasets": [{"path": "0"}]}],
            "omero": {"channels": labels.iter().map(|l| json!({"label": l})).collect::<Vec<_>>()}
        });
        write(&dir.join(".zattrs"), attrs.to_string().as_bytes());
        write(&dir.join(".zgroup"), br#"{"zarr_format": 2}"#);
        let arr = json!({"zarr_format": 2, "shape": [c, h, w], "chunks": [c, h, w],
            "dtype": "|u1", "compressor": null, "fill_value": 0, "order": "C",
            "filters": null, "dimension_separator": "/"});
        write(&dir.join("0/.zarray"), arr.to_string().as_bytes());
        write(&dir.join("0/0/0/0"), &vec![200u8; (c * h * w) as usize]);
    };
    write(&root.join(".zgroup"), br#"{"zarr_format": 2}"#);
    write(&root.join(".zattrs"), br#"{"bioformats2raw.layout": 3}"#);
    write(
        &root.join("OME/METADATA.ome.xml"),
        br#"<?xml version="1.0"?><OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0" Name="slide"><Pixels ID="Pixels:0" DimensionOrder="XYCZT" Type="uint8" SizeX="16" SizeY="16" SizeC="2" SizeZ="1" SizeT="1"><Channel ID="Channel:0:0" Name="DAPI"/><Channel ID="Channel:0:1" Name="CD8"/></Pixels></Image><Image ID="Image:1" Name="label image"><Pixels ID="Pixels:1" DimensionOrder="XYCZT" Type="uint8" SizeX="12" SizeY="8" SizeC="3" SizeZ="1" SizeT="1"/></Image><Image ID="Image:2" Name="thumbnail"><Pixels ID="Pixels:2" DimensionOrder="XYCZT" Type="uint8" SizeX="4" SizeY="4" SizeC="3" SizeZ="1" SizeT="1"/></Image></OME>"#,
    );
    image(&root.join("0"), 2, 16, 16, &["DAPI", "CD8"]);
    image(&root.join("1"), 3, 8, 12, &["", "", ""]);
    image(&root.join("2"), 3, 4, 4, &["", "", ""]);
}

#[test]
fn converted_zarr_labels_pass_by_default_and_fail_a_submission_check() {
    let d = dir();
    let z = d.path().join("case-001-mif.ome.zarr");
    converted_zarr(&z);
    let reader = Blank;
    let run = |rules: &Rules| {
        patina_phi::check_with(
            &z,
            &patina_phi::Options {
                rules,
                reader: Some(&reader),
                overview: true,
            },
        )
    };
    // Default rules: a label read for nothing and a thumbnail pass, and
    // the series groups' own metadata is read without findings.
    let plain = run(&Rules::default_rules());
    assert_eq!(plain.format, "zarr");
    assert_eq!(plain.status, Status::NoFindings, "{:?}", kinds(&plain));
    // Submission rules: both are left-overs the pipeline should have dropped.
    let sub = Rules::load("submission").unwrap();
    let r = run(&sub);
    assert_eq!(r.status, Status::Flagged);
    assert!(
        has(&r, "image/label/present", "label-image"),
        "{:?}",
        kinds(&r)
    );
    assert!(
        has(&r, "image/thumbnail", "thumbnail-image"),
        "{:?}",
        kinds(&r)
    );
    assert!(r.rules_version.ends_with("+site:submission-2026-12-18.1"));
    // The brightfield ink pass is not for a fluorescence slide.
    assert!(!r.engines.contains_key("ink"), "{:?}", r.engines);
}

#[test]
fn a_stripped_zarr_passes_the_submission_check() {
    let d = dir();
    let z = d.path().join("case-001-mif.ome.zarr");
    converted_zarr(&z);
    std::fs::remove_dir_all(z.join("1")).unwrap();
    std::fs::remove_dir_all(z.join("2")).unwrap();
    let r = check(&z, &Rules::load("submission").unwrap());
    assert_eq!(r.status, Status::NoFindings, "{:?}", kinds(&r));
}

#[test]
fn rules_load_by_name_or_file() {
    assert_eq!(
        Rules::load("").unwrap().version,
        Rules::default_rules().version
    );
    assert_eq!(
        Rules::load("default").unwrap().version,
        Rules::default_rules().version
    );
    let d = dir();
    let f = d.path().join("site.toml");
    std::fs::write(&f, "version = \"s1\"\n").unwrap();
    assert!(
        Rules::load(f.to_str().unwrap())
            .unwrap()
            .version
            .ends_with("+site:s1")
    );
    assert!(Rules::load("/no/such/rules.toml").is_err());
}

#[test]
fn a_changed_file_is_noticed_since_its_check() {
    let d = dir();
    let path = d.path().join("s.tif");
    write_tiff(
        &path,
        &[Page::grey(64, 64, vec![Tag::Ascii(285, "a".into())])],
    )
    .unwrap();
    let r = check(&path, &Rules::default_rules());
    let stored = serde_json::to_value(&r).unwrap();
    assert!(r.file.tail_sha256.is_some());
    assert_eq!(patina_phi::file_changed(&path, &stored), None);
    // Same size, a different last byte: the tail says so.
    let mut bytes = std::fs::read(&path).unwrap();
    let n = bytes.len();
    bytes[n - 1] ^= 0xff;
    std::fs::write(&path, &bytes).unwrap();
    assert!(patina_phi::file_changed(&path, &stored).is_some());
    // A report with no fingerprint is never "changed".
    let mut old = stored.clone();
    old.as_object_mut().unwrap().remove("file");
    assert_eq!(patina_phi::file_changed(&path, &old), None);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        patina_phi::file_changed(&path, &stored).as_deref(),
        Some("the file is gone")
    );

    // A Zarr whose metadata changed with the same sizes.
    let z = d.path().join("z.ome.zarr");
    converted_zarr(&z);
    let stored = serde_json::to_value(check(&z, &Rules::default_rules())).unwrap();
    assert_eq!(patina_phi::file_changed(&z, &stored), None);
    let attrs = z.join(".zattrs");
    let t = std::fs::read_to_string(&attrs).unwrap().replace("3}", "4}");
    std::fs::write(&attrs, t).unwrap();
    assert_eq!(
        patina_phi::file_changed(&z, &stored).as_deref(),
        Some("its metadata changed")
    );
}

#[test]
fn writing_across_the_channels_of_a_multiplex_slide_is_found() {
    // 16 x 10 mm at 20 um a pixel, glass round the tissue; "HHHH" in
    // marker over it.
    let (w, h) = (800usize, 512usize);
    let make = |inked: bool| -> Vec<u8> {
        let mut px = vec![40u8; w * h];
        for y in 60..450 {
            for x in 60..740 {
                px[y * w + x] = 120 + ((x * 7 + y * 13) % 40) as u8;
            }
        }
        if inked {
            for n in 0..4 {
                let x0 = 120 + n * 130;
                for y in 180..330 {
                    for x in x0..x0 + 90 {
                        let upright = x < x0 + 20 || x >= x0 + 70;
                        if upright || (245..265).contains(&y) {
                            px[y * w + x] /= 6;
                        }
                    }
                }
            }
        }
        px
    };
    let d = dir();
    let rules = Rules::default_rules();
    let run = |name: &str, inked: [bool; 4]| {
        let path = d.path().join(name);
        let channels: Vec<(&str, Vec<u8>)> = ["DAPI", "CD8", "PanCK", "Blank"]
            .into_iter()
            .zip(inked)
            .map(|(n, i)| (n, make(i)))
            .collect();
        patina_phi::synth::multiplex_ome_tiff(&path, w as u32, h as u32, &channels, 20.0).unwrap();
        patina_phi::check_with(
            &path,
            &patina_phi::Options {
                rules: &rules,
                reader: None,
                overview: true,
            },
        )
    };
    let r = run("inked.ome.tif", [true; 4]);
    assert!(
        has(&r, "image/overview/writing[0]", "possible-writing"),
        "{:?}",
        kinds(&r)
    );
    let b = &r.regions[0];
    assert_eq!(b.image, "slide");
    assert!(b.bbox[0] < 140.0 && b.bbox[2] > 580.0, "{:?}", b.bbox);
    assert!(r.engines.contains_key("multiplex-ink"), "{:?}", r.engines);
    // The same shape in one channel is a stain; none is a clean slide.
    for (name, inked) in [
        ("stain.ome.tif", [false, true, false, false]),
        ("clean.ome.tif", [false; 4]),
    ] {
        let r = run(name, inked);
        assert_eq!(r.status, Status::NoFindings, "{:?}", kinds(&r));
        assert!(r.engines.contains_key("multiplex-ink"));
    }
}

/// Issue 1085: eosin along the splits of a nerve, with the glass showing
/// through, is not a worn line of red pen. No slide here has pen on it. The
/// muscle is still taken for pen, and a guided demo shows how to dismiss it.
#[test]
fn eosin_beside_glass_is_not_pen() {
    let rules = Rules::default_rules();
    let slides = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../guides/slides");
    let pens = |name: &str| {
        let r = patina_phi::check_with(
            &slides.join(name),
            &patina_phi::Options {
                rules: &rules,
                reader: None,
                overview: true,
            },
        );
        kinds(&r).iter().filter(|k| k.1 == "pen-mark").count()
    };
    assert_eq!(pens("demo-slide-3.svs"), 0);
    assert_eq!(pens("demo-slide-4.svs"), 1);
}
