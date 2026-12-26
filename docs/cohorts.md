# Cohort studies: tumour features and survival

`patina cohort` asks whether what a CT shows of a tumour goes with how long patients live and with the immune cells in the tumour. It measures the outlined tumour on every patient's scan, puts the patients in two groups by those features, and compares the groups.

It is for research only. A group is a finding about a cohort, not a prognosis for a patient.

## Run the lung cancer study

```sh
patina cohort run cohorts/lung-ct-immune/study.toml --out lung-ct-immune
```

The study comes with Patina and uses public data only: 144 patients of the collection [NSCLC Radiogenomics](https://doi.org/10.7937/K9/TCIA.2017.7hs46erv), 117 of whom also have RNA sequencing. The scans are read from the Imaging Data Commons, about 100 MB each, and not kept. Measuring all 117, three at a time, took 4 minutes on a cloud machine with 4 cores and a fast connection. A second run takes about a minute, because the features are kept in `features.csv`.

Open `report.html` in the folder you named. `groups.csv`, `differences.csv` and `features.csv` hold the numbers behind it.

## How it works

The method is that of [Oh et al. 2025](https://doi.org/10.1016/j.csbj.2025.10.066), written from the paper.

1. **Measure.** Each tumour is resampled to 1 mm voxels. Attenuation is kept between −1000 and 300 HU and put in bins of 5 HU for texture. Patina measures 246 features: shape, intensity and texture, and intensity after Laws, Gabor and Laplacian-of-Gaussian filters.
2. **Link the features.** Features that follow tumour volume are left out. The others form a network, in which two features are linked if they still go together once all others are accounted for.
3. **Group the patients.** Two patients are alike if little has to change to turn one's features into the other's, where a change that moves along a link costs less. K-means then makes two groups.
4. **Compare.** Survival by Kaplan-Meier curves, the log-rank test and a hazard ratio; clinical variables by Fisher's exact test or Welch's t-test; immune cells from RNA.

The report also groups the same patients in other ways, by tumour volume alone for example, so you can see how much the finding rests on the method.

**Immune cells** are scored by the marker genes of [Danaher et al. 2017](https://doi.org/10.1186/s40425-017-0215-8). To estimate shares as CIBERSORT does, give a table of reference expression with `--signature`. CIBERSORT's own table, LM22, can't be passed on, so it does not come with Patina.

## What the lung cancer study shows

Run on 26 December 2026. **The survival result of the paper holds up. Its immune result does not.**

| | Paper | Patina |
| --- | --- | --- |
| Patients, low / high risk | 66 / 51 | 61 / 56 |
| Hazard ratio, high against low risk | 2.86 (1.51 to 5.40) | 2.59 (1.36 to 4.91) |
| Log-rank p, 2 groups | 0.0007 | 0.0026 |
| Log-rank p, 3 and 4 groups | 0.0050, 0.0082 | 0.0035, 0.0109 |
| T stage differs, p | 0.0010 | 0.0007 |
| Resting dendritic cells differ, p | 0.013 | 0.21 |
| Activated mast cells differ, p | 0.0046 | 0.36 |

Four things to know before building on it:

- **One feature does nearly all the work.** Features keep their units, as in the paper, so the one with the largest numbers decides: the variance after the Gabor filter, which measures how strongly attenuation rises and falls over distances of about 8 mm. Grouping by it alone gives almost the same groups (agreement 0.97) and a hazard ratio of 2.48. With every feature scaled alike, the difference in survival is no longer clear (p = 0.16).
- **It is not only size, but stage may explain part of it.** The groups still differ with tumour volume accounted for (hazard ratio 2.31, 1.14 to 4.66). With age, T stage and N stage accounted for it is 1.74 (0.89 to 3.42), which could be chance.
- **The features were chosen on these patients.** The study uses the 50 features the paper names, and the paper chose them on the same 117 patients. Patina's own network puts features together differently, and neither of its two largest parts separates survival (p = 0.87 and 0.48). A cohort that nobody has used yet would be the real test.
- **No immune cell type differs** once the number of types tested is accounted for: the lowest false-discovery rate is 0.33 by shares and 0.80 by marker genes. The paper did not correct for this.

The paper used 397 features and does not list them, so Patina's set can't be the same. The adjusted hazard ratios above were worked out separately with lifelines, not by `patina cohort`.

### Limits of the data

- A program drew the outlines, and two thoracic radiologists corrected and approved them. The files call the structure "Heart", "Tissue" or "Segmentation", but each holds the tumour.
- For 6 of the 117 patients, slices between the first and the last outlined slice have no outline. In one of them (R01-040) that is 71 slices, so it has more than one outlined part.
- Days to death are the collection's own number. For 16 of the 51 patients who died it doesn't match the collection's dates.
- Scanners, slice thickness and use of contrast vary, and the study does not correct for them.

## How the features were checked

The [Image Biomarker Standardisation Initiative](https://theibsi.github.io) publishes reference values that many teams agreed on. Patina matches all 360 that were checked: 153 on its digital phantom, 153 on its lung cancer CT, and 54 for the three kinds of filter. The digital phantom is checked with every change. For the others, fetch the phantom with `scripts/ibsi-phantoms.py`, which says how to run them.

## Your own study

A study is a folder with two files. Copy `cohorts/lung-ct-immune` and change them.

- **`patients.csv`** has a row for each patient. `patient`, `scan`, `outline`, `days` (followed) and `died` (0 or 1) are needed. `scan` is a folder of DICOM files or `idc:` and a series UUID; `outline` is a DICOM SEG or RTSTRUCT file or the same. If the outline file holds several structures, name the one to take in `structure`.
- **`study.toml`** says which columns to compare, where the gene expression is, and how to group. Leave `features` out to let the network choose them.

`patina cohort check study.toml` reads both and says what is wrong. Settings are made for CT of the lung; other organs and MRI need other ones, which can't be set yet. Patient data stays on your computer.
