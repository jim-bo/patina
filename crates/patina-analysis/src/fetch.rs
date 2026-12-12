//! Downloading models into the per-user model folder.
//!
//! Models are published as files of a GitHub release (made by
//! `.github/workflows/models.yml`): each model's `.onnx` and `.json` card,
//! plus `models.json`, a manifest with every file's size and SHA-256.
//! [`install`] reads the manifest, downloads the chosen models, checks each
//! file against it, and only then moves the files into place, so a broken
//! or tampered download never becomes a model.
//!
//! The source can also be a local folder holding the same files, for
//! machines without internet access (copy the release files over) and for
//! tests.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use patina_core::analysis::{CANCELLED, Progress};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Where models come from unless `PATINA_MODELS_URL` or the caller says
/// otherwise: the `models-v1` release of the Patina repository.
pub const DEFAULT_SOURCE: &str = "https://github.com/jim-bo/patina/releases/download/models-v1";

/// Largest file accepted (StarDist models are about 5 MB).
const MAX_FILE: u64 = 1 << 30;

/// `models.json`: what a model source offers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub models: Vec<Offer>,
}

/// One model in the manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Offer {
    /// Card name, such as `stardist-he`.
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub licence: String,
    #[serde(default)]
    pub training_data_licence: String,
    /// The card (`<name>.json`) and the weights; every one is downloaded.
    pub files: Vec<FileEntry>,
}

/// One file of a model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// The model source to use: `PATINA_MODELS_URL`, else [`DEFAULT_SOURCE`].
pub fn default_source() -> String {
    std::env::var("PATINA_MODELS_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SOURCE.to_owned())
}

fn is_url(source: &str) -> bool {
    source.starts_with("https://") || source.starts_with("http://")
}

fn agent() -> ureq::Agent {
    // The system's trusted certificates, so a hospital's TLS-inspecting
    // proxy works when the system trusts it. Proxy settings come from the
    // usual HTTPS_PROXY / ALL_PROXY variables.
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent("patina-model-fetch")
        .build()
        .new_agent()
}

/// Open one file of the source for reading.
fn open(source: &str, name: &str) -> Result<Box<dyn Read>, String> {
    if name.contains('/') || name.contains('\\') || name.starts_with('.') {
        return Err(format!("bad file name in manifest: {name}"));
    }
    if is_url(source) {
        let url = format!("{}/{name}", source.trim_end_matches('/'));
        let resp = agent()
            .get(&url)
            .call()
            .map_err(|e| format!("{url}: {e}"))?;
        Ok(Box::new(
            resp.into_body().into_with_config().limit(MAX_FILE).reader(),
        ))
    } else {
        let p = Path::new(source).join(name);
        Ok(Box::new(
            std::fs::File::open(&p).map_err(|e| format!("{}: {e}", p.display()))?,
        ))
    }
}

/// Read the source's manifest.
pub fn manifest(source: &str) -> Result<Manifest, String> {
    let mut text = String::new();
    open(source, "models.json")?
        .take(1 << 20)
        .read_to_string(&mut text)
        .map_err(|e| format!("models.json: {e}"))?;
    let m: Manifest = serde_json::from_str(&text).map_err(|e| format!("models.json: {e}"))?;
    if m.version != 1 {
        return Err(format!(
            "models.json is version {}; this Patina reads version 1",
            m.version
        ));
    }
    Ok(m)
}

/// Download `names` (every model when empty) from `source` into `dest`,
/// checking sizes and SHA-256 against the manifest. Returns the models
/// installed. Files land under a temporary name and are renamed into place
/// only when all of a model's files check out.
pub fn install(
    source: &str,
    dest: &Path,
    names: &[String],
    progress: &Progress,
) -> Result<Vec<Offer>, String> {
    let m = manifest(source)?;
    let chosen: Vec<Offer> = if names.is_empty() {
        m.models
    } else {
        let mut out = Vec::new();
        for n in names {
            let o = m.models.iter().find(|o| &o.name == n).ok_or_else(|| {
                let have: Vec<&str> = m.models.iter().map(|o| o.name.as_str()).collect();
                format!("no model {n} at {source}; it has {}", have.join(", "))
            })?;
            out.push(o.clone());
        }
        out
    };
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    progress.set_total(chosen.iter().map(|o| o.files.len()).sum());
    for offer in &chosen {
        let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
        let result = (|| {
            for f in &offer.files {
                if progress.cancelled() {
                    return Err(CANCELLED.to_owned());
                }
                progress.set_message(format!("Downloading {}", f.name));
                let tmp = dest.join(format!(".{}.part", f.name));
                download(source, f, &tmp, progress)?;
                staged.push((tmp, dest.join(&f.name)));
                progress.step();
            }
            Ok(())
        })();
        if let Err(e) = result {
            for (tmp, _) in &staged {
                std::fs::remove_file(tmp).ok();
            }
            return Err(e);
        }
        for (tmp, path) in staged {
            std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        log::info!("installed model {} in {}", offer.name, dest.display());
    }
    Ok(chosen)
}

fn download(source: &str, f: &FileEntry, tmp: &Path, progress: &Progress) -> Result<(), String> {
    let mut r = open(source, &f.name)?;
    let mut out = std::fs::File::create(tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut hash = Sha256::new();
    let mut n = 0u64;
    let mut buf = vec![0u8; 1 << 16];
    let res = loop {
        if progress.cancelled() {
            break Err(CANCELLED.to_owned());
        }
        let k = match r.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(k) => k,
            Err(e) => break Err(format!("{}: {e}", f.name)),
        };
        n += k as u64;
        if n > f.size {
            break Err(format!("{}: larger than the manifest says", f.name));
        }
        hash.update(&buf[..k]);
        if let Err(e) = out.write_all(&buf[..k]) {
            break Err(format!("{}: {e}", tmp.display()));
        }
    };
    let res = res.and_then(|()| {
        let got = format!("{:x}", hash.finalize());
        if n != f.size {
            Err(format!("{}: {n} bytes, expected {}", f.name, f.size))
        } else if !got.eq_ignore_ascii_case(&f.sha256) {
            Err(format!("{}: checksum does not match the manifest", f.name))
        } else {
            out.sync_all().map_err(|e| e.to_string())
        }
    });
    if res.is_err() {
        drop(out);
        std::fs::remove_file(tmp).ok();
    }
    res
}

/// SHA-256 of a file, hex, for writing manifests.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hash = Sha256::new();
    std::io::copy(&mut f, &mut hash).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        // Tests run in parallel and clocks can be coarse: a counter keeps
        // every folder apart.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d =
            std::env::temp_dir().join(format!("patina-fetch-{name}-{}-{n}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A source folder with the tiny test model and a manifest.
    fn source() -> PathBuf {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let src = temp("src");
        let mut files = Vec::new();
        for f in ["tiny-stardist.json", "tiny-stardist.onnx"] {
            std::fs::copy(fixtures.join(f), src.join(f)).unwrap();
            files.push(FileEntry {
                name: f.into(),
                size: std::fs::metadata(src.join(f)).unwrap().len(),
                sha256: sha256_file(&src.join(f)).unwrap(),
            });
        }
        let m = Manifest {
            version: 1,
            models: vec![Offer {
                name: "tiny-stardist".into(),
                title: "Tiny".into(),
                licence: "CC0-1.0".into(),
                training_data_licence: String::new(),
                files,
            }],
        };
        std::fs::write(src.join("models.json"), serde_json::to_string(&m).unwrap()).unwrap();
        src
    }

    #[test]
    fn installs_checked_models_that_load() {
        let src = source();
        let dest = temp("dest");
        let p = Progress::new();
        let got = install(src.to_str().unwrap(), &dest, &[], &p).unwrap();
        assert_eq!(got[0].name, "tiny-stardist");
        assert_eq!(p.counts(), (2, 2));
        let cards = crate::find_models(std::slice::from_ref(&dest));
        assert_eq!(cards[0].name, "tiny-stardist");
        assert!(cards[0].onnx_path().is_file());
        // Unknown names are refused with what is on offer.
        let e = install(src.to_str().unwrap(), &dest, &["nope".into()], &p).unwrap_err();
        assert!(e.contains("tiny-stardist"), "{e}");
        std::fs::remove_dir_all(src).ok();
        std::fs::remove_dir_all(dest).ok();
    }

    #[test]
    fn a_tampered_file_is_not_installed() {
        let src = source();
        let dest = temp("dest-bad");
        let mut bytes = std::fs::read(src.join("tiny-stardist.onnx")).unwrap();
        bytes[100] ^= 1;
        std::fs::write(src.join("tiny-stardist.onnx"), bytes).unwrap();
        let e = install(src.to_str().unwrap(), &dest, &[], &Progress::new()).unwrap_err();
        assert!(e.contains("checksum"), "{e}");
        // Nothing half-installed: no card, no weights, no temporary files.
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
        std::fs::remove_dir_all(src).ok();
        std::fs::remove_dir_all(dest).ok();
    }
}
