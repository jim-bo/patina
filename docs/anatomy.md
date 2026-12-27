# Outlining anatomy on CT

`patina anatomy` outlines organs, bones, muscles and vessels on a CT series: 117 structures, each with its volume. It saves them as a DICOM Segmentation, which Patina and other viewers show on the scan.

The outlines are drawn by a model and nobody has checked them. They are for research, not for diagnosis or treatment planning.

## Outline a series

```sh
patina anatomy path/to/dicom/folder --out anatomy.dcm
```

A series of the Imaging Data Commons can be named by its number there, `idc:<UUID>`, instead of a folder. If the folder has several CT series, the command lists them; choose one with `--series`.

It prints what it found:

```text
Liver                              1402.3 mL
Right kidney                        170.9 mL
Right rib 5                           2.2 mL  reaches the end of the scan
```

- **A structure that is not listed was not found.** That does not mean it is absent from the patient, or from the scan.
- **"Reaches the end of the scan"** marks a structure on the first or last slice. Part of it may lie outside the scan, so its volume may be too small.
- Volumes count voxels. They are not a clinical measurement.

To see the outlines, put the file in the folder with the scan and open the folder in Patina. They are listed under **Outlines stored with the scan** and start hidden, as outlines drawn by software alone do. [Radiology](radiology.md) describes the list.

| Option | What it does |
| --- | --- |
| `--fast` | Use the coarse network, with voxels of 3 mm instead of 1.5 mm. Many times faster, and small structures come out rough |
| `--series UID` | Which series, if there are several |
| `--step F` | How far each block the network looks at is from the next, as a share of its size. The default is 0.8, as in TotalSegmentator. 0.5 is nnU-Net's own, and takes longer |
| `--models DIR` | Where the networks are kept |

## The two networks

Both were trained by the authors of [TotalSegmentator](https://github.com/wasserth/TotalSegmentator) and know the same structures. Patina hosts neither: the first run downloads the one it needs from its authors and checks it against a fixed SHA-256.

| | Default | `--fast` |
| --- | --- | --- |
| Voxels | 1.5 mm | 3 mm |
| Download | 205 MB, [Hugging Face](https://huggingface.co/MIC-DKFZ/nnUNet_totalsegmentator-ct) | 242 MB, [GitHub](https://github.com/wasserth/TotalSegmentator) |
| Licence | CC BY 4.0 | Apache-2.0 |

If you publish results, cite [Wasserthal et al. 2023](https://doi.org/10.1148/ryai.230024) and [Isensee et al. 2021](https://doi.org/10.1038/s41592-020-01008-z). The authors call the default network preliminary.

For a computer without internet access, copy the authors' file there under the name `totalsegmentator-1.5mm.safetensors` (or `totalsegmentator-3mm.zip`) and set `PATINA_MODELS_URL` to its folder.

## What it needs

It runs on the processor. No graphics card and no Python are needed, and nothing about the scan leaves the computer.

RESULTS_TIME

## How close it is to the original

RESULTS_TEN

## What it refuses, and what it can't do

- **Only CT.** The networks learnt from nothing else.
- **A series with a missing slice, or two slices at one place,** is refused, because the outlines would be out of place. Several contrast phases stored as one series look like this.
- **Files that hold many slices each** (enhanced CT) are refused for now.
- **A tilted gantry is not corrected for.** The network sees the anatomy slanted, and may do worse.
- **What the model gets wrong, Patina gets wrong.** It can miss small structures, number vertebrae and ribs wrongly, and go astray around tumours, implants and earlier surgery.

## How it works

The networks are 3D U-Nets of the [nnU-Net](https://github.com/MIC-DKFZ/nnUNet) family. The series is brought to the network's voxel size, the network looks at it in overlapping blocks, and each voxel of the scan goes to the structure with the highest score.

Patina runs them with its own Rust code. Scores for 118 classes at every voxel would take tens of gigabytes, so they are never all kept. Blocks are joined as the network's 32 features, for one block's thickness of slices at a time, and scores are worked out for two slices at a time. This follows [Isensee et al. 2026](https://arxiv.org/abs/2611.27630) and does not change the result.
