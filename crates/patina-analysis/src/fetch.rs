//! Downloading models into the per-user model folder.
//!
//! Patina hosts no model files. Its built-in catalogue
//! (`catalogue.json`, compiled in) lists each model's weights at the place
//! their authors publish them (Zenodo for StarDist, Hugging Face for
//! Cellpose-SAM) with a pinned size and SHA-256, and the model card Patina
//! writes beside them. [`install`] downloads the chosen models, checks each
//! file, and only then moves the files into place, so a broken or tampered
//! download never becomes a model. Patina builds each network from the
//! weights as published (see [`crate::model::WeightsFormat`]); nothing is
//! converted beforehand.
//!
//! A source can also be a folder (or a URL) holding the weights files under
//! the catalogue's names, for machines without internet access: copy the
//! files over and point `PATINA_MODELS_URL` at it. The files are checked
//! against the catalogue just the same. A source with its own
//! `models.json` offers its models instead.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use patina_core::analysis::{CANCELLED, Progress};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The built-in catalogue: each model's weights where their authors
/// publish them. Used unless `PATINA_MODELS_URL` or the caller names
/// another source.
pub const DEFAULT_SOURCE: &str = "builtin";

const CATALOGUE: &str = include_str!("catalogue.json");

/// Largest file accepted (Cellpose-SAM is 1.2 GB).
const MAX_FILE: u64 = 4 << 30;

/// The catalogue (`catalogue.json`, or a source's `models.json`): what a
/// model source offers.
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
    /// The weights (and, in older sources, the card); every one is
    /// downloaded.
    pub files: Vec<FileEntry>,
    /// The model card, written as `<name>.json` beside the weights.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<serde_json::Value>,
    /// The page where each person has to ask for access, when the authors
    /// give the weights only to people they approve. Left out of a download
    /// of every model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gated: Option<String>,
}

/// One file of a model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    /// Name in the model folder (and in a mirror folder).
    pub name: String,
    /// Where the authors publish it; without one the file is read from
    /// the source by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub size: u64,
    pub sha256: String,
}

/// The model source to use: `PATINA_MODELS_URL`, else [`DEFAULT_SOURCE`]
/// (the built-in catalogue).
pub fn default_source() -> String {
    std::env::var("PATINA_MODELS_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SOURCE.to_owned())
}

fn is_url(source: &str) -> bool {
    source.starts_with("https://") || source.starts_with("http://")
}

/// How long a host may send nothing.
const QUIET: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 2 } else { 60 });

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
        // No limit on the whole, as a model can take long, but a host that
        // goes quiet is given up.
        .timeout_connect(Some(QUIET))
        .timeout_per_read(Some(QUIET))
        .build()
        .new_agent()
}

fn get(url: &str) -> Result<Box<dyn Read>, String> {
    let resp = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
    Ok(body(resp))
}

fn body(resp: ureq::http::Response<ureq::Body>) -> Box<dyn Read> {
    Box::new(resp.into_body().into_with_config().limit(MAX_FILE).reader())
}

/// Read weights that Hugging Face gives only to people their authors
/// approved, as the person whose access token is in `HF_TOKEN`. `page` is
/// where they ask. The token goes to Hugging Face alone: a redirect to the
/// host that has the file doesn't take it along.
fn get_gated(url: &str, page: &str) -> Result<Box<dyn Read>, String> {
    let mut req = agent().get(url);
    let token = std::env::var("HF_TOKEN").unwrap_or_default();
    let token = token.trim();
    if !token.is_empty() && url.starts_with("https://huggingface.co/") {
        req = req.header("Authorization", &format!("Bearer {token}"));
    }
    req.call().map(body).map_err(|e| match e {
        ureq::Error::StatusCode(401 | 403) if token.is_empty() => format!(
            "the authors give this model only to people they approve. Ask for access at {page}, \
             then set HF_TOKEN to an access token of your own Hugging Face account"
        ),
        ureq::Error::StatusCode(401 | 403) => format!(
            "your Hugging Face account has no access to this model, or HF_TOKEN is not valid. Ask \
             for access at {page}"
        ),
        e => format!("{url}: {e}"),
    })
}

/// Open one file for reading: from a mirror source (a folder or URL with
/// the files by name) when there is one, else from where its authors
/// publish it.
fn open(source: &str, f: &FileEntry, gated: Option<&str>) -> Result<Box<dyn Read>, String> {
    let name = &f.name;
    if name.contains('/') || name.contains('\\') || name.starts_with('.') {
        return Err(format!("bad file name in catalogue: {name}"));
    }
    if source == DEFAULT_SOURCE {
        let url = f
            .url
            .as_deref()
            .ok_or_else(|| format!("{name}: no download address in the catalogue"))?;
        return match gated {
            Some(page) => get_gated(url, page),
            None => get(url),
        };
    }
    if is_url(source) {
        return get(&format!("{}/{name}", source.trim_end_matches('/')));
    }
    let p = Path::new(source).join(name);
    Ok(Box::new(
        std::fs::File::open(&p).map_err(|e| format!("{}: {e}", p.display()))?,
    ))
}

/// The built-in catalogue.
pub fn catalogue() -> Manifest {
    serde_json::from_str(CATALOGUE).expect("the built-in catalogue parses")
}

/// What `source` offers: the built-in catalogue for [`DEFAULT_SOURCE`]
/// and for mirrors without a `models.json` of their own.
pub fn manifest(source: &str) -> Result<Manifest, String> {
    if source == DEFAULT_SOURCE {
        return Ok(catalogue());
    }
    let mut text = String::new();
    let own = if is_url(source) {
        get(&format!("{}/models.json", source.trim_end_matches('/')))
            .ok()
            .and_then(|mut r| r.by_ref().take(1 << 20).read_to_string(&mut text).ok())
    } else {
        std::fs::File::open(Path::new(source).join("models.json"))
            .ok()
            .and_then(|f| f.take(1 << 20).read_to_string(&mut text).ok())
    };
    if own.is_none() {
        return Ok(catalogue());
    }
    let m: Manifest = serde_json::from_str(&text).map_err(|e| format!("models.json: {e}"))?;
    if !(1..=2).contains(&m.version) {
        return Err(format!(
            "models.json is version {}; this Patina reads versions 1 and 2",
            m.version
        ));
    }
    Ok(m)
}

/// Download `names` (when empty, every model that is open to all) from `source` into `dest`,
/// checking sizes and SHA-256 against the catalogue, and write each
/// model's card. Returns the models installed. Files land under a
/// temporary name and are renamed into place only when all of a model's
/// files check out; the card is written last, so a model appears only
/// when complete.
pub fn install(
    source: &str,
    dest: &Path,
    names: &[String],
    progress: &Progress,
) -> Result<Vec<Offer>, String> {
    let m = manifest(source)?;
    let chosen: Vec<Offer> = if names.is_empty() {
        let open = m.models.into_iter().filter(|o| o.gated.is_none());
        open.collect()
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
                download(source, f, offer.gated.as_deref(), &tmp, progress)?;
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
        if let Some(card) = &offer.card {
            let mut card = card.clone();
            // Record the checksum of the weights the card points at.
            if let Some(f) = offer
                .files
                .iter()
                .find(|f| Some(f.name.as_str()) == card["file"].as_str())
            {
                card["sha256"] = f.sha256.clone().into();
            }
            let path = dest.join(format!("{}.json", offer.name));
            let text = serde_json::to_string_pretty(&card).map_err(|e| e.to_string())?;
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        log::info!("installed model {} in {}", offer.name, dest.display());
    }
    Ok(chosen)
}

/// Download the `files` that `dest` does not hold yet from `source` (a folder
/// or a URL with the files by name), each checked against its size and
/// SHA-256 before it gets its name.
pub fn fetch_files(
    source: &str,
    dest: &Path,
    files: &[FileEntry],
    progress: &Progress,
) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    for f in files.iter().filter(|f| !has_file(dest, f)) {
        progress.set_message(format!("Downloading {}", f.name));
        let tmp = dest.join(format!(".{}.part", f.name));
        download(source, f, None, &tmp, progress)?;
        let path = dest.join(&f.name);
        std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// Whether `dest` holds `f`, by its size: it was checked in full when it
/// was downloaded.
pub fn has_file(dest: &Path, f: &FileEntry) -> bool {
    std::fs::metadata(dest.join(&f.name)).is_ok_and(|m| m.len() == f.size)
}

fn download(
    source: &str,
    f: &FileEntry,
    gated: Option<&str>,
    tmp: &Path,
    progress: &Progress,
) -> Result<(), String> {
    let mut r = open(source, f, gated)?;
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
            break Err(format!("{}: larger than the catalogue says", f.name));
        }
        if f.size > 8 << 20 && (n - k as u64) >> 23 != n >> 23 {
            progress.set_message(format!(
                "Downloading {} ({} of {} MB)",
                f.name,
                n >> 20,
                f.size >> 20
            ));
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
            Err(format!("{}: checksum does not match the catalogue", f.name))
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

    #[test]
    fn a_host_that_goes_quiet_is_given_up() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.onnx", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.read(&mut [0; 4096]);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nhalf");
            std::thread::sleep(std::time::Duration::from_secs(60));
        });
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            tell.send(get(&url).unwrap().read_to_end(&mut out).is_err())
        });
        let failed = told
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("still waiting for the rest");
        assert!(failed);
    }

    #[test]
    fn single_files_are_checked_and_not_fetched_twice() {
        let (src, dest) = (temp("files-src"), temp("files-dest"));
        std::fs::write(src.join("a.bin"), b"hello").unwrap();
        let mut f = FileEntry {
            name: "a.bin".into(),
            url: None,
            size: 5,
            sha256: sha256_file(&src.join("a.bin")).unwrap(),
        };
        let from = src.to_string_lossy();
        let get =
            |f: &FileEntry| fetch_files(&from, &dest, std::slice::from_ref(f), &Progress::new());
        std::fs::write(src.join("a.bin"), b"jello").unwrap();
        assert!(get(&f).unwrap_err().contains("checksum"));
        assert!(!has_file(&dest, &f));
        std::fs::write(src.join("a.bin"), b"hello").unwrap();
        get(&f).unwrap();
        assert!(has_file(&dest, &f));
        // There already: the source is not asked.
        std::fs::remove_file(src.join("a.bin")).unwrap();
        get(&f).unwrap();
        f.size = 6;
        assert!(get(&f).is_err());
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
                url: None,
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
                card: None,
                gated: None,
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
        assert!(cards[0].weights_path().is_file());
        // Unknown names are refused with what is on offer.
        let e = install(src.to_str().unwrap(), &dest, &["nope".into()], &p).unwrap_err();
        assert!(e.contains("tiny-stardist"), "{e}");
        std::fs::remove_dir_all(src).ok();
        std::fs::remove_dir_all(dest).ok();
    }

    #[test]
    fn the_catalogue_names_upstream_files_and_valid_cards() {
        let c = catalogue();
        assert_eq!(c.version, 2);
        for o in &c.models {
            let card: crate::ModelCard =
                serde_json::from_value(o.card.clone().expect("card")).expect("card parses");
            assert_eq!(card.name, o.name);
            let f = o
                .files
                .iter()
                .find(|f| f.name == card.file)
                .expect("weights listed");
            let url = f.url.as_deref().expect("url");
            // Weights come from their authors, never from Patina's repository.
            assert!(url.starts_with("https://"), "{url}");
            assert!(!url.contains("jim-bo/patina"), "{url}");
            assert_eq!(f.sha256.len(), 64);
        }
        let names: Vec<&str> = c.models.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "stardist-he",
                "kongnet-he",
                "stardist-fluo",
                "cellpose-sam",
                "dinov2-small",
                "uni2-h",
                "conch-v1.5"
            ]
        );
        // Those that need the authors' approval say so.
        let gated: Vec<&str> = c
            .models
            .iter()
            .filter(|o| o.gated.is_some())
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(gated, ["uni2-h", "conch-v1.5"]);
        // A folder without models.json is a mirror of the catalogue.
        let mirror = temp("mirror");
        assert_eq!(manifest(mirror.to_str().unwrap()).unwrap().models.len(), 7);
        std::fs::remove_dir_all(mirror).ok();
    }

    #[test]
    fn writes_the_card_from_the_catalogue() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let src = temp("src-card");
        let weights = src.join("tiny-stardist.onnx");
        std::fs::copy(fixtures.join("tiny-stardist.onnx"), &weights).unwrap();
        let card: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(fixtures.join("tiny-stardist.json")).unwrap(),
        )
        .unwrap();
        let m = Manifest {
            version: 2,
            models: vec![Offer {
                name: "tiny-stardist".into(),
                title: "Tiny".into(),
                licence: "CC0-1.0".into(),
                training_data_licence: String::new(),
                files: vec![FileEntry {
                    name: "tiny-stardist.onnx".into(),
                    url: None,
                    size: std::fs::metadata(&weights).unwrap().len(),
                    sha256: sha256_file(&weights).unwrap(),
                }],
                card: Some(card),
                gated: None,
            }],
        };
        std::fs::write(src.join("models.json"), serde_json::to_string(&m).unwrap()).unwrap();
        let dest = temp("dest-card");
        install(src.to_str().unwrap(), &dest, &[], &Progress::new()).unwrap();
        let cards = crate::find_models(std::slice::from_ref(&dest));
        assert_eq!(cards[0].name, "tiny-stardist");
        assert_eq!(
            cards[0].sha256.as_deref(),
            Some(m.models[0].files[0].sha256.as_str())
        );
        assert!(cards[0].weights_path().is_file());
        std::fs::remove_dir_all(src).ok();
        std::fs::remove_dir_all(dest).ok();
    }

    /// Asking for every model leaves out those each person needs their own
    /// approval for; asking for one by name does not.
    #[test]
    fn gated_models_are_installed_only_by_name() {
        let (src, dest) = (source(), temp("dest-gated"));
        let list = src.join("models.json");
        let mut m: Manifest =
            serde_json::from_str(&std::fs::read_to_string(&list).unwrap()).unwrap();
        m.models[0].gated = Some("https://example.org/ask".into());
        std::fs::write(&list, serde_json::to_string(&m).unwrap()).unwrap();
        let from = src.to_str().unwrap();
        let p = Progress::new();
        assert!(install(from, &dest, &[], &p).unwrap().is_empty());
        assert_eq!(crate::find_models(std::slice::from_ref(&dest)).len(), 0);
        let one = install(from, &dest, &["tiny-stardist".into()], &p).unwrap();
        assert_eq!(one.len(), 1);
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
