//! `IdcSource` and the decoders as a page sees them, without the viewer:
//! e2e/radiology/idc-browser.mjs builds this for wasm32, reads real series
//! from the Imaging Data Commons in Chromium, and compares every pixel
//! with the desktop decoders' (`cargo run --example idc_digest`).
#![cfg(target_arch = "wasm32")]

use patina_radiology::{IdcSource, Series, SeriesSource, Values, decode_pixels, render};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct Page {
    source: IdcSource,
    series: Vec<Series>,
}

#[wasm_bindgen]
impl Page {
    pub async fn open(uuid: String, index: Option<String>) -> Result<Page, String> {
        let mut source = IdcSource::new(&uuid);
        if let Some(url) = index {
            source = source.with_index(url);
        }
        let series = source.series().await.map_err(|e| e.to_string())?;
        Ok(Page { source, series })
    }

    pub fn slices(&self) -> usize {
        self.series[0].slices.len()
    }

    pub fn label(&self) -> String {
        self.series[0].label()
    }

    pub fn size(&self) -> Vec<u32> {
        vec![self.series[0].cols, self.series[0].rows]
    }

    /// Slice `i`'s SOP Instance UID and the FNV-1a digest of its values.
    pub async fn digest(&self, i: usize) -> Result<String, String> {
        let s = &self.series[0];
        let px = self.source.pixels(s, i).await.map_err(|e| e.to_string())?;
        let plane = decode_pixels(s, i, px).map_err(|e| e.to_string())?;
        Ok(format!(
            "{} {:016x}",
            s.slices[i].sop_instance_uid,
            digest(&plane.values)
        ))
    }

    /// Slice `i` as 8-bit grey through the series' own window, and how
    /// long fetching and decoding took, in ms, as the last eight bytes.
    pub async fn grey(&self, i: usize) -> Result<Vec<u8>, String> {
        let s = &self.series[0];
        let px = self.source.pixels(s, i).await.map_err(|e| e.to_string())?;
        let start = js_sys::Date::now();
        let plane = decode_pixels(s, i, px).map_err(|e| e.to_string())?;
        let window = s.default_window().unwrap_or_else(|| plane.auto_window());
        let mut out = render(&plane, window, s.inverted);
        out.extend((js_sys::Date::now() - start).to_le_bytes());
        Ok(out)
    }
}

fn digest(v: &Values) -> u64 {
    match v {
        Values::I16(v) => patina_radiology::testing::fnv1a(v.iter().flat_map(|x| x.to_le_bytes())),
        Values::F32(v) => patina_radiology::testing::fnv1a(v.iter().flat_map(|x| x.to_le_bytes())),
    }
}
