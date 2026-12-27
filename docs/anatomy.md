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

On a cloud machine with 4 cores, ten CT series took 22 to 150 seconds each with the default network, and needed up to 5.4 GB of memory. The time grows with the size of the body region, not with the number of slices.

## How close it is to the original

On 27 December 2026 Patina and nnU-Net, the original Python program, outlined the same ten public CT series with the default network and the same settings. **At most 0.004% of voxels differed in any series.**

| Collection | Slices | Structures | Voxels that differ | Mean Dice | Lowest Dice |
| --- | --- | --- | --- | --- | --- |
| C4KC-KiTS | 257 | 66 | 0.0016% | 0.9998 | 0.9945 |
| CPTAC-PDA | 118 | 61 | 0.0022% | 0.9999 | 0.9979 |
| CPTAC-SAR, sagittal | 126 | 17 | 0.0004% | 0.9999 | 0.9998 |
| CPTAC-UCEC | 139 | 48 | 0.0039% | 0.9999 | 0.9979 |
| CT Colonography | 81 | 70 | 0.0024% | 0.9999 | 0.9997 |
| HCC-TACE-Seg | 89 | 58 | 0.0021% | 0.9999 | 0.9964 |
| LIDC-IDRI | 104 | 87 | 0.0025% | 0.9999 | 0.9995 |
| Pediatric-CT-SEG | 131 | 73 | 0.0024% | 0.9999 | 0.9991 |
| StageII-Colorectal-CT | 93 | 74 | 0.0018% | 0.9999 | 0.9989 |
| TCGA-LIHC, sagittal | 145 | 69 | 0.0027% | 0.9999 | 0.9992 |

Dice is 1 where two outlines are the same and 0 where they share nothing. The lowest values are structures of about a hundred voxels, where a single voxel changes the number.

The coarse network, checked on three of the series in the same way, differed in at most 0.01% of voxels, with a mean Dice of 0.9996. There nnU-Net was set to the interpolation Patina uses. TotalSegmentator's own `--fast` prepares the scan slightly differently, so expect small differences at the edges.

This shows that Patina does what the original does. It does not show that the outlines are right: they have not yet been compared with outlines drawn by people.

nnU-Net needed up to 14 GB for the same series. For the comparison its last step was split up to fit into 16 GB, which does not change its numbers.

## What it refuses, and what it can't do

- **Only CT.** The networks learnt from nothing else.
- **A series with a missing slice, or two slices at one place,** is refused, because the outlines would be out of place. Several contrast phases stored as one series look like this.
- **Files that hold many slices each** (enhanced CT) are refused for now.
- **A tilted gantry is not corrected for.** The network sees the anatomy slanted, and may do worse.
- **What the model gets wrong, Patina gets wrong.** It can miss small structures, number vertebrae and ribs wrongly, and go astray around tumours, implants and earlier surgery.

## How it works

The networks are 3D U-Nets of the [nnU-Net](https://github.com/MIC-DKFZ/nnUNet) family. The series is brought to the network's voxel size, the network looks at it in overlapping blocks, and each voxel of the scan goes to the structure with the highest score.

Patina runs them with its own Rust code. Scores for 118 classes at every voxel would take tens of gigabytes, so they are never all kept. Blocks are joined as the network's 32 features, for one block's thickness of slices at a time, and scores are worked out for two slices at a time. This follows [Isensee et al. 2026](https://arxiv.org/abs/2611.27630) and does not change the result.
