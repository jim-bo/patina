//! The OCR models: fetched from their upstream source at a pinned revision,
//! checked against a size and SHA-256, never hosted by Patina.
//!
//! The text detection and recognition models are the ones ocrs's author
//! publishes for the ocrs command-line tool and library.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// One file to download.
#[derive(Debug, Clone, Copy)]
pub struct ModelFile {
    pub name: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Which models these are: the ones ocrs's own download script fetches
/// (`ocrs-models` on S3), checked on 2026-12-13. The older checkpoints on
/// Hugging Face (`robertknight/ocrs`) read far worse with ocrs 0.14.
pub const OCRS_MODELS: &str = "ocrs-models 2026-12-13";

/// Text detection, then text recognition, in ONNX form (rten 0.28 loads
/// ONNX directly). The URLs are the ones in ocrs's `download-models.sh`;
/// its author notes they may move, so the size and hash pin the files and a
/// move fails loudly instead of fetching something else.
pub const OCRS_FILES: [ModelFile; 2] = [
    ModelFile {
        name: "text-detection.onnx",
        url: "https://ocrs-models.s3-accelerate.amazonaws.com/text-detection.onnx",
        size: 2_499_479,
        sha256: "a917b23dbd9524b465df7e922641b3ff2981623df4ded5a0234004ef2fee7cfe",
    },
    ModelFile {
        name: "text-recognition.onnx",
        url: "https://ocrs-models.s3-accelerate.amazonaws.com/text-recognition.onnx",
        size: 9_713_177,
        sha256: "86c145c2edb96c8caed5b1ebb8f44d706408922211451c309c625157dd6061c5",
    },
];

/// Where Patina keeps what it downloads: `PATINA_DATA_DIR`, else the
/// platform's usual place (the same rule as the analysis models).
pub fn default_data_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("PATINA_DATA_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Application Support/Patina"));
    }
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .map(|a| PathBuf::from(a).join("Patina"));
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".local/share")))
        .map(|d| d.join("patina"))
}

/// The OCR model folder under a data folder.
pub fn ocrs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("ocrs")
}

/// Whether every OCR file is in `dir` at its expected size.
pub fn ocrs_installed(dir: &Path) -> bool {
    OCRS_FILES
        .iter()
        .all(|f| std::fs::metadata(dir.join(f.name)).is_ok_and(|m| m.len() == f.size))
}

/// Download the OCR models into `dir`, each checked before it is moved into
/// place. Files already there at the right size are kept.
pub fn install_ocrs(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for f in &OCRS_FILES {
        let path = dir.join(f.name);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() == f.size) {
            continue;
        }
        let tmp = dir.join(format!(".{}.part", f.name));
        let res = download(f, &tmp);
        if res.is_err() {
            std::fs::remove_file(&tmp).ok();
        }
        res?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

fn download(f: &ModelFile, tmp: &Path) -> Result<(), String> {
    let resp = ureq::get(f.url)
        .call()
        .map_err(|e| format!("{}: {e}", f.url))?;
    let mut r = resp.into_body().into_reader();
    let mut out = std::fs::File::create(tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut hash = Sha256::new();
    let mut n = 0u64;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let k = r.read(&mut buf).map_err(|e| format!("{}: {e}", f.name))?;
        if k == 0 {
            break;
        }
        n += k as u64;
        if n > f.size {
            return Err(format!("{}: larger than expected", f.name));
        }
        hash.update(&buf[..k]);
        out.write_all(&buf[..k])
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
    }
    let got = format!("{:x}", hash.finalize());
    if n != f.size {
        return Err(format!("{}: {n} bytes, expected {}", f.name, f.size));
    }
    if got != f.sha256 {
        return Err(format!("{}: checksum does not match", f.name));
    }
    out.sync_all().map_err(|e| e.to_string())
}
