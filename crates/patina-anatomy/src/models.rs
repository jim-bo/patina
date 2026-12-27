//! The networks as their authors publish them. Patina hosts neither: each is
//! fetched from its authors' own address the first time it is used, and
//! checked against the size and SHA-256 kept here.

use std::path::{Path, PathBuf};

use candle_core::{DType, Device};
use patina_analysis::fetch::{FileEntry, fetch_files};
use patina_core::analysis::Progress;

use crate::engine::Plan;
use crate::net::{Net, Weights};

/// A network and where it is found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Model {
    pub name: &'static str,
    /// What outlines made by it name as their origin.
    pub title: &'static str,
    pub version: &'static str,
    pub licence: &'static str,
    /// Where its authors describe it.
    pub source: &'static str,
    pub plan: Plan,
    /// The file's name in the model folder, and its size.
    file: (&'static str, u64),
    download: Download,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Download {
    url: &'static str,
    size: u64,
    sha256: &'static str,
    /// Where the weights are, when the download is an archive.
    member: Option<&'static str>,
}

/// The default: voxels of 1.5 mm.
pub const FINE: Model = Model {
    name: "totalsegmentator-1.5mm",
    title: "TotalSegmentator 1.5 mm (Dataset839)",
    version: "80fc0597",
    licence: "CC BY 4.0",
    source: "https://huggingface.co/MIC-DKFZ/nnUNet_totalsegmentator-ct",
    plan: Plan {
        voxel_mm: 1.5,
        block: [192, 192, 192],
        range: [-1003.0, 1597.0],
        mean: -38.738_318_301_620_79,
        deviation: 528.479_256_697_036_8,
    },
    file: ("totalsegmentator-1.5mm.safetensors", 205_135_085),
    download: Download {
        url: "https://huggingface.co/MIC-DKFZ/nnUNet_totalsegmentator-ct/resolve/80fc0597a41457c9897a12f7ef952b48fa433f2d/Dataset839_TotalSegmentator_single_model/nnUNetTrainer__nnUNetPlans_torchres__3d_fullres/fold_all/checkpoint_final.safetensors",
        size: 205_135_085,
        sha256: "7a648050cd4e1b34cfd2d45f498035333f796bf1f54a02e28c31a53811187b95",
        member: None,
    },
};

/// Quick and coarse: voxels of 3 mm.
pub const COARSE: Model = Model {
    name: "totalsegmentator-3mm",
    title: "TotalSegmentator 3 mm (Dataset836)",
    version: "3.0.0",
    licence: "Apache-2.0",
    source: "https://github.com/wasserth/TotalSegmentator",
    plan: Plan {
        voxel_mm: 3.0,
        block: [112, 112, 128],
        range: [-1003.0, 1548.0],
        mean: -54.691_300_674_563_59,
        deviation: 491.023_585_467_849_2,
    },
    file: ("totalsegmentator-3mm.pth", 161_632_005),
    download: Download {
        url: "https://github.com/wasserth/TotalSegmentator/releases/download/v3.0.0-weights/Dataset836_TotalSegmentator_total_3mm_1559subj.zip",
        size: 242_248_414,
        sha256: "45574e4573b1c1f1430c4b6f02e84d78f2443a2999027ba8bf1991fa972f6477",
        member: Some(
            "Dataset836_TotalSegmentator_total_3mm_1559subj/nnUNetTrainer_4000epochs_NoMirroring__nnUNetPlans__3d_fullres/fold_0/checkpoint_final.pth",
        ),
    },
};

impl Model {
    /// Whether the folder `dir` has its weights.
    pub fn is_in(&self, dir: &Path) -> bool {
        let (name, size) = self.file;
        std::fs::metadata(dir.join(name)).is_ok_and(|m| m.len() == size)
    }

    /// Bytes to download when it has not.
    pub fn download_size(&self) -> u64 {
        self.download.size
    }

    /// The file of weights in the folder `dir`, fetched there if it is not
    /// yet. `source` is [`patina_analysis::fetch::DEFAULT_SOURCE`], or a
    /// folder or address that has the authors' file.
    pub fn file(&self, dir: &Path, source: &str, progress: &Progress) -> Result<PathBuf, String> {
        let (name, size) = self.file;
        let path = dir.join(name);
        if self.is_in(dir) {
            return Ok(path);
        }
        let d = &self.download;
        let archive = d.member.map(|_| format!("{}.zip", self.name));
        let entry = FileEntry {
            name: archive.clone().unwrap_or_else(|| name.to_owned()),
            url: Some(d.url.to_owned()),
            size: d.size,
            sha256: d.sha256.to_owned(),
        };
        fetch_files(source, dir, &[entry], progress)?;
        if let (Some(archive), Some(member)) = (archive, d.member) {
            let archive = dir.join(archive);
            unpack(&archive, member, &path, size)
                .map_err(|e| format!("{}: {e}", archive.display()))?;
            std::fs::remove_file(&archive).ok();
        }
        Ok(path)
    }

    /// Build the network from its file of weights.
    pub fn load(&self, path: &Path) -> Result<Net, String> {
        let bad = |e: String| format!("{}: {e}", path.display());
        Net::new(weights(path).map_err(bad)?).map_err(bad)
    }
}

/// Take one file out of an archive.
fn unpack(archive: &Path, member: &str, to: &Path, size: u64) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let file = std::io::BufReader::new(file);
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut from = zip.by_name(member).map_err(|e| e.to_string())?;
    let part = to.with_extension("part");
    let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let n = std::io::copy(&mut from, &mut out).map_err(|e| e.to_string())?;
    if n != size {
        std::fs::remove_file(&part).ok();
        return Err(format!("{member} is {n} bytes, not {size}"));
    }
    std::fs::rename(&part, to).map_err(|e| e.to_string())
}

/// Read nnU-Net's weights from a safetensors file or a PyTorch checkpoint.
fn weights(path: &Path) -> Result<Weights, String> {
    let tensors: Vec<_> = if path.extension().is_some_and(|e| e == "safetensors") {
        candle_core::safetensors::load(path, &Device::Cpu)
            .map_err(|e| e.to_string())?
            .into_iter()
            .collect()
    } else {
        candle_core::pickle::read_all_with_key(path, Some("network_weights"))
            .map_err(|e| e.to_string())?
    };
    tensors
        .into_iter()
        // Copies of the encoder and of each layer, and a note of nnU-Net's.
        .filter(|(name, _)| {
            !name.starts_with("__")
                && !name.starts_with("decoder.encoder.")
                && !name.contains(".all_modules.")
        })
        .map(|(name, t)| {
            let shape = t.dims().to_vec();
            let values = t
                .to_dtype(DType::F32)
                .and_then(|t| t.flatten_all()?.to_vec1())
                .map_err(|e| format!("{name}: {e}"))?;
            Ok((name, (shape, values)))
        })
        .collect()
}
