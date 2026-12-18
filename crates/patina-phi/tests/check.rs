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
