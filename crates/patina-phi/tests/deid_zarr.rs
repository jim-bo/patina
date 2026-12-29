//! De-identified copies of OME-Zarr images, through a project.

use std::path::{Path, PathBuf};

use patina_core::project::ProjectStore;
use patina_core::review_sheet::CopyPlan;
use patina_core::{NewSlide, TileSource};
use patina_phi::rules::Rules;
use patina_phi::{deid, deid_zarr};
use patina_project::LocalStore;
use patina_slide::OmeZarrSlide;
use pollster::block_on;
use serde_json::{Value, json};

const SIZE: u64 = 200;
const CHUNK: u64 = 64;

fn put(p: PathBuf, bytes: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn put_json(p: PathBuf, v: &Value) {
    put(p, v.to_string().as_bytes());
}

/// A sample of the made-up image: never zero.
fn value(c: u64, x: u64, y: u64) -> u16 {
    (1 + c * 1000 + (x * 7 + y * 3) % 500) as u16
}

/// A 3-channel uint16 image with two levels, raw chunks, and a name, a
/// record number and a scan date wherever a converter might leave one.
/// With `series`, in a bioformats2raw layout with another image so named.
fn image(root: &Path, v3: bool, series: Option<&str>) {
    let group = |dir: PathBuf, attrs: Value| {
        if v3 {
            put_json(
                dir.join("zarr.json"),
                &json!({"zarr_format": 3, "node_type": "group", "attributes": {"ome": attrs}}),
            );
        } else {
            put_json(dir.join(".zgroup"), &json!({"zarr_format": 2}));
            put_json(dir.join(".zattrs"), &attrs);
        }
    };
    let multiscale = |dir: PathBuf, sizes: &[u64]| {
        for (i, &n) in sizes.iter().enumerate() {
            let f = sizes[0] / n;
            let d = dir.join(i.to_string());
            if v3 {
                put_json(
                    d.join("zarr.json"),
                    &json!({"zarr_format": 3, "node_type": "array", "shape": [3, n, n], "data_type": "uint16",
                        "chunk_grid": {"name": "regular", "configuration": {"chunk_shape": [1, CHUNK, CHUNK]}},
                        "chunk_key_encoding": {"name": "default", "configuration": {"separator": "/"}},
                        "fill_value": 0, "codecs": [{"name": "bytes", "configuration": {"endian": "little"}}],
                        "attributes": {"operator": "Jane Testperson"}}),
                );
            } else {
                put_json(
                    d.join(".zarray"),
                    &json!({"zarr_format": 2, "shape": [3, n, n], "chunks": [1, CHUNK, CHUNK], "dtype": "<u2",
                        "compressor": null, "fill_value": 0, "order": "C", "filters": null, "dimension_separator": "/"}),
                );
                put_json(d.join(".zattrs"), &json!({"operator": "Jane Testperson"}));
            }
            for c in 0..3 {
                for cy in 0..n.div_ceil(CHUNK) {
                    for cx in 0..n.div_ceil(CHUNK) {
                        let px: Vec<u8> = (0..CHUNK * CHUNK)
                            .flat_map(|k| {
                                let (x, y) = (cx * CHUNK + k % CHUNK, cy * CHUNK + k / CHUNK);
                                value(c, x * f, y * f).to_le_bytes()
                            })
                            .collect();
                        let key = format!("{c}/{cy}/{cx}");
                        put(d.join(if v3 { format!("c/{key}") } else { key }), &px);
                    }
                }
            }
        }
        group(
            dir,
            json!({
                "multiscales": [{
                    "name": "Jane Testperson",
                    "axes": [{"name": "c", "type": "channel"}, {"name": "y", "type": "space", "unit": "micrometer"},
                        {"name": "x", "type": "space", "unit": "micrometer"}],
                    "datasets": (0..sizes.len()).map(|i| {
                        let s = 0.5 * f64::from(1 << i);
                        json!({"path": i.to_string(), "coordinateTransformations": [{"type": "scale", "scale": [1.0, s, s]}]})
                    }).collect::<Vec<_>>(),
                    "metadata": {"file": "/data/MRN4455667.svs"}
                }],
                "omero": {"name": "MRN 4455667", "channels": [
                    {"label": "DAPI", "color": "0000FF"}, {"label": "CD8", "color": "00FF00"}, {"label": "CK", "color": "FF0000"}]}
            }),
        );
    };
    let Some(other) = series else {
        multiscale(root.to_owned(), &[SIZE, SIZE / 2]);
        return;
    };
    group(root.to_owned(), json!({"bioformats2raw.layout": 3}));
    multiscale(root.join("0"), &[SIZE, SIZE / 2]);
    multiscale(root.join("1"), &[CHUNK]);
    put(
        root.join("OME/METADATA.ome.xml"),
        format!(
            r#"<OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Experimenter ID="E:0" LastName="Testperson"/><Image ID="Image:0" Name="S24-01234"/><Image ID="Image:1" Name="{other}"/></OME>"#
        )
        .as_bytes(),
    );
    // Files no array names.
    put(root.join("notes.txt"), b"Jane Testperson");
    put(root.join("0/0/stray"), b"Jane Testperson");
}

fn files(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![root.to_owned()];
    while let Some(d) = stack.pop() {
        for f in std::fs::read_dir(d).unwrap().flatten() {
            let p = f.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

fn set_case(store: &LocalStore, project: &String, slide: &String, case: &str) {
    let pairs = [("Case".to_owned(), case.to_owned())];
    block_on(store.set_metadata(project, std::slice::from_ref(slide), "user", &pairs)).unwrap();
}

/// The three channels of a level-0 point, on both levels.
fn samples(root: &Path, nested: bool, v3: bool, x: u64, y: u64) -> Vec<u16> {
    let mut out = vec![];
    for level in 0..2 {
        let (x, y) = (x >> level, y >> level);
        for c in 0..3 {
            let p = root
                .join(if nested { "0" } else { "" })
                .join(level.to_string())
                .join(if v3 { "c" } else { "" })
                .join(format!("{c}/{}/{}", y / CHUNK, x / CHUNK));
            let i = ((y % CHUNK * CHUNK + x % CHUNK) * 2) as usize;
            // A chunk that is all zeros is not stored.
            out.push(std::fs::read(p).map_or(0, |b| u16::from_le_bytes([b[i], b[i + 1]])));
        }
    }
    out
}

#[test]
fn a_copy_is_ome_zarr_with_the_blackout_in_every_channel_and_level() {
    for (v3, series) in [
        (false, Some("label image")),
        (true, Some("macro")),
        (true, None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("Jane Testperson.ome.zarr");
        image(&src, v3, series);
        let original = files(&src).len();

        // Signed off with a Redact box, as the review sheet leaves it.
        let store = LocalStore::library_in_memory("tester").unwrap();
        let p = patina_project::LIBRARY_ID.to_owned();
        let slide = NewSlide {
            name: "a".into(),
            uri: src.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let id = block_on(store.add_slide(&p, slide)).unwrap();
        // The same case's region image, and another case's slide.
        for (name, case) in [("roi", "C1"), ("other", "C2")] {
            let more = NewSlide {
                name: name.into(),
                uri: format!("/nowhere/{name}.tif"),
                ..Default::default()
            };
            let id = block_on(store.add_slide(&p, more)).unwrap();
            set_case(&store, &p, &id, case);
        }
        set_case(&store, &p, &id, "C1");
        let ring = json!([[[60, 60], [90, 60], [90, 80], [60, 80], [60, 60]]]);
        let features = json!({"type": "FeatureCollection", "features": [{
            "type": "Feature", "id": "r1", "geometry": {"type": "Polygon", "coordinates": ring},
            "properties": {"classification": {"name": "Redact"}}}]});
        block_on(store.save_annotations(&p, &id, features, 0)).unwrap();
        let (_, sheet) = block_on(patina_core::review_sheet::load(&store, &p, &id)).unwrap();
        block_on(store.set_metadata(
            &p,
            std::slice::from_ref(&id),
            patina_core::review::SOURCE,
            &[
                (
                    patina_core::review_sheet::KEY_OUTCOME.into(),
                    "contains_phi".into(),
                ),
                patina_core::review_sheet::signed_plan_pair(&sheet.plan),
            ],
        ))
        .unwrap();
        let out = dir.path().join("out");
        let made = block_on(deid::make_copy(&store, &p, &id, &out, "tester")).unwrap();
        let copy = out.join(&made.name);
        assert!(made.name.ends_with(".ome.zarr"), "{}", made.name);
        assert!(deid_zarr::is_zarr(&copy));
        assert_eq!(made.report.related, ["roi"]);

        // The copy says where it is blacked out, in the file and as a slide
        // that waits for someone else's look.
        let nested = series.is_some();
        let attrs = copy.join(if nested { "0" } else { "" });
        let attrs = attrs.join(if v3 { "zarr.json" } else { ".zattrs" });
        let attrs: Value = serde_json::from_slice(&std::fs::read(attrs).unwrap()).unwrap();
        let attrs = if v3 { &attrs["attributes"] } else { &attrs };
        assert_eq!(
            attrs["patina"]["blackout"],
            json!({"fill": "zero", "margin": 3, "boxes": [[60, 60, 30, 20]]})
        );
        let slide = block_on(store.get_slide(&p, &made.slide)).unwrap();
        assert_eq!(patina_core::review_sheet::copy_blackouts(&slide), 1);
        assert!(patina_core::review_sheet::blackouts_unchecked(&slide));

        for (x, y) in [(60, 60), (89, 79), (75, 70), (58, 58)] {
            assert_eq!(samples(&copy, nested, v3, x, y), [0; 6], "{x}, {y}");
        }
        for (x, y) in [(40, 70), (110, 70), (75, 100), (199, 199)] {
            let was = samples(&src, nested, v3, x, y);
            assert_eq!(samples(&copy, nested, v3, x, y), was, "{x}, {y}");
            assert!(was.iter().all(|v| *v > 0));
        }

        // Nothing that names anyone, no other image, no stray file.
        for f in files(&copy) {
            let b = std::fs::read(&f).unwrap();
            for phi in ["Testperson", "4455667", "S24-01234"] {
                assert!(
                    !b.windows(phi.len()).any(|w| w == phi.as_bytes()),
                    "{phi} in {}",
                    f.display()
                );
            }
        }
        assert!(!nested || !copy.join("1").exists());
        assert!(!copy.join("notes.txt").exists());
        let (a, b) = (
            OmeZarrSlide::open(&src).unwrap(),
            OmeZarrSlide::open(&copy).unwrap(),
        );
        assert_eq!(a.info().levels, b.info().levels);
        assert_eq!(a.info().channels, b.info().channels);
        assert_eq!(a.info().microns_per_pixel, b.info().microns_per_pixel);
        assert!(b.info().associated.is_empty());
        assert_eq!(files(&src).len(), original, "the original is untouched");
    }
}

#[test]
fn what_cannot_be_copied_whole_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let rules = Rules::default_rules();
    let src = dir.path().join("a.ome.zarr");
    image(&src, false, Some("tissue 2"));
    let dst = dir.path().join("copy.ome.zarr");
    let err = deid::copy(&src, &dst, &CopyPlan::default(), &rules).unwrap_err();
    assert!(err.contains("another image"), "{err}");
    assert!(!dst.exists());

    // A folder that is already there is neither written to nor deleted.
    std::fs::create_dir(&dst).unwrap();
    std::fs::write(dst.join("mine"), "x").unwrap();
    assert!(deid::copy(&src, &dst, &CopyPlan::default(), &rules).is_err());
    assert!(dst.join("mine").is_file());
}

#[test]
fn channel_names_the_reviewer_strips_become_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.ome.zarr");
    image(&src, false, None);
    let plan = CopyPlan {
        strip: vec!["zarr/.zattrs/omero/channels/*/label".into()],
        ..Default::default()
    };
    let dst = dir.path().join("copy.ome.zarr");
    deid::copy(&src, &dst, &plan, &Rules::default_rules()).unwrap();
    let s = std::fs::read_to_string(dst.join(".zattrs")).unwrap();
    assert!(s.contains("Channel 2") && !s.contains("CD8"), "{s}");
}
