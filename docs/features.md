# Measuring outlines on CT

Patina measures a structure that is outlined on a CT series: its size, shape, attenuation and texture. These numbers are often called radiomic features. The outline can be a person's or a model's: [anatomy that Patina outlined](anatomy.md), masks and contours stored with the scan, or those a public collection has published.

The features are for research. They say nothing about whether a value is normal, and a wrong outline gives wrong numbers. Patina shows with each result who or what drew the outline and whether a person checked it.

## In the Mac app

1. Open a CT series that has outlines.
2. Under **Features**, below the list of outlines, press **Measure features…**, or choose **Analyze > Measure features…**
3. Choose the structure and the settings, and press **Measure**.

The volume, longest diameter, mean attenuation and standard deviation are listed beside the scan. **Save features…** writes all of the numbers as a table (CSV), one line for each. **Undo** takes back a run or **Remove features**. The numbers stay with the series, in `features` in Patina's settings folder. Measuring the same structure with the same settings again replaces them.

Agents use `features.measure`, `features.status` and `features.list`.

## On a server

For CT studies in a project's [DICOM archive](dicom-server.md), open the study in the browser and find **Measure features** on the **Look** card. You need the right to organise the project.

The numbers go into the project's [patient data](reference/clinical.md), where they stand beside age, stage and survival. There is one table for each structure, such as "Liver on CT: features", with a row for each series. [Add a measurement](reference/clinical.md#measured-numbers) there charts a number, sets it against another, and saves it with the patients. A row names the scan, the series, who or what drew the outline and whether a person checked it. Measuring a series again replaces its row. Remove a table as any other table of patient data.

**A whole project at once.** A [workflow](workflows.md#organ-volumes-and-features-ct) does this in the browser, on the scans whose outlines a person accepted. An agent does it with `measure_features` and no series, or a program with `POST /api/v1/projects/{p}/features`. Every CT series on which one of the structures is outlined becomes a job of its own, and the others are left out. Where a structure is in several files of outlines on one series, Patina does not guess: say which file, or `patina` for the outlines its model drew. `scan_features` gives the numbers of one series.

A scan without a Patient ID can't be measured into the patient data. Public scans that are streamed from where they are published can't be measured on the server yet: copy the study into the project first.

## What is measured

| Family | Features | Unit |
| --- | --- | --- |
| `shape` | Volume, surface, longest diameter, axes, sphericity and others | mm, mm², mm³ or none |
| `intensity` | Mean, spread, percentiles, skewness, entropy and others of the attenuation | HU, HU² or none |
| `glcm`, `glrlm`, `glszm`, `ngldm`, `ngtdm` | Texture: how grey levels lie beside each other | None |

| Settings | For | How |
| --- | --- | --- |
| **Any outline on CT** (`ct`) | Any organ, bone or lesion | Voxels of 1 mm; values from −1024 to 3071 HU; grey levels 25 HU wide; no filters |
| **A lung tumour on CT, with filters** (`lung-ct`) | Comparing with the [lung cancer study](cohorts.md) | Voxels of 1 mm; values from −1000 to 300 HU; grey levels 5 HU wide; Laplacian-of-Gaussian, Laws and Gabor filters too |

- **Compare like with like.** Texture depends on the scanner, the reconstruction kernel, the slice thickness and contrast material. A difference between two groups of scans may be a difference between two protocols.
- **Two volumes.** The volume here is measured on voxels of 1 mm, so it can differ from the one in the list of outlines: 924.6 against 925.2 mL for a liver, and by some percent for a small structure with thick slices.
- **Slices left out.** If the outline skips slices between its first and its last, Patina says how many. The volume may then be too small.
- **Refused:** an outline of fewer than 27 voxels of 1 mm, and a scan whose slices are unevenly spaced at the outline.

## How it is checked

The definitions are those of the Image Biomarker Standardisation Initiative ([Zwanenburg et al. 2020](https://doi.org/10.1148/radiol.2020191145)). Patina's features are tested against 360 of its reference values. That shows that the arithmetic is right. It does not show that a feature means anything for a disease.
