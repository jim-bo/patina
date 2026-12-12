# Registration for overlays and synced panes

A registered overlay (a lens showing the adjacent H&E, or a pane that tracks
another section) is only as good as the alignment. This page records how
accurate alignment can be for each kind of slide pair, and what tools exist.

Most of this comes from the knowledge base's
[registration page](https://github.com/jim-bo/knowledge-claude/blob/main/domains/wsi-processing/wiki/pipeline_stages/registration.md),
which compiles the sources below.

## How accurate it can be

| Slide pair | Typical error | Source |
| --- | --- | --- |
| Cycles of one cyclic IF run (CyCIF, CODEX) | ASHLAR median local error 0.119 µm on a 9-cycle colon image (self-consistency, not ground truth) | Muhlich et al. 2022 ([paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC9525007/)) |
| Same section, H&E after IF (Orion) | Registered with ASHLAR and PALOM; error not reported | Lin et al. 2023 ([paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC10368530/)) |
| Same section, bleached and restained | Median landmark error 0.9 to 2.2 µm (HyReCo subsets) | Lotz et al. 2023 ([KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/wsi-processing/wiki/sources/lotz-2023-consecutive-restained-registration.md)) |
| Consecutive sections | Median 6.5 µm (HyReCo) and 24.1 µm (ANHIR) with the same pipeline | Lotz et al. 2023 |
| Non-consecutive H&E to IHC, same block | 90th-percentile error 60.1 µm for the ACROBAT 2022 winner, 123.3 µm for VALIS; two human annotators differed by 67.0 µm | Weitz et al. 2024 ([KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/wsi-processing/wiki/sources/weitz-2024-acrobat-registration-challenge.md)) |
| Serial sections, rigid only | Boundary Chamfer distance about 240 to 260 pixels after refinement | Trahearn et al. 2017 ([KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/wiki/papers/trahearn-2017-hyper-stain-inspector.md)) |

**What this means for the UI.** A cell is about 10 µm across. Same-section
and restained pairs can be overlaid cell for cell. Consecutive sections are
right to within one or two cells at best, and different cells are cut in
each section anyway. Non-consecutive pairs are right to within a region
(tens of cells). The lens and the pane header should show the expected
error, from the registration's own landmark error or a default for the pair
type, so users do not read cell-level co-expression into a region-level
alignment.

## Methods and tools

| Tool | Model | Notes | Licence and form |
| --- | --- | --- | --- |
| [ASHLAR](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/ashlar.md) | Translation per tile, every cycle to cycle 1 | For stitching and cycle alignment, not cross-modal; does not correct rotation or scale | Python, MCMICRO |
| [PALOM](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/palom.md) | Not compiled in the KB (the Orion paper only names it) | Used for same-section H&E to IF in Orion | Python |
| [VALIS](https://github.com/jim-bo/knowledge-claude/blob/main/domains/wsi-processing/wiki/sources/gatenbee-2023-valis-slide-registration.md) ([paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC10372014/)) | Rigid then non-rigid, no reference slide needed, any number of brightfield or IF slides | ANHIR rank 8 of 44; warps full-resolution slides to OME-TIFF and can warp annotations | Python |
| DeeperHistReg ([KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/wsi-processing/wiki/sources/wodzinski-2024-deeperhistreg-wsi-registration.md)) | Initial alignment then non-rigid | Writes pyramidal TIFF up to 200k x 200k; warps landmarks, shapes and masks | Python |
| Hyper-Stain Inspector | Rigid: boundary curvature matching, then point-set refinement on nuclei clusters and fat, then phase correlation | Feature-based on purpose: IHC stains share no intensity relationship, so mutual information was rejected | Research software |
| Scope2Screen's setup | Non-rigid B-spline, H&E to CyCIF | Done before viewing | Offline |
| QuPath interactive alignment, Warpy/ABBA | Manual affine; Warpy adds spline warps from Fiji | See [../qupath/extensions.md](../qupath/extensions.md) | Java |

## What Patina should do

1. **Transforms as data.** Store each registration as a transform from one
   slide's level-0 pixels to another's (or to a shared reference), in a
   project table with method, landmarks, error and author. Support affine
   (2x3 matrix) first, then a displacement field on a coarse grid for
   non-rigid. See [data-model.md](data-model.md#transforms).
2. **Import first.** Read affine matrices and landmark pairs from VALIS,
   PALOM, QuPath alignment and CSV, and displacement fields saved as OME-Zarr
   or images. This gives non-rigid overlays without writing a non-rigid solver.
3. **Landmarks in the UI.** In two synced panes, click matching points
   (three or more) to fit an affine transform by least squares; show the
   residual per landmark in microns. This is also how the error is measured.
4. **Automatic rigid and affine.** On low-resolution levels: tissue masks,
   then a coarse rigid fit (phase correlation or moments), then intensity
   refinement on a signal both slides share, such as haematoxylin (from
   colour deconvolution) against the DAPI nuclear channel for H&E to IF.
   ROSIE matches SIFT features between an enhanced CODEX nuclear image and
   greyscale H&E and fits a partial affine transform, falling back to the
   haematoxylin channel.
   Pure Rust, runs in seconds on thumbnails.
5. **Non-rigid in Rust** (decided 2026-12-12). Reimplement VALIS's approach
   locally in Rust rather than calling Python: VALIS is MIT licensed, so its
   method can be ported with credit. It depends on OpenCV, SimpleITK and
   PyTorch, so the port means writing the feature matching, rigid fit and
   non-rigid displacement field in Rust, checked against VALIS output on the
   same slide pairs.
6. **Test data.** `scripts/make-registration-pairs.py` builds small pairs
   from the public Orion CRC01 slide (same-section H&E and IF, the H&E
   already registered to the IF grid) by reading only the tiles it needs
   over HTTP, about 70 MB in total: a 2048 px full-resolution tile and the
   whole slide at 10.4 µm/px, each as H&E, 6-channel IF and an H&E warped by
   a known affine plus smooth non-rigid transform, with the transform and 40
   exact landmark pairs. Outputs go to `test-data/registration/` and are not
   committed (the Orion image licence is not stated). Larger options for
   later: ACROBAT (CC BY 4.0, 449 GiB, landmarks held by the challenge),
   ANHIR (CC BY-NC-SA, login, landmarks included) and HyReCo (restained and
   consecutive, about 740 GB, IEEE DataPort login).

## Patina

**Later, Phase 7 (Compare).** Import, landmarks and automatic rigid and
affine in Phase 7; non-rigid as a Rust port of VALIS's method.
