//! Local slide files for Patina.
//!
//! [`open`] picks a backend and returns it as a [`TileSource`]:
//!
//! * [`OmeZarrSlide`] for OME-Zarr folders (NGFF 0.1 to 0.5).
//! * [`OmeTiffSlide`] for OME-TIFF that is multichannel, not 8-bit, or
//!   striped rather than tiled: multiplex immunofluorescence (CyCIF, CODEX)
//!   and older Bio-Formats exports, which wsi-rs rejects or can only show as
//!   RGB.
//! * [`WsiSlide`], [wsi-rs](https://github.com/frames-sg/wsi-rs), for
//!   everything else, including tiled 8-bit RGB OME-TIFF. If wsi-rs fails on
//!   an OME-TIFF, the OME-TIFF reader is used instead.
//!
//! Slides at `s3://`, `gs://` and object-store `https://` URLs are streamed
//! rather than downloaded ([`stream`]): range requests through a disk block
//! cache, read with Patina's own TIFF and DICOM readers. TIFF, BigTIFF,
//! SVS, OME-TIFF, plain pyramidal TIFF, NDPI and DICOM WSI series ([`DicomSlide`],
//! an `s3://` folder per series as the Imaging Data Commons keeps them)
//! stream; other formats must be downloaded first. A slide whose URL has a
//! local copy is read from that instead ([`copies`]).
//!
//! The plan keeps an openslide-rs backend as a fallback behind a Cargo
//! feature if wsi-rs mis-reads a format; it is not written yet.

use std::path::Path;
use std::sync::Arc;

use patina_types::{PatinaError, Result, TileSource};

pub mod accounts;
pub mod copies;
pub mod crdc;
mod dicom;
pub mod hf;
mod jpeg2000;
pub mod locations;
pub mod near;
mod ome_tiff;
mod ome_zarr;
mod share;
pub mod sigv4;
pub mod source;
pub mod stream;
pub mod synapse;
mod tiff;
mod wsi;

pub use copies::CopySource;
pub use dicom::ann::{AnnotationGroup, BulkAnnotations, Measurement, read_annotations};
pub use dicom::{DicomSlide, is_dicom};
pub use ome_tiff::OmeTiffSlide;
pub use ome_zarr::OmeZarrSlide;
pub use source::{ByteSource, FileSource, MemorySource};
pub use stream::{HttpSource, is_account_url, is_aspera_url, is_stream_url, list_prefix};
pub use tiff::{Image, NdpiImage, RawTag, RawValue, SampleKind, Tiff};
pub use wsi::WsiSlide;

/// From now on, find a DICOM level's frames only when one of its tiles is
/// asked for. Finding them can mean reading the whole file; an app starts on
/// it when a slide opens, so that zooming in is quick, but a program that
/// opens many slides and reads little of each must not.
pub fn read_frames_on_demand() {
    dicom::ON_DEMAND.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// File extensions Patina can try to open, lower case. `zarr` is a folder.
pub fn supported_extensions() -> &'static [&'static str] {
    static EXTS: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
        let mut v = wsi_rs::BUILTIN_SLIDE_CANDIDATE_EXTENSIONS.to_vec();
        if !v.contains(&"btf") {
            v.push("btf");
        }
        v.push("zarr");
        v
    });
    &EXTS
}

/// Largest side (in pixels) of a stored smallest level that wsi-rs can zoom
/// out to comfortably without synthesized overview levels.
const MAX_WSI_OVERVIEW_SIDE: u64 = 2048;

/// Open a slide file with the default backend.
pub fn open(path: impl AsRef<Path>) -> Result<Arc<dyn TileSource>> {
    let path = path.as_ref();
    if let Some(url) = path.to_str().filter(|s| locations::is_location_url(s)) {
        return open_url(url);
    }
    if let Some(url) = path.to_str().filter(|s| is_stream_url(s)) {
        return open_url(url);
    }
    if !path.exists() {
        return Err(PatinaError::NotFound(path.display().to_string()));
    }
    if ome_zarr::is_zarr(path) {
        return Ok(Arc::new(OmeZarrSlide::open(path)?));
    }
    if ome_tiff::is_ome_tiff(path) {
        let ome = OmeTiffSlide::open(path)?;
        if ome.is_tiled_rgb()
            && ome.has_overview_for_wsi(MAX_WSI_OVERVIEW_SIDE)
            && let Ok(wsi) = WsiSlide::open(path)
            && wsi.info().levels.len() >= ome.stored_levels()
        {
            return Ok(Arc::new(wsi));
        }
        return Ok(Arc::new(ome));
    }
    // wsi-rs shows one channel of the first two, can't decode the third, and
    // shows the last with no levels.
    if (ome_tiff::is_fluorescence_qptiff(path)
        || ome_tiff::is_channel_pages(path)
        || ome_tiff::lacks_huffman_tables(path)
        || ome_tiff::is_one_image(path))
        && let Ok(slide) = OmeTiffSlide::open(path)
    {
        return Ok(Arc::new(slide));
    }
    match WsiSlide::open(path) {
        Ok(wsi) => {
            let needs_levels = wsi
                .info()
                .levels
                .last()
                .is_some_and(|l| l.width.max(l.height) > MAX_WSI_OVERVIEW_SIDE);
            if needs_levels
                && let Ok(ome) = OmeTiffSlide::open(path)
                && ome.info().levels.len() > wsi.info().levels.len()
            {
                return Ok(Arc::new(ome));
            }
            Ok(Arc::new(wsi))
        }
        Err(e) => {
            if let Ok(ome) = OmeTiffSlide::open(path) {
                return Ok(Arc::new(ome));
            }
            Err(damaged(path, e))
        }
    }
}

/// A TIFF-based file the reader gave up on is damaged or cut short, not
/// of an unknown format (N21: a truncated SVS said "unsupported format").
fn damaged(path: &Path, e: PatinaError) -> PatinaError {
    use std::io::Read;
    let mut head = [0u8; 4];
    let tiff = std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && matches!(&head, b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+");
    if !tiff {
        return e;
    }
    let size = std::fs::metadata(path).map_or(0, |m| m.len());
    PatinaError::Backend(format!(
        "{}: a TIFF-based slide that can't be read; the file may be damaged or truncated ({size} bytes). Copy it again from its source.",
        path.display()
    ))
}

/// Stream a slide that needs a person's own account ([`is_account_url`]) with
/// that person's token, for programs that serve several people. Nothing of it
/// is kept on disk. Whoever gets what this reads must have access themselves
/// ([`accounts::Site::check_access`]).
pub fn open_as(url: &str, account: hf::Account) -> Result<Arc<dyn TileSource>> {
    open_source(Arc::new(HttpSource::open_as(url, account)?))
}

/// Stream a slide from a URL (`s3://`, `gs://` or `https://`) without
/// downloading it. See [`stream`]. An `s3://` URL ending in `/` is a folder
/// holding one DICOM series (as the Imaging Data Commons keeps them): its
/// `.dcm` files are the pyramid levels and associated images.
pub fn open_url(url: &str) -> Result<Arc<dyn TileSource>> {
    if locations::is_location_url(url) {
        // A slide in a shared folder is a file; one in a bucket streams.
        if let locations::Resolved::File(p) = locations::resolve(url)? {
            return open(p);
        }
        return open_source(Arc::new(HttpSource::open(url)?));
    }
    if url.ends_with('/') {
        return open_dicom_folder(url);
    }
    let copy = copies::find(url).filter(|p| p.is_file());
    let src = open_source(Arc::new(CopySource::open_with(url, copy.as_deref())?));
    match (src, copy) {
        // A format that does not stream can still be read from its copy.
        (Err(PatinaError::Unsupported(_)), Some(file)) => open(file),
        (src, _) => src,
    }
}

/// Files of one DICOM series opened side by side.
pub(crate) const OPEN_AT_ONCE: usize = 24;

/// The URLs of a series' files: from its local copy when all of it is
/// there, else by listing the bucket.
fn series_files(url: &str) -> Result<Vec<String>> {
    let Some(dir) = copies::find(url).filter(|p| p.is_dir()) else {
        return list_prefix(url);
    };
    let mut files: Vec<String> = std::fs::read_dir(&dir)?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .map(|n| format!("{url}{n}"))
        .collect();
    files.sort();
    Ok(files)
}

/// Stream a DICOM series from a bucket folder, or read its local copy.
pub fn open_dicom_folder(url: &str) -> Result<Arc<dyn TileSource>> {
    let files: Vec<String> = series_files(url)?
        .into_iter()
        .filter(|u| u.to_lowercase().ends_with(".dcm"))
        .collect();
    if files.is_empty() {
        return Err(PatinaError::NotFound(format!("{url}: no .dcm files")));
    }
    // A multiplexed series can have hundreds of files; that many
    // connections at once stall.
    let mut sources: Vec<Arc<dyn ByteSource>> = Vec::with_capacity(files.len());
    for some in files.chunks(OPEN_AT_ONCE) {
        let opened = std::thread::scope(|s| {
            let handles: Vec<_> = some
                .iter()
                .map(|f| s.spawn(move || CopySource::open(f)))
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(PatinaError::Backend("open panicked".into())))
                        .map(|s| Arc::new(s) as Arc<dyn ByteSource>)
                })
                .collect::<Result<Vec<_>>>()
        })?;
        sources.extend(opened);
    }
    let name = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url)
        .to_owned();
    Ok(Arc::new(DicomSlide::open_sources(&name, sources)?))
}

/// Open a slide from any byte source with Patina's own TIFF reader.
pub fn open_source(src: Arc<dyn ByteSource>) -> Result<Arc<dyn TileSource>> {
    let head = src.read_at(0, src.len().min(132) as usize)?;
    if is_dicom(&head) {
        let name = src.name().to_owned();
        return Ok(Arc::new(DicomSlide::open_sources(&name, vec![src])?));
    }
    if !(head.starts_with(b"II") || head.starts_with(b"MM")) {
        return Err(PatinaError::Unsupported(format!(
            "{}: only TIFF-based slides (TIFF, SVS, OME-TIFF, NDPI) and DICOM can be streamed; download this one",
            src.location()
        )));
    }
    Ok(Arc::new(OmeTiffSlide::open_source(src)?))
}
