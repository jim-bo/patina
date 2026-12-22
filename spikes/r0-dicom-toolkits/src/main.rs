//! R0 spike: read the same CT series with DICOM-rs and dicom-toolkit-rs and
//! report, per series, whether every slice's stored pixel values match a
//! reference (pydicom), whether slice positions agree, and how long it took.
//!
//! Usage: r0-dicom-toolkits <data-dir> <reference.json> [dicomrs|toolkit|both]

use std::{collections::BTreeMap, fs, path::Path, time::Instant};

use sha2::{Digest, Sha256};

/// One decoded slice: stored values (sign-extended per Bits Stored) and z.
struct Slice {
    values: Vec<i32>,
    z: Option<f64>,
}

/// Turn native little-endian frame bytes into stored values, masked and
/// sign-extended to `bits_stored`, as pydicom's `pixel_array` gives them.
fn stored_values(bytes: &[u8], bits_alloc: u16, bits_stored: u16, signed: bool) -> Vec<i32> {
    let raw: Vec<u32> = match bits_alloc {
        8 => bytes.iter().map(|&b| b as u32).collect(),
        16 => bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as u32).collect(),
        32 => bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
        b => panic!("bits allocated {b}"),
    };
    let mask: u32 = if bits_stored >= 32 { u32::MAX } else { (1u32 << bits_stored) - 1 };
    raw.into_iter()
        .map(|v| {
            let v = v & mask;
            if signed && bits_stored < 32 && v & (1 << (bits_stored - 1)) != 0 {
                (v | !mask) as i32
            } else {
                v as i32
            }
        })
        .collect()
}

fn sha(values: &[i32]) -> String {
    let mut h = Sha256::new();
    for v in values {
        h.update(v.to_le_bytes());
    }
    format!("{:x}", h.finalize())
}

fn read_dicomrs(path: &Path) -> Result<Slice, String> {
    use dicom_dictionary_std::tags;
    use dicom_pixeldata::PixelDecoder;
    let obj = dicom_object::open_file(path).map_err(|e| e.to_string())?;
    let z = obj
        .element(tags::IMAGE_POSITION_PATIENT)
        .ok()
        .and_then(|e| e.to_multi_float64().ok())
        .and_then(|v| v.get(2).copied());
    let px = obj.decode_pixel_data().map_err(|e| format!("{e}: {:?}", std::error::Error::source(&e)))?;
    let signed = matches!(px.pixel_representation(), dicom_pixeldata::PixelRepresentation::Signed);
    let values = stored_values(px.data(), px.bits_allocated(), px.bits_stored(), signed);
    Ok(Slice { values, z })
}

fn read_toolkit(path: &Path) -> Result<Slice, String> {
    use dicom_toolkit_data::{value::PixelData, FileFormat, Value};
    use dicom_toolkit_dict::tags;
    let mut file = FileFormat::open(path).map_err(|e| e.to_string())?;
    let ts = file.meta.transfer_syntax_uid.trim_end_matches('\0').to_string();
    let ds = &mut file.dataset;
    let z = match ds.get(tags::IMAGE_POSITION_PATIENT).map(|e| &e.value) {
        Some(Value::Decimals(v)) => v.get(2).copied(),
        Some(Value::Strings(v)) => v.get(2).and_then(|s| s.trim().parse().ok()),
        _ => None,
    };
    let rows = ds.get_u16(tags::ROWS).ok_or("no rows")?;
    let cols = ds.get_u16(tags::COLUMNS).ok_or("no columns")?;
    let bits_alloc = ds.get_u16(tags::BITS_ALLOCATED).ok_or("no bits allocated")?;
    let bits_stored = ds.get_u16(tags::BITS_STORED).unwrap_or(bits_alloc);
    let samples = ds.get_u16(tags::SAMPLES_PER_PIXEL).unwrap_or(1);
    let signed = ds.get_u16(tags::PIXEL_REPRESENTATION).unwrap_or(0) == 1;
    let bytes = match ds.get(tags::PIXEL_DATA).map(|e| &e.value) {
        Some(Value::PixelData(pd @ PixelData::Encapsulated { .. })) => {
            let frames = pd.encapsulated_frames(1).map_err(|e| e.to_string())?;
            dicom_toolkit_codec::registry::decode_pixel_data(&ts, &frames[0], rows, cols, bits_alloc, samples)
                .map_err(|e| e.to_string())?
        }
        Some(Value::PixelData(PixelData::Native { bytes })) => bytes.clone(),
        Some(Value::U16(v)) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Some(Value::U8(v)) => v.clone(),
        Some(other) => return Err(format!("pixel data value kind not handled: {}", kind(other))),
        None => return Err("no pixel data".into()),
    };
    let values = stored_values(&bytes, bits_alloc, bits_stored, signed);
    Ok(Slice { values, z })
}

fn kind(v: &dicom_toolkit_data::Value) -> String {
    let s = format!("{v:?}");
    s.split(['(', ' ', '{']).next().unwrap_or("?").to_string()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = Path::new(&args[1]);
    let reference: serde_json::Value = serde_json::from_str(&fs::read_to_string(&args[2]).unwrap()).unwrap();
    let which = args.get(3).map(String::as_str).unwrap_or("both");
    let backends: Vec<(&str, fn(&Path) -> Result<Slice, String>)> = match which {
        "dicomrs" => vec![("DICOM-rs", read_dicomrs)],
        "toolkit" => vec![("dicom-toolkit-rs", read_toolkit)],
        _ => vec![("DICOM-rs", read_dicomrs), ("dicom-toolkit-rs", read_toolkit)],
    };
    let dump = std::env::var("R0_DUMP_DIR").ok();
    println!("| Series | Toolkit | Slices read | Exact match | Max abs diff | z agrees | ms per slice | First error |");
    println!("|---|---|---|---|---|---|---|---|");
    for (series, items) in reference.as_object().unwrap() {
        let items = items.as_array().unwrap();
        for (name, read) in &backends {
            let (mut ok, mut exact, mut zok, mut maxdiff, mut first_err) = (0, 0, 0, 0i64, String::new());
            let mut dumped: BTreeMap<String, Vec<i32>> = BTreeMap::new();
            let t = Instant::now();
            for it in items {
                let file = it["file"].as_str().unwrap();
                match read(&data.join(series).join(file)) {
                    Ok(s) => {
                        ok += 1;
                        if sha(&s.values) == it["sha"].as_str().unwrap() {
                            exact += 1;
                        } else if let Some(d) = &dump {
                            dumped.insert(file.to_string(), s.values.clone());
                            let _ = d;
                        }
                        let zr = it["z"].as_f64();
                        if s.z.zip(zr).map(|(a, b)| (a - b).abs() < 1e-6).unwrap_or(s.z.is_none() && zr.is_none()) {
                            zok += 1;
                        }
                    }
                    Err(e) => {
                        if first_err.is_empty() {
                            first_err = e.chars().take(160).collect();
                        }
                    }
                }
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0 / items.len() as f64;
            if let Some(d) = &dump {
                for (file, v) in &dumped {
                    let p = Path::new(d).join(format!("{series}__{}__{file}.i32", name.replace(' ', "_")));
                    fs::write(p, v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
                }
            }
            let _ = &mut maxdiff;
            println!(
                "| {series} | {name} | {ok}/{} | {exact}/{} | {} | {zok}/{} | {ms:.2} | {} |",
                items.len(),
                items.len(),
                if exact == ok { "0".to_string() } else { "see dump".to_string() },
                items.len(),
                if first_err.is_empty() { "-".to_string() } else { first_err.replace('|', "/") }
            );
        }
    }
}
