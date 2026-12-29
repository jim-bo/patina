# Outlining anatomy on CT

Patina outlines organs, bones, muscles and vessels on a CT series: up to 117 structures, each with its volume. It does so in the Mac app, on a server for everyone in a project, or from the command line.

The outlines are drawn by a model and nobody has checked them. They are for research, not for diagnosis or treatment planning.

Two [guided demos](guided-demos.md) show it on a public CT: one that goes well,
and one that is refused because a slice is missing.

## In the app

1. Open a CT series and press **Outline anatomy…** above it, or choose **Analyze > Outline anatomy…**
2. Choose **Fine** or **Fast**, and press **Outline anatomy**. The first time, the model is downloaded from its authors.
3. Go on working. The progress is at the bottom left, with **Cancel**.

![The outlined anatomy on a CT, with the volume of each structure](img/anatomy.png)

*Venous phase CT of the abdomen, StageII-Colorectal-CT-001, from the NCI Imaging Data Commons (CC BY 4.0).*

The structures are then listed beside the scan, with their volumes. They start hidden, because all of them at once would bury the scan. Tick one to show it, tick a group to show all of it, or click a name to go to the slice that shows most of it.

- **"≥" before a volume** marks a structure that reaches the first or last slice. Part of it may lie outside the scan.
- **Undo** takes back a run or **Remove**. A new run replaces the last one, and Undo brings that back too.
- **Save volumes…** writes a table (CSV). **Save outlines…** writes a DICOM Segmentation, which other programs read. That file names the patient as the scan does.

The outlines stay with the series: they are there the next time you open it. Patina keeps them in `outlines` in its settings folder, not beside the scan, and each file names the patient as the scan does.

To get more than the volume of a structure, see [Measuring outlines on CT](features.md).

Agents use `anatomy.outline`, `anatomy.status` and `anatomy.volumes`.

## On a server

For CT studies in a project's [DICOM archive](dicom-server.md), the server does the work, so a laptop or a phone will do.

1. Open the study in the browser. On the **Look** card, find **Outline anatomy**.
2. Choose the detail and press **Outline anatomy**. You need the right to organise the project.
3. Wait, or close the page: the job goes on, with **Stop** while it runs.

The structures then appear under **Outlines stored with the scan**, with their volumes, for everyone in the project. They start hidden. **Save volumes** writes the same table as the Mac app, and **Remove…** takes the outlines away for everyone. A new run replaces the last one. There is no Undo here: outline the scan again to have them back.

The outlines are stored in the scan's own study as a DICOM Segmentation, so 3D Slicer and other DICOMweb viewers find them too.

**A whole project at once.** A [workflow](workflows.md#organ-volumes-and-features-ct) does this in the browser and has a person check each scan. An agent does it with `outline_anatomy` and no series, or a program with `POST /api/v1/projects/{p}/anatomy`. Each CT series is a job of its own. Series outlined before are left out, and so are those with fewer than 10 slices. A series that can't be outlined, such as one with a slice missing, fails with the reason and the others go on. `list_anatomy` says which are done and `anatomy_volumes` gives the volumes of one. Jobs run one after another unless the server has more [analysis workers](server.md), and each needs about 6 GB of memory.

On a server where analysis is for administrators only, so is this. Public scans that are streamed from where they are published can't be outlined on the server yet: copy the study into the project first.

## From the command line

`patina anatomy` does the same and saves a DICOM Segmentation, which Patina and other viewers show on the scan.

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

To see the outlines, put the file in the folder with the scan and open the folder in Patina. They are listed as above.

| Option | What it does |
| --- | --- |
| `--fast` | Use the coarse network, with voxels of 3 mm instead of 1.5 mm. Many times faster, and small structures come out rough |
| `--series UID` | Which series, if there are several |
| `--step F` | How far each block the network looks at is from the next, as a share of its size. The default is 0.8, as in TotalSegmentator. 0.5 is nnU-Net's own, and takes longer |
| `--device D` | `gpu`, `cpu`, or `best`, the default: a graphics card if there is one that can, else the processor |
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

No graphics card and no Python are needed, and nothing about the scan leaves the computer.

**On the processor.** On a cloud machine with 4 cores, ten CT series took 22 to 150 seconds each with the default network, and needed up to 5.4 GB of memory. A Mac with an M4 Pro took 5 to 38 seconds, with up to 7 GB. The time grows with the size of the body region, not with the number of slices.

**On a graphics card.** Patina uses one by itself if the computer has one, through Vulkan on Linux and Windows and Metal on a Mac. The same ten series took 2 to 9 seconds each on a Mac with an M4 Pro (20 graphics cores), and 8 to 14 seconds on an NVIDIA L4. If the card can't be used, or the scan doesn't fit in its memory, Patina works on the processor instead; `--device gpu` gives the reason as an error.

Before each run Patina has the card work out two small networks and compares the numbers with the processor's. A card or driver that calculates wrongly gives no error, and wrong outlines can look right.

On 28 December 2026 we timed both on that Mac, one run of each series, on the default network:

| Collection | Slices | Card | Processor | Voxels that differ |
| --- | --- | --- | --- | --- |
| C4KC-KiTS | 257 | 4.8 s | 16.8 s | 0.0012% |
| CPTAC-PDA | 118 | 4.5 s | 16.6 s | 0.0018% |
| CPTAC-SAR, sagittal | 126 | 8.8 s | 38.0 s | 0.0003% |
| CPTAC-UCEC | 139 | 4.5 s | 16.8 s | 0.0025% |
| CT Colonography | 81 | 7.8 s | 35.5 s | 0.0019% |
| HCC-TACE-Seg | 89 | 7.1 s | 19.1 s | 0.0017% |
| LIDC-IDRI | 104 | 7.9 s | 34.1 s | 0.0020% |
| Pediatric-CT-SEG | 131 | 2.0 s | 4.8 s | 0.0029% |
| StageII-Colorectal-CT | 93 | 7.9 s | 32.8 s | 0.0014% |
| TCGA-LIHC, sagittal | 145 | 8.1 s | 32.6 s | 0.0020% |
| **All ten** | | **63 s** | **247 s** | |

With `--fast`, HCC-TACE-Seg took 2.5 s on the card and 4.7 s on the processor. A run on the card needed up to 7.7 GB of the Mac's memory, which its processor and card share; on the NVIDIA L4 it took up to 5 GB of the card's own. The Mac was doing some work of its own at the time, so single numbers may be a few seconds off. The times on the L4 and on the cloud machine are up to 2 seconds too long, because the program then waited that long at its end. [One script](https://github.com/jim-bo/patina/blob/main/scripts/time-anatomy-mac.sh) repeats the timing on any Mac.

No other cards have been tried.

A server or container without a display may have an NVIDIA driver that does not offer Vulkan. It did on Google Cloud after we named another of the driver's own libraries in a file, and set `VK_DRIVER_FILES` to its path:

```json
{
  "file_format_version": "1.0.1",
  "ICD": { "library_path": "/usr/local/nvidia/lib64/libEGL_nvidia.so.0", "api_version": "1.4.312" }
}
```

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

This shows that Patina does what the original does, not that the outlines are right. For that, see [the comparison with outlines people checked](#how-close-it-is-to-outlines-people-checked).

**On a graphics card** the numbers are kept in 16 bits, as nnU-Net does there too, so a voxel between two structures can go either way. Against Patina on the processor, at most 0.003% of voxels differed in any of the ten series, on the NVIDIA L4 and on the Mac alike.

nnU-Net needed up to 14 GB for the same series. For the comparison its last step was split up to fit into 16 GB, which does not change its numbers.

## How close it is to outlines people checked

On 27 December 2026 Patina outlined the 109 CT scans that the makers of TotalSegmentator keep apart for testing, with the default network, on the processor. The network was [not trained on them](https://huggingface.co/MIC-DKFZ/nnUNet_totalsegmentator-ct). **The mean Dice over the 117 structures was 0.903**, counting each structure in the scans that show it. The network's makers report 0.9035 for the same scans.

The reference is not drawn by hand alone. For the dataset's first version, models made most of the first outlines, and [physicians checked and corrected them](https://pmc.ncbi.nlm.nih.gov/articles/PMC10546353/). Outlines drawn from nothing could agree less.

| Structures | Mean Dice | Lowest | Surface within 3 mm | Volume off by |
| --- | --- | --- | --- | --- |
| 10 muscles | 0.95 | Iliopsoas, left, 0.93 | 99% | 1.2% |
| Liver, spleen, kidneys, stomach, heart, brain | 0.94 | Kidney, left, 0.92 | 95% | 0.9% |
| 5 lobes of the lungs | 0.94 | Right upper lobe, 0.88 | 95% | 0.9% |
| 24 ribs | 0.93 | Rib 4, left, 0.89 | 98% | 1.6% |
| 14 other bones and cartilage | 0.92 | Skull, 0.77 | 97% | 1.3% |
| 16 vessels, and the left atrial appendage | 0.89 | Portal and splenic vein, 0.84 | 97% | 3.0% |
| Oesophagus, duodenum, small bowel, colon | 0.88 | Duodenum, 0.83 | 93% | 3.3% |
| 25 vertebrae | 0.88 | L6, 0 (one person had it) | 93% | 1.0% |
| 9 small or thin organs, such as pancreas and adrenal glands | 0.88 | Prostate, 0.80 | 94% | 3.3% |
| Kidney cysts | 0.53 | Left, 0.50 | 64% | 27% |

"Surface within 3 mm" is the share of both outlines' edges that lie within 3 mm of the other. "Volume off by" is the middle value: half of the structures are closer, half are further off.

**Where it fails:**

- **Children.** The mean Dice was 0.82 in the 20 scans of people under 18, and 0.93 in the 89 others. Many of the children's scans are small and show structures only in part.
- **An unusual number of vertebrae.** In the one person with a sixth lumbar vertebra, all seven vertebrae from T12 to L6 got the number of the one above. Over all scans, 19 of 1,247 vertebrae got another's number, in 6 scans. So did 10 of 1,577 ribs, in 5 scans. Those under 1 ml are not counted.
- **Kidney cysts** are missed, or drawn where there are none. In one scan most of a large left kidney was called a cyst.
- **The edge of the scan.** A structure that is cut off, such as part of the skull, may be missed or misnamed.
- **Structures that aren't there.** 21 times Patina drew more than 1 ml of something the reference does not have.

The dataset holds each scan at 1.5 mm, which is the network's own voxel size. Scans with thick slices may do worse. We have not measured the coarse network, `--fast`, in this way: we don't know if it was trained on some of these scans.

The scans are the [TotalSegmentator CT dataset 3.0.0](https://doi.org/10.5281/zenodo.22688904) (CC BY 4.0), written as DICOM for this test.

## What it refuses, and what it can't do

- **Only CT.** The networks learnt from nothing else.
- **A series with a missing slice, or two slices at one place,** is refused, because the outlines would be out of place. Several contrast phases stored as one series look like this.
- **Files that hold many slices each** (enhanced CT) are refused for now.
- **A tilted gantry is not corrected for.** The network sees the anatomy slanted, and may do worse.
- **What the model gets wrong, Patina gets wrong.** It can miss small structures, number vertebrae and ribs wrongly, and go astray around tumours, implants and earlier surgery. [How often](#how-close-it-is-to-outlines-people-checked).

## How it works

The networks are 3D U-Nets of the [nnU-Net](https://github.com/MIC-DKFZ/nnUNet) family. The series is brought to the network's voxel size, the network looks at it in overlapping blocks, and each voxel of the scan goes to the structure with the highest score.

Patina runs them with its own Rust code. Scores for 118 classes at every voxel would take tens of gigabytes, so they are never all kept. Blocks are joined as the network's 32 features, for one block's thickness of slices at a time, and scores are worked out for two slices at a time. This follows [Isensee et al. 2026](https://arxiv.org/abs/2611.27630) and does not change the result.

On a graphics card the whole of this happens on the card: the scan goes there and only the outlines come back. The convolutions use Winograd's method, as on the processor.

We also ran the 1.5 mm network with the Rust library Burn (0.22), and with PyTorch 2.7, on the same NVIDIA L4 on 27 December 2026. This is the time for one block of 192 × 192 × 192 voxels, once the program has started:

| | Time |
| --- | --- |
| PyTorch, CUDA, 16 bits | 0.31 s |
| PyTorch, CUDA, 32 bits | 0.57 s |
| **Patina, Vulkan, 16 bits** | **0.65 s** |
| Burn, CUDA, 16 bits | 3.2 s |

Burn's time includes bringing the features back from the card, about 0.3 s.
