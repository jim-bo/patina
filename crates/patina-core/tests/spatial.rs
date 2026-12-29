//! Spatial statistics against squidpy, SciPy and shapely on the same cells
//! and outlines. `scripts/spatial-reference.py` makes the fixture.

use patina_core::annotation::{Annotation, Shape};
use patina_core::detection::{Detection, Detections};
use patina_core::spatial::groups;
use patina_core::spatial::{Curves, Measured, Settings, keep, measure, remove};
use serde_json::{Value, json};

fn fixture() -> Value {
    let Some(other) = std::env::var_os("PATINA_SPATIAL_REFERENCE") else {
        return serde_json::from_str(include_str!("fixtures/spatial.json")).unwrap();
    };
    serde_json::from_slice(&std::fs::read(other).unwrap()).unwrap()
}

fn numbers(v: &Value) -> Vec<f64> {
    let all = v.as_array().unwrap().iter();
    all.map(|n| n.as_f64().unwrap()).collect()
}

fn points(v: &Value) -> Vec<[f64; 2]> {
    let all = v.as_array().unwrap().iter();
    all.map(|p| numbers(p).try_into().unwrap()).collect()
}

fn cells(at: impl IntoIterator<Item = ([f64; 2], String)>) -> Detections {
    let mut d = Detections::new();
    let rows = at.into_iter().map(|([x, y], class)| {
        let [x, y] = [x as f32, y as f32];
        // Its centroid is x, y exactly.
        let nucleus = vec![
            [x - 2.0, y - 2.0],
            [x + 2.0, y - 2.0],
            [x + 2.0, y + 2.0],
            [x - 2.0, y + 2.0],
        ];
        let class = (!class.is_empty()).then_some(class);
        (
            Detection {
                nucleus,
                class,
                ..Detection::default()
            },
            Vec::new(),
        )
    });
    d.append(&[], rows.collect());
    d.runs
        .push(json!({ "model": "Net", "region": [0.0, 0.0, 4000.0, 4000.0] }));
    d
}

fn outline(id: &str, class: &str, rings: Value) -> Annotation {
    let f = json!({ "type": "FeatureCollection", "features": [{
        "type": "Feature", "id": id,
        "geometry": { "type": "Polygon", "coordinates": rings },
        "properties": { "objectType": "annotation", "classification": { "name": class } },
    }] });
    patina_core::geojson::parse(&f).unwrap().0.remove(0)
}

fn closed(ring: &Value) -> Value {
    let mut r = ring.as_array().unwrap().clone();
    r.push(r[0].clone());
    r.into()
}

fn slide(f: &Value) -> (Detections, Vec<Annotation>) {
    let kinds = f["class"].as_array().unwrap().iter();
    let kinds = kinds.map(|k| {
        f["names"][k.as_u64().unwrap() as usize]
            .as_str()
            .unwrap()
            .to_owned()
    });
    let d = cells(points(&f["xy"]).into_iter().zip(kinds));
    if f["star"].is_null() {
        return (d, Vec::new());
    }
    let drawn = vec![
        outline(
            "t",
            "Tumor",
            json!([closed(&f["star"]), closed(&f["hole"])]),
        ),
        outline("g", "Tissue", json!([closed(&f["tissue"])])),
    ];
    (d, drawn)
}

fn close(a: f64, b: f64, by: f64, what: &str) {
    assert!((a - b).abs() <= by, "{what}: {a}, and {b} in the reference");
}

#[test]
fn distances_agree_with_scipy() {
    let f = fixture();
    let (d, drawn) = slide(&f);
    for (pair, want) in f["nearest"].as_object().unwrap() {
        let (from, to) = pair.split_once('-').unwrap();
        let name = |k: &str| {
            f["names"][k.parse::<usize>().unwrap()]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let s = Settings {
            from: name(from),
            to: name(to),
            ..Settings::default()
        };
        let p = measure(&d, &drawn, f["mpp"].as_f64(), &s)
            .unwrap()
            .result
            .pair
            .unwrap();
        let [a, b, c] = p.quartiles;
        for (got, want) in [a, b, c, p.mean, p.percent_within, p.mean_count]
            .into_iter()
            .zip(numbers(want))
        {
            close(got, want, 1e-3, pair);
        }
    }
}

#[test]
fn neighbours_agree_with_squidpy() {
    let f = fixture();
    let (d, drawn) = slide(&f);
    let r = measure(&d, &drawn, f["mpp"].as_f64(), &Settings::default())
        .unwrap()
        .result;
    for (i, a) in f["names"].as_array().unwrap().iter().enumerate() {
        for (j, b) in f["names"].as_array().unwrap().iter().enumerate() {
            let c = r.contact(a.as_str().unwrap(), b.as_str().unwrap()).unwrap();
            // squidpy counts the pairs within a class from both ends.
            let ends = if i == j { 2.0 } else { 1.0 };
            let count = f["squidpy"]["count"][i][j].as_f64().unwrap();
            close(c.pairs as f64 * ends, count, 0.0, &format!("{a} and {b}"));
            // Its z comes from random draws, ours from all of them. These
            // are 4.5 standard errors of its mean and standard deviation.
            let draws = f["squidpy"]["draws"].as_f64().unwrap();
            let z = f["squidpy"]["zscore"][i][j].as_f64().unwrap();
            close(
                c.z.unwrap(),
                z,
                4.5 / draws.sqrt() + 4.5 / (2.0 * draws).sqrt() * z.abs(),
                &format!("{a} and {b}, z"),
            );
        }
    }
}

#[test]
fn bands_agree_with_shapely() {
    let f = fixture();
    let (d, drawn) = slide(&f);
    let s = Settings {
        border: "Tumor".into(),
        bands: 3,
        ..Settings::default()
    };
    let Measured { result: r, values } = measure(&d, &drawn, Some(0.5), &s).unwrap();
    assert_eq!(r.notes, Vec::<String>::new());
    assert_eq!(r.bands.len(), 6);
    assert_eq!(r.bands[0].name(), "100 to 150 µm inside");
    assert_eq!(r.bands[3].name(), "0 to 50 µm outside");
    for (k, b) in r.bands.iter().enumerate() {
        let want = f["bands"]["area_mm2"][k].as_f64().unwrap();
        close(b.area_mm2.unwrap(), want, want * 0.002, &b.name());
        for (c, name) in f["names"].as_array().unwrap().iter().enumerate() {
            let want = f["bands"]["count"][k][c].as_u64().unwrap() as usize;
            assert_eq!(
                b.count(name.as_str().unwrap()),
                want,
                "{name}, {}",
                b.name()
            );
        }
    }
    assert_eq!(r.columns, ["Distance to Tumor border µm"]);
    for (got, want) in values[0].iter().zip(numbers(&f["border_um"])) {
        close(f64::from(*got), want, 1e-2, "distance to the border");
    }
}

#[test]
fn a_density_needs_a_known_area() {
    let f = fixture();
    let (mut d, drawn) = slide(&f);
    let s = Settings {
        border: "Tumor".into(),
        ..Settings::default()
    };
    // Nobody outlined the tissue.
    let r = measure(&d, &drawn[..1], Some(0.5), &s).unwrap().result;
    let known: Vec<bool> = r.bands.iter().map(|b| b.area_mm2.is_some()).collect();
    assert_eq!(known, [true, true, true, true, false, false, false, false]);
    assert!(r.notes[0].contains("slide QC"), "{:?}", r.notes);
    assert!(r.bands[5].cells > 0, "the cells are counted all the same");
    // Nobody knows where cells were looked for.
    d.runs = vec![json!({ "model": "Published" })];
    let r = measure(&d, &drawn, Some(0.5), &s).unwrap().result;
    assert!(r.bands.iter().all(|b| b.area_mm2.is_none()));
    assert!(r.notes[0].contains("not known where"), "{:?}", r.notes);
}

#[test]
fn only_the_cells_in_a_compartment() {
    let tumor = || "Tumor".to_owned();
    let immune = || "Immune cells".to_owned();
    // The nearest tumour cell of the second immune cell lies outside.
    let d = cells([
        ([100.0, 100.0], immune()),
        ([110.0, 100.0], tumor()),
        ([480.0, 100.0], immune()),
        ([520.0, 100.0], tumor()),
        ([900.0, 100.0], String::new()),
    ]);
    let ring = json!([[[0, 0], [500, 0], [500, 500], [0, 500], [0, 0]]]);
    let drawn = [outline("s", "Stroma", ring)];
    let s = Settings {
        from: immune(),
        to: tumor(),
        within: "Stroma".into(),
        ..Settings::default()
    };
    let r = measure(&d, &drawn, Some(1.0), &s).unwrap();
    let p = r.result.pair.unwrap();
    assert_eq!((r.result.cells, p.from_cells, p.to_cells), (3, 2, 1));
    assert_eq!(p.mean, (10.0 + 370.0) / 2.0);
    assert!(r.values[0][3].is_nan() && r.values[0][4].is_nan());

    let err = |s: Settings, mpp| measure(&d, &drawn, mpp, &s).err().unwrap();
    assert!(err(s.clone(), None).contains("pixel size"));
    assert!(
        err(
            Settings {
                within: "Necrosis".into(),
                ..s.clone()
            },
            Some(1.0)
        )
        .contains("Necrosis")
    );
    assert!(
        err(
            Settings {
                radius_um: 0.0,
                ..s.clone()
            },
            Some(1.0)
        )
        .contains("radius_um")
    );
    assert!(
        err(
            Settings {
                to: String::new(),
                ..s.clone()
            },
            Some(1.0)
        )
        .contains("two classes")
    );
    // Bands outside the compartment were not looked at: no zeros for them.
    let along = Settings {
        border: "Stroma".into(),
        ..s.clone()
    };
    let r = measure(&d, &drawn, Some(1.0), &along).unwrap().result;
    assert_eq!(r.bands.len(), 4);
    assert!(r.bands.iter().all(|b| b.to_um <= 0.0));
    assert_eq!(r.inside_text(&[immune()]), None);
    let everywhere = Settings {
        within: String::new(),
        ..along
    };
    let r = measure(&d, &drawn, Some(1.0), &everywhere).unwrap().result;
    assert_eq!(
        r.inside_text(&[immune(), tumor()]).unwrap(),
        "Inside the outlines of Stroma, at any depth: 100% of the Immune cells, 50% of the Tumor."
    );
    assert!(r.csv(false).contains("Out of date") && !r.csv(true).contains("Out of date"));
    // A class that isn't there is said, and the rest is measured.
    let r = measure(
        &d,
        &drawn,
        Some(1.0),
        &Settings {
            to: "B cell".into(),
            ..s
        },
    )
    .unwrap();
    assert!(r.result.pair.is_none() && r.result.notes[0].contains("B cell"));
    assert_eq!(r.result.contacts.len(), 3);
}

#[test]
fn kept_replaced_and_taken_away() {
    let f = fixture();
    let (mut d, mut drawn) = slide(&f);
    let s = |to: &str| Settings {
        from: "Immune cells".into(),
        to: to.into(),
        border: "Tumor".into(),
        ..Settings::default()
    };
    let m = measure(&d, &drawn, Some(0.5), &s("Tumor")).unwrap();
    keep(&mut d, m);
    assert_eq!(
        d.columns(),
        [
            "Distance to nearest Tumor µm",
            "Distance to Tumor border µm"
        ]
    );
    let m = measure(&d, &drawn, Some(0.5), &s("Stroma")).unwrap();
    keep(&mut d, m);
    assert_eq!(
        d.columns(),
        [
            "Distance to nearest Stroma µm",
            "Distance to Tumor border µm"
        ]
    );

    // It is stored with the cells, and knows when they or the outlines change.
    let mut d = Detections::decode(&d.encode()).unwrap();
    let r = d.explore.spatial.clone().unwrap();
    assert!(r.is_current(&d, &drawn));
    let mut classes: Vec<_> = d.items().iter().map(|c| c.class.clone()).collect();
    classes[0] = Some("Stroma".into());
    let was = d.clone();
    d.set_classes(classes);
    assert!(!r.is_current(&d, &drawn));
    drawn[0].shape = Shape::rect_from_corners([0.0, 0.0], [900.0, 900.0]);
    assert!(!r.is_current(&was, &drawn));

    let csv = r.csv(true);
    assert!(csv.contains("Method,Cells found by,,,Net,"), "{csv}");
    assert!(csv.contains("Band,0 to 50 µm outside,Tumor,,"), "{csv}");
    assert!(remove(&mut d) && !remove(&mut d));
    assert!(d.columns().is_empty() && d.explore.spatial.is_none());
}

/// Prints how long a million cells take, with a border of 20,000 points.
#[test]
#[ignore = "speed check; run in release"]
fn a_million_cells() {
    let mut rng = patina_core::explore::Rng::new(1);
    let side = 28_000.0;
    let at = (0..1_000_000).map(|_| {
        let class = ["Tumor", "Tumor", "Stroma", "Immune cells"][rng.below(4)];
        ([rng.unit() * side, rng.unit() * side], class.to_owned())
    });
    let mut d = cells(at.collect::<Vec<_>>());
    d.runs = vec![json!({ "model": "Net", "region": [0.0, 0.0, side, side] })];
    let ring: Vec<[f64; 2]> = (0..=20_000)
        .map(|i| {
            let t = f64::from(i % 20_000) / 20_000.0 * std::f64::consts::TAU;
            let r = 9_000.0 + 2_000.0 * (t * 9.0).sin() + 60.0 * (t * 900.0).sin();
            [14_000.0 + r * t.cos(), 14_000.0 + r * t.sin()]
        })
        .collect();
    let edge = json!([[[0, 0], [28_000, 0], [28_000, 28_000], [0, 28_000], [0, 0]]]);
    let drawn = [
        outline("t", "Tumor", json!([ring])),
        outline("g", "Tissue", edge),
    ];
    for (border, name) in [("", "neighbours"), ("Tumor", "and bands")] {
        let s = Settings {
            from: "Immune cells".into(),
            to: "Tumor".into(),
            border: border.into(),
            ..Settings::default()
        };
        let t = std::time::Instant::now();
        let r = measure(&d, &drawn, Some(0.5), &s).unwrap().result;
        println!(
            "{name}: {:?}, {:?}",
            t.elapsed(),
            r.pair.unwrap().mean_count
        );
    }
    let t = std::time::Instant::now();
    let r = groups::group(&d, &drawn, Some(0.5), &groups::Settings::default());
    println!("groups: {:?}, {:?}", t.elapsed(), r.unwrap().0.reach_um);
}

fn curves(f: &Value, from: usize, to: usize) -> (Curves, Vec<String>) {
    let (d, mut drawn) = slide(f);
    drawn.retain(|a| a.class.as_deref() == Some("Tissue"));
    let name = |k: usize| f["names"][k].as_str().unwrap().to_owned();
    let s = Settings {
        from: name(from),
        to: name(to),
        ..Settings::default()
    };
    let r = measure(&d, &drawn, f["mpp"].as_f64(), &s).unwrap().result;
    (r.curves.unwrap(), r.notes)
}

/// Each number of a curve within `by` of the reference.
fn follows(got: &[f64], want: &Value, by: f64, what: &str) {
    let want = numbers(want);
    assert_eq!(got.len(), want.len(), "{what}");
    for (i, (a, b)) in got.iter().zip(want).enumerate() {
        close(
            *a,
            b,
            by.mul_add(b.abs(), 1e-6),
            &format!("{what} at step {i}"),
        );
    }
}

#[test]
fn co_occurrence_agrees_with_squidpy() {
    let f = fixture();
    for from in 0..3 {
        let (c, _) = curves(&f, from, 2);
        assert_eq!(c.at_um, numbers(&f["curves"]["at"]));
        for around in &c.around {
            // Sorted by name here, and by number in the reference.
            let mut names = f["names"].as_array().unwrap().iter();
            let k = names.position(|n| *n == around.class).unwrap();
            let got: Vec<f64> = around.values.iter().map(|v| v.unwrap_or(0.0)).collect();
            let want = &f["curves"]["co_occurrence"][k][from];
            follows(&got, want, 1e-6, &format!("{} around {from}", around.class));
        }
    }
}

#[test]
fn k_and_g_agree_with_spatstat() {
    let f = fixture();
    let there = &f["curves"]["spatstat"];
    if there.is_null() {
        return; // A real slide's reference has no outline.
    }
    let some = |v: &[Option<f64>]| v.iter().map(|k| k.unwrap()).collect::<Vec<_>>();
    for (from, to) in [(0, 2), (2, 2), (1, 0)] {
        let what = format!("{from}-{to}");
        let (c, _) = curves(&f, from, to);
        let k = c.ripley.unwrap();
        follows(&some(&k.k), &there[&what]["k"], 1e-3, &format!("K {what}"));
        follows(&some(&k.k_chance), &there["all"], 1e-3, "K of all");
        let g: Vec<f64> = c.g_corrected.unwrap().iter().map(|g| g / 100.0).collect();
        follows(&g, &there[&what]["g_km"], 2e-3, &format!("G {what}"));
    }
}

#[test]
fn chance_is_what_dealing_the_classes_out_gives() {
    let f = fixture();
    if f["curves"]["g_chance"].is_null() {
        return;
    }
    for (from, to) in [(0, 2), (2, 2)] {
        let what = format!("{from}-{to}");
        let (c, _) = curves(&f, from, to);
        // 2,000 draws: a mean share of 220 cells is within about 0.2 points.
        for (got, want) in c
            .g_chance
            .iter()
            .zip(numbers(&f["curves"]["g_chance"][&what]))
        {
            close(*got, 100.0 * want, 0.3, &format!("G by chance {what}"));
        }
        let sd: Vec<f64> = c.chance_sd.iter().map(|v| v.unwrap()).collect();
        // The first steps have a handful of pairs, whose spread draws find badly.
        for (got, want) in sd
            .iter()
            .zip(numbers(&f["curves"]["chance_sd"][&what]))
            .skip(2)
        {
            close(got / want, 1.0, 0.07, &format!("spread {what}"));
        }
        let [times, sd] = [0, 1].map(|k| numbers(&f["curves"]["ring"][&what][k]));
        let got = c.ring_times_chance.iter().zip(&c.ring_sd).skip(2);
        for ((t, s), (want, want_sd)) in got.zip(times.iter().zip(&sd).skip(2)) {
            close(
                t.unwrap() - want,
                0.0,
                0.1 * want_sd * want.max(1.0),
                "ring",
            );
            close(s.unwrap() / want_sd, 1.0, 0.07, "spread of a ring");
        }
    }
}

#[test]
fn a_k_needs_to_know_where_the_tissue_ends() {
    let f = fixture();
    let (d, _) = slide(&f);
    let s = Settings {
        from: "Immune cells".into(),
        to: "Tumor".into(),
        ..Settings::default()
    };
    let r = measure(&d, &[], Some(0.5), &s).unwrap().result;
    let c = r.curves.as_ref().unwrap();
    assert!(c.ripley.is_none() && c.g_corrected.is_none());
    assert!(r.notes[0].starts_with("No Ripley's K: the tissue is not outlined"));
    // The rest needs no area, and agrees with the numbers at one distance.
    let p = r.pair.as_ref().unwrap();
    close(c.g[5], p.percent_within, 1e-9, "G at 30 µm");
    let beside = r.contact("Immune cells", "Tumor").unwrap().ratio.unwrap();
    close(c.times_chance[5].unwrap(), beside, 1e-9, "pairs at 30 µm");
    assert!(
        r.csv(true)
            .contains("Curve,G-cross by chance,Immune cells,Tumor,")
    );
    assert!(!r.csv(true).contains("Ripley's K,"));
    // None were asked for.
    let none = Settings { curve_um: 0.0, ..s };
    let r = measure(&d, &[], Some(0.5), &none).unwrap().result;
    assert!(r.curves.is_none() && r.notes.is_empty());
}

#[test]
fn groups_agree_with_scikit_learn() {
    let f = fixture();
    let (d, _) = slide(&f);
    let want = &f["groups"];
    let names: Vec<&str> = f["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    let centres: Vec<Vec<f64>> = want["centres"]
        .as_array()
        .unwrap()
        .iter()
        .map(numbers)
        .collect();
    let s = groups::Settings {
        groups: centres.len(),
        ..groups::Settings::default()
    };
    // The same cells are around the same cells.
    let m = groups::mixes(&d, &[], &s).unwrap();
    assert_eq!(m.kinds.len() as u64, want["different"].as_u64().unwrap());
    for (k, class) in m.classes.iter().enumerate() {
        let at = names.iter().position(|n| n == class).unwrap();
        let around: usize = m.kinds.iter().map(|(mix, n)| usize::from(mix[k]) * n).sum();
        assert_eq!(around as f64, numbers(&want["around"])[at], "{class}");
    }
    // The groups are as tight as the best of its twenty tries.
    let model = groups::fit(&[&m], &s).unwrap();
    let cost: f64 = m
        .kinds
        .iter()
        .map(|(mix, n)| {
            let far = |c: &Vec<f64>| -> f64 {
                let x = mix.iter().map(|v| f64::from(*v) / 10.0);
                x.zip(c).map(|(x, c)| (x - c) * (x - c)).sum()
            };
            let least = model.centres.iter().map(far).fold(f64::MAX, f64::min);
            least * *n as f64 / d.len() as f64
        })
        .sum();
    let best = want["cost"].as_f64().unwrap();
    eprintln!("cost {cost}, scikit-learn {best}");
    assert!(cost < best * 1.01, "{cost} against {best}");
    if std::env::var_os("PATINA_SPATIAL_REFERENCE").is_some() {
        return;
    }
    // On a small slide they are the same groups.
    let shares = groups::shares(&m, &model);
    for (g, centre) in centres.iter().enumerate() {
        for (k, class) in model.classes.iter().enumerate() {
            let at = names.iter().position(|n| n == class).unwrap();
            close(model.centres[g][k], centre[at], 1e-3, "a centre");
        }
        let share = 100.0 * numbers(&want["cells"])[g] / d.len() as f64;
        close(shares[g], share, 0.1, "a share");
    }
}

#[test]
fn a_group_is_the_same_on_another_slide() {
    // Two kinds of tissue side by side on one slide, one of them on the other.
    let field = |x0: usize, class: [&'static str; 2]| {
        (0..400).map(move |i| {
            let at = [(x0 + i % 20) as f64 * 20.0, (i / 20) as f64 * 20.0];
            (at, class[usize::from(i % 7 == 0)].to_owned())
        })
    };
    let both = field(0, ["Tumor", "Stroma"]).chain(field(40, ["Lymphocyte", "Stroma"]));
    let (both, one) = (cells(both), cells(field(0, ["Lymphocyte", "Stroma"])));
    let s = groups::Settings {
        groups: 2,
        ..groups::Settings::default()
    };
    let group = |d, like| {
        let s = groups::Settings { like, ..s.clone() };
        groups::group(d, &[], Some(0.5), &s).unwrap()
    };
    let (r, each) = group(&both, None);
    assert_eq!(r.groups.iter().map(|g| g.cells).sum::<usize>(), 800);
    let of = |class: &str| {
        let at = r.groups.iter().position(|g| g.name.starts_with(class));
        at.unwrap()
    };
    assert_eq!(each[0], of("Tumor") as f32 + 1.0);
    let (then, _) = group(&one, Some(r.model.clone()));
    assert_eq!(then.groups[of("Lymphocyte")].cells, 400);
    assert_eq!(then.groups[of("Tumor")].cells, 0);
    // Learned from both, however many cells each has.
    let all = [&both, &one].map(|d| groups::mixes(d, &[], &s).unwrap());
    let model = groups::fit(&[&all[0], &all[1]], &s).unwrap();
    assert!(model.name(0).starts_with("Lymphocyte"), "{}", model.name(0));
    let shares = [&all[0], &all[1]].map(|m| groups::shares(m, &model));
    assert_eq!(shares, [vec![50.0, 50.0], vec![100.0, 0.0]]);
    // A class that the groups were not learned with is told.
    let (odd, _) = group(&cells(field(0, ["Tumor", "Mast cells"])), Some(r.model));
    assert!(odd.notes[0].contains("Mast cells"), "{:?}", odd.notes);
}

#[test]
fn groups_colour_the_cells_and_go_with_them() {
    let f = fixture();
    let (mut d, drawn) = slide(&f);
    let s = groups::Settings::default();
    let r = groups::group(&d, &drawn, None, &s).unwrap();
    assert!(r.0.reach_um.is_none());
    groups::keep(&mut d, r);
    let (by, column) = d.colored_by().unwrap();
    assert_eq!(by.groups.len(), 6);
    let v = d.value(0, column);
    assert_eq!(by.group(v), Some(groups::COLORS[v as usize - 1]));
    assert_eq!(by.group(f32::NAN), None);
    let kept = d.explore.groups.as_ref().unwrap();
    assert!(kept.is_current(&d, &drawn));
    let csv = kept.csv(true);
    assert!(csv.contains("Group 6,Around its cells,Tumor,"), "{csv}");
    let text = serde_json::to_string(&d.explore).unwrap();
    let back: patina_core::explore::ExploreData = serde_json::from_str(&text).unwrap();
    assert_eq!(back, d.explore);
    let columns = d.columns().len();
    assert!(groups::remove(&mut d));
    assert!(d.colored_by().is_none() && d.columns().len() == columns - 1);
    assert!(!groups::remove(&mut d));
    for (near, k, why) in [(2, 6, "near"), (10, 1, "groups"), (10, 13, "groups")] {
        let s = groups::Settings {
            near,
            groups: k,
            ..groups::Settings::default()
        };
        assert!(s.check().unwrap_err().contains(why));
    }
}
