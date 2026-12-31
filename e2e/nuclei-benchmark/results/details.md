# All the scores: nuclei on H&E

<!-- Made by report.py from the tables in this folder. Change that, not this page. -->

[The results in short](README.md) are what we stand behind. This page has everything we measured.

Run on 30 and 31 December 2026 by an AI agent working on Patina, on GitHub's machines without a graphics card.
No pathologist has checked it. [The benchmark](../README.md) says what the images, runs and rules are.

**F1** joins two shares in one number: how many labelled nuclei were found, and how many outlines were a
labelled nucleus. 1 is perfect. The brackets hold the
95% range: how far the score would move with other patients, or other images, of the same kind.

**\*** The method had seen these images or may have: it was trained on them, a setting was
chosen on some, or the same patients may be in its training images. **Don't use a starred score to say that one method is better than another.**

## Centres within 3 µm

| Method | Run | Pan-Cancer-Nuclei-Seg (14 TCGA studies) | PUMA (melanoma) | NuCLS (breast cancer) | OCELOT (six cancers) | PanNuke fold 3 (19 tissues) | NuInsSeg (23 organs) | CellBinDB (lung, ovary, pancreas) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Cellpose-SAM | Original program | 0.84 (0.83 to 0.84)\* | 0.93 (0.92 to 0.93) | 0.79 (0.78 to 0.81)\* | 0.81 (0.80 to 0.82)\* | 0.83 (0.81 to 0.84)\* | 0.85 (0.84 to 0.86)\* | 0.91 (0.90 to 0.91) |
| Cellpose-SAM | Patina, same settings | 0.84 (0.83 to 0.84)\* | 0.93 (0.92 to 0.93) | 0.79 (0.78 to 0.81)\* | 0.81 (0.80 to 0.82)\* | 0.83 (0.81 to 0.84)\* | 0.85 (0.84 to 0.87)\* | 0.91 (0.90 to 0.91) |
| Cellpose-SAM | Patina as shipped | 0.84 (0.84 to 0.85)\* | 0.91 (0.91 to 0.92) | 0.80 (0.79 to 0.81)\* | 0.81 (0.80 to 0.82)\* | 0.82 (0.80 to 0.84)\* | 0.84 (0.82 to 0.85)\* | 0.89 (0.88 to 0.90) |
| StarDist | Original program | 0.70 (0.69 to 0.71) | 0.88 (0.87 to 0.89)\* | 0.78 (0.77 to 0.80) | 0.77 (0.75 to 0.78) | 0.73 (0.71 to 0.74) | 0.57 (0.54 to 0.61) | 0.76 (0.75 to 0.77) |
| StarDist | Patina, same settings | 0.70 (0.69 to 0.71) | 0.87 (0.86 to 0.87)\* | 0.81 (0.80 to 0.82) | 0.76 (0.74 to 0.77) | 0.69 (0.68 to 0.71) | 0.55 (0.52 to 0.59) | 0.73 (0.72 to 0.74) |
| StarDist | Patina as shipped | 0.82 (0.81 to 0.82) | 0.91 (0.90 to 0.91)\* | 0.83 (0.82 to 0.85) | 0.79 (0.77 to 0.80) | 0.78 (0.76 to 0.79) | 0.64 (0.61 to 0.67) | 0.81 (0.81 to 0.82) |
| KongNet | Original program | 0.79 (0.79 to 0.80)\* | 0.87 (0.86 to 0.88) | 0.76 (0.75 to 0.77)\* | 0.78 (0.77 to 0.79)\* | 0.83 (0.82 to 0.84)\* | 0.60 (0.57 to 0.63) | 0.73 (0.70 to 0.77) |
| KongNet | Original, with "all nuclei" | 0.82 (0.82 to 0.83)\* | 0.89 (0.89 to 0.90) | 0.73 (0.72 to 0.75)\* | 0.78 (0.77 to 0.79)\* | 0.82 (0.81 to 0.83)\* | 0.73 (0.71 to 0.75) | 0.87 (0.86 to 0.88) |
| KongNet | Patina as shipped | 0.79 (0.78 to 0.80)\* | 0.87 (0.86 to 0.88) | 0.76 (0.75 to 0.77)\* | 0.79 (0.78 to 0.80)\* | 0.83 (0.82 to 0.84)\* | 0.60 (0.57 to 0.64) | 0.73 (0.69 to 0.77) |
| Nuclei by threshold | Patina as shipped | 0.46 (0.44 to 0.48) | 0.27 (0.22 to 0.32) | 0.38 (0.33 to 0.42) | 0.47 (0.43 to 0.50) | 0.41 (0.38 to 0.44) | 0.00 (0.00 to 0.01) | 0.31 (0.28 to 0.35) |

CellBinDB's 99 images seem to come from three slides, one for each tissue, so its narrow ranges say little about other slides.
NuInsSeg states no pixel size, and its nuclei look larger than 0.25 µm per pixel would make them, so all methods may do
better there than this says.

The authors of KongNet report F1 0.84 for finding nuclei by their centres, over all folds of PanNuke. The fold here gives 0.83. What the authors of the other two report on H&E is not in this comparison yet.

## Outlines that overlap by at least half

A stricter rule. NuCLS has boxes for many nuclei and OCELOT only points, so it can't be used there.

| Method | Run | Pan-Cancer-Nuclei-Seg (14 TCGA studies) | PUMA (melanoma) | PanNuke fold 3 (19 tissues) | NuInsSeg (23 organs) | CellBinDB (lung, ovary, pancreas) |
| --- | --- | --- | --- | --- | --- | --- |
| Cellpose-SAM | Original program | 0.76 (0.76 to 0.77)\* | 0.90 (0.89 to 0.91) | 0.78 (0.76 to 0.80)\* | 0.80 (0.78 to 0.82)\* | 0.84 (0.83 to 0.86) |
| Cellpose-SAM | Patina, same settings | 0.76 (0.76 to 0.77)\* | 0.90 (0.89 to 0.91) | 0.78 (0.76 to 0.80)\* | 0.80 (0.78 to 0.82)\* | 0.84 (0.83 to 0.86) |
| Cellpose-SAM | Patina as shipped | 0.76 (0.75 to 0.77)\* | 0.88 (0.87 to 0.89) | 0.77 (0.74 to 0.78)\* | 0.79 (0.76 to 0.81)\* | 0.81 (0.80 to 0.83) |
| StarDist | Original program | 0.67 (0.66 to 0.68) | 0.86 (0.85 to 0.87)\* | 0.71 (0.69 to 0.72) | 0.51 (0.48 to 0.54) | 0.73 (0.72 to 0.74) |
| StarDist | Patina, same settings | 0.67 (0.66 to 0.68) | 0.85 (0.84 to 0.86)\* | 0.68 (0.66 to 0.69) | 0.49 (0.45 to 0.52) | 0.70 (0.69 to 0.71) |
| StarDist | Patina as shipped | 0.76 (0.75 to 0.76) | 0.88 (0.87 to 0.88)\* | 0.74 (0.72 to 0.75) | 0.55 (0.51 to 0.58) | 0.77 (0.76 to 0.78) |
| KongNet | Original program | 0.65 (0.64 to 0.66)\* | 0.80 (0.78 to 0.81) | 0.73 (0.71 to 0.74)\* | 0.42 (0.38 to 0.45) | 0.58 (0.53 to 0.62) |
| KongNet | Original, with "all nuclei" | 0.69 (0.68 to 0.70)\* | 0.85 (0.85 to 0.86) | 0.73 (0.71 to 0.74)\* | 0.60 (0.57 to 0.62) | 0.73 (0.72 to 0.75) |
| KongNet | Patina as shipped | 0.65 (0.64 to 0.66)\* | 0.81 (0.79 to 0.82) | 0.73 (0.71 to 0.75)\* | 0.47 (0.42 to 0.50) | 0.58 (0.54 to 0.62) |
| Nuclei by threshold | Patina as shipped | 0.35 (0.33 to 0.36) | 0.16 (0.13 to 0.20) | 0.30 (0.27 to 0.33) | 0.00 (0.00 to 0.00) | 0.19 (0.16 to 0.21) |

## Found and right, for Patina as shipped

"Found" is the share of labelled nuclei that got an outline, and "right" the share of outlines that were a
labelled nucleus, by centre.

| Method | PUMA (melanoma) | NuCLS (breast cancer) | OCELOT (six cancers) | Pan-Cancer-Nuclei-Seg (14 TCGA studies) | PanNuke fold 3 (19 tissues) | NuInsSeg (23 organs) | CellBinDB (lung, ovary, pancreas) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Cellpose-SAM | 86% found, 97% right | 85% found, 76% right | 77% found, 85% right | 77% found, 94% right | 78% found, 87% right | 76% found, 93% right | 82% found, 98% right |
| StarDist | 89% found, 93% right | 88% found, 79% right | 79% found, 79% right | 75% found, 90% right | 70% found, 86% right | 55% found, 77% right | 69% found, 98% right |
| KongNet | 80% found, 96% right | 80% found, 72% right | 76% found, 82% right | 69% found, 92% right | 78% found, 88% right | 45% found, 92% right | 58% found, 97% right |
| Nuclei by threshold | 17% found, 72% right | 28% found, 58% right | 35% found, 71% right | 32% found, 81% right | 28% found, 75% right | under 1% found, 10% right | 19% found, 89% right |

## How far a count is off, for Patina as shipped

Outlines for every 100 labelled nuclei. 100 is the right number, though some of the outlines may be wrong ones. F1 doesn't show
this. A method can count too many in one tissue and too few in another, so **don't compare counts
between tissues, or use them as true numbers, without counting some fields of your own slides by hand.**

| Images | Cellpose-SAM | StarDist | KongNet | Nuclei by threshold |
| --- | --- | --- | --- | --- |
| PUMA (melanoma) | 89 | 96 | 83 | 23 |
| NuCLS (breast cancer) | 112 | 111 | 111 | 48 |
| OCELOT (six cancers) | 91 | 101 | 92 | 49 |
| Pan-Cancer-Nuclei-Seg (14 TCGA studies) | 82 | 84 | 75 | 39 |
| PanNuke fold 3 (19 tissues) | 90 | 81 | 88 | 38 |
| NuInsSeg (23 organs) | 82 | 71 | 49 | 2 |
| CellBinDB, lung | 85 | 72 | 76 | 11 |
| CellBinDB, ovary | 87 | 72 | 60 | 26 |
| CellBinDB, pancreas | 76 | 68 | 42 | 26 |

We don't know that people marked every nucleus. In NuCLS all three networks are above 100, which can also mean missing labels. In OCELOT, too, some nuclei have no mark.

## Does Patina give what the original gives?

F1 of Patina against the original at the same settings: over all nuclei, then without those within 8 µm of the
image's edge.

| Images | Cellpose-SAM | StarDist | KongNet |
| --- | --- | --- | --- |
| PUMA (melanoma) | 1.000, 1.000 | 0.981, 0.996 | 0.861, 0.867 |
| NuCLS (breast cancer) | 1.000, 1.000 | 0.941, 0.988 | 0.852, 0.906 |
| OCELOT (six cancers) | 1.000, 1.000 | 0.971, 0.992 | 0.859, 0.873 |
| Pan-Cancer-Nuclei-Seg (14 TCGA studies) | 1.000, 1.000 | 1.000, 1.000 | 0.992, 0.997 |
| PanNuke fold 3 (19 tissues) | 0.999, 0.999 | 0.940, 0.993 | 0.992, 0.996 |
| NuInsSeg (23 organs) | 0.999, 0.999 | 0.948, 0.990 | 0.783, 0.835 |
| CellBinDB (lung, ovary, pancreas) | 1.000, 1.000 | 0.959, 0.997 | 0.993, 0.998 |
| TCGA fields (29 cancers, no labels) | 0.999, 0.999 | 0.969, 0.997 | 0.890, 0.930 |

- **Cellpose-SAM: yes.** Scores against people's labels are the same.
- **StarDist: yes, except at the edge of an image.** Patina mirrors the image there and then drops the nuclei whose
  centre falls on the edge, and StarDist doesn't mirror. Such nuclei are few on a slide and many on a small image,
  where Patina's F1 at the original's settings is up to 3 percentage points lower.
- **KongNet: yes where an image is one piece for the network** (PanNuke, CellBinDB, Pan-Cancer-Nuclei-Seg). Larger images are cut into pieces, and the
  network's answer depends on where the cuts are, in the authors' program too. Scores against people's labels
  are close all the same, except on NuInsSeg, where Patina's outlines score higher.

The edge of the image was [issue 996](https://github.com/jim-bo/patina/issues/996), fixed on 30 December 2026. These tables
are from before that, except Pan-Cancer-Nuclei-Seg, where StarDist is now the same to 0.9999; the scores since are in the [manual](../../../docs/analysis.md#does-it-match-stardist-in-python).

## Seconds for one PUMA image, about 0.05 mm²

| Method | Original program | Patina, same settings | Patina as shipped |
| --- | --- | --- | --- |
| Cellpose-SAM | 159.2 | 155.4 | 55.1 |
| StarDist | 1.1 | 6.9 | 7.0 |
| KongNet | 9.6 | 12.7 | 12.7 |
| Nuclei by threshold |  |  | 0.1 |

The middle value, on four processor cores. Machines differ, so read it as "about".

## PUMA by part, Patina as shipped

| Part | Images | Labelled nuclei | Cellpose-SAM | StarDist | KongNet | Nuclei by threshold |
| --- | --- | --- | --- | --- | --- | --- |
| metastatic | 50 | 25078 | 0.91 (0.91 to 0.92) | 0.91 (0.90 to 0.91) | 0.87 (0.86 to 0.89) | 0.27 (0.20 to 0.34) |
| primary | 50 | 23305 | 0.91 (0.91 to 0.92) | 0.91 (0.90 to 0.92) | 0.87 (0.85 to 0.88) | 0.27 (0.20 to 0.35) |

## By cancer, Patina as shipped

F1 with its range, then the share of marked nuclei that were found. That share doesn't suffer from nuclei people left
unmarked. A cancer with fewer than 15 patients in a set has too few so far.

| Cancer | Set | People | Images | Cellpose-SAM | StarDist | KongNet | Nuclei by threshold |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Bladder, urothelial carcinoma | Pan-Cancer | 73 patients | 93 | 0.85 (0.82 to 0.87), 77% | 0.83 (0.80 to 0.86), 77% | 0.83 (0.80 to 0.86), 75% | 0.59 (0.54 to 0.64), 46% |
| Brain, glioblastoma | Pan-Cancer | 75 patients | 92 | 0.89 (0.87 to 0.90), 84% | 0.84 (0.83 to 0.86), 77% | 0.79 (0.76 to 0.82), 67% | 0.61 (0.56 to 0.67), 48% |
| Breast, carcinoma | Pan-Cancer | 94 patients | 98 | 0.84 (0.82 to 0.86), 75% | 0.83 (0.81 to 0.85), 76% | 0.81 (0.79 to 0.83), 72% | 0.51 (0.45 to 0.57), 37% |
| Cervix, adenocarcinoma (too few so far) | Pan-Cancer | 11 patients | 13 | 0.86 (0.84 to 0.89), 81% | 0.84 (0.81 to 0.87), 78% | 0.83 (0.77 to 0.86), 76% | 0.37 (0.21 to 0.59), 24% |
| Cervix, not stated (too few so far) | Pan-Cancer | 1 patients | 2 | 0.85 (0.85 to 0.85), 82% | 0.83 (0.83 to 0.83), 82% | 0.83 (0.83 to 0.83), 77% | 0.12 (0.12 to 0.12), 7% |
| Cervix, other carcinoma (too few so far) | Pan-Cancer | 2 patients | 2 | 0.90 (0.90 to 0.90), 87% | 0.89 (0.88 to 0.89), 85% | 0.89 (0.85 to 0.93), 84% | 0.09 (0.03 to 0.16), 5% |
| Cervix, squamous cell carcinoma | Pan-Cancer | 71 patients | 83 | 0.87 (0.85 to 0.88), 80% | 0.85 (0.83 to 0.86), 78% | 0.81 (0.78 to 0.83), 71% | 0.43 (0.36 to 0.50), 29% |
| Colon, adenocarcinoma | Pan-Cancer | 83 patients | 94 | 0.80 (0.77 to 0.82), 71% | 0.75 (0.73 to 0.78), 65% | 0.73 (0.70 to 0.76), 61% | 0.25 (0.19 to 0.33), 15% |
| Endometrium, endometrioid carcinoma | Pan-Cancer | 65 patients | 73 | 0.85 (0.83 to 0.87), 79% | 0.83 (0.81 to 0.85), 78% | 0.81 (0.78 to 0.83), 72% | 0.42 (0.35 to 0.48), 28% |
| Endometrium, other carcinoma (too few so far) | Pan-Cancer | 2 patients | 2 | 0.86 (0.84 to 0.86), 78% | 0.81 (0.81 to 0.82), 76% | 0.87 (0.62 to 0.91), 79% | 0.51 (0.50 to 0.51), 37% |
| Endometrium, serous carcinoma | Pan-Cancer | 20 patients | 25 | 0.85 (0.81 to 0.89), 80% | 0.83 (0.79 to 0.86), 79% | 0.80 (0.74 to 0.84), 71% | 0.36 (0.24 to 0.48), 24% |
| Eye, melanoma | Pan-Cancer | 50 patients | 89 | 0.83 (0.81 to 0.86), 78% | 0.79 (0.76 to 0.82), 75% | 0.76 (0.70 to 0.81), 65% | 0.49 (0.40 to 0.56), 36% |
| Lung, adenocarcinoma | Pan-Cancer | 78 patients | 93 | 0.82 (0.81 to 0.84), 73% | 0.79 (0.77 to 0.81), 73% | 0.77 (0.75 to 0.79), 67% | 0.46 (0.40 to 0.52), 33% |
| Lung, squamous cell carcinoma | Pan-Cancer | 89 patients | 100 | 0.85 (0.84 to 0.86), 78% | 0.82 (0.81 to 0.84), 75% | 0.80 (0.77 to 0.82), 69% | 0.43 (0.37 to 0.49), 30% |
| Pancreas, adenocarcinoma | Pan-Cancer | 68 patients | 94 | 0.85 (0.83 to 0.87), 76% | 0.84 (0.83 to 0.86), 77% | 0.81 (0.79 to 0.84), 71% | 0.56 (0.50 to 0.61), 42% |
| Pancreas, neuroendocrine carcinoma (too few so far) | Pan-Cancer | 2 patients | 3 | 0.82 (0.25 to 0.86), 78% | 0.80 (0.44 to 0.84), 76% | 0.75 (0.60 to 0.77), 74% | 0.31 (0.25 to 0.32), 20% |
| Prostate, adenocarcinoma | Pan-Cancer | 76 patients | 88 | 0.86 (0.84 to 0.88), 78% | 0.85 (0.84 to 0.86), 79% | 0.84 (0.82 to 0.85), 76% | 0.49 (0.43 to 0.54), 35% |
| Rectum, adenocarcinoma | Pan-Cancer | 71 patients | 90 | 0.84 (0.81 to 0.85), 76% | 0.79 (0.76 to 0.81), 70% | 0.75 (0.71 to 0.78), 64% | 0.33 (0.26 to 0.39), 21% |
| Skin, melanoma | Pan-Cancer | 82 patients | 97 | 0.84 (0.83 to 0.86), 76% | 0.80 (0.77 to 0.83), 73% | 0.79 (0.76 to 0.83), 69% | 0.48 (0.42 to 0.54), 34% |
| Stomach, adenocarcinoma | Pan-Cancer | 86 patients | 99 | 0.83 (0.82 to 0.85), 75% | 0.83 (0.81 to 0.85), 76% | 0.79 (0.77 to 0.81), 69% | 0.51 (0.46 to 0.56), 37% |
| Skin, melanoma | PUMA | 100 cases | 100 | 0.91 (0.91 to 0.92), 86% | 0.91 (0.90 to 0.91), 89% | 0.87 (0.86 to 0.88), 80% | 0.27 (0.22 to 0.32), 17% |
| Breast, carcinoma | NuCLS | 122 patients | 356 | 0.80 (0.79 to 0.81), 85% | 0.83 (0.82 to 0.85), 88% | 0.76 (0.75 to 0.77), 80% | 0.38 (0.33 to 0.42), 28% |
| Bladder, urothelial carcinoma | OCELOT | 25 patients | 64 | 0.81 (0.78 to 0.83), 80% | 0.76 (0.69 to 0.80), 81% | 0.78 (0.75 to 0.81), 76% | 0.43 (0.36 to 0.50), 34% |
| Endometrium, endometrioid carcinoma | OCELOT | 39 patients | 89 | 0.78 (0.75 to 0.81), 73% | 0.76 (0.73 to 0.78), 74% | 0.75 (0.72 to 0.78), 71% | 0.31 (0.24 to 0.37), 20% |
| Endometrium, serous carcinoma (too few so far) | OCELOT | 13 patients | 32 | 0.77 (0.70 to 0.82), 71% | 0.74 (0.65 to 0.79), 70% | 0.75 (0.67 to 0.79), 70% | 0.42 (0.28 to 0.55), 29% |
| Head and neck, squamous cell carcinoma | OCELOT | 20 patients | 44 | 0.80 (0.77 to 0.82), 78% | 0.77 (0.73 to 0.80), 76% | 0.76 (0.73 to 0.78), 72% | 0.44 (0.33 to 0.55), 31% |
| Kidney, chromophobe carcinoma | OCELOT | 41 patients | 95 | 0.83 (0.80 to 0.85), 76% | 0.85 (0.83 to 0.87), 85% | 0.85 (0.84 to 0.87), 82% | 0.68 (0.60 to 0.75), 61% |
| Kidney, clear cell carcinoma | OCELOT | 19 patients | 50 | 0.87 (0.85 to 0.89), 83% | 0.83 (0.80 to 0.86), 83% | 0.80 (0.77 to 0.83), 73% | 0.59 (0.44 to 0.70), 47% |
| Kidney, papillary carcinoma (too few so far) | OCELOT | 12 patients | 30 | 0.86 (0.81 to 0.89), 82% | 0.85 (0.81 to 0.88), 85% | 0.84 (0.80 to 0.87), 79% | 0.42 (0.30 to 0.53), 29% |
| Prostate, adenocarcinoma | OCELOT | 15 patients | 40 | 0.82 (0.80 to 0.84), 78% | 0.81 (0.79 to 0.83), 83% | 0.81 (0.79 to 0.83), 81% | 0.43 (0.33 to 0.53), 32% |
| Stomach, adenocarcinoma | OCELOT | 26 patients | 60 | 0.82 (0.79 to 0.84), 81% | 0.79 (0.77 to 0.81), 83% | 0.80 (0.77 to 0.82), 84% | 0.59 (0.53 to 0.64), 48% |

The original programs on the same images:

| Cancer | Set | People | Images | Cellpose-SAM | StarDist | KongNet | Nuclei by threshold |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Bladder, urothelial carcinoma | Pan-Cancer | 73 patients | 93 | 0.84 (0.81 to 0.86), 75% | 0.72 (0.68 to 0.76), 58% | 0.83 (0.80 to 0.86), 75% |  |
| Brain, glioblastoma | Pan-Cancer | 75 patients | 92 | 0.87 (0.85 to 0.89), 80% | 0.75 (0.73 to 0.77), 62% | 0.79 (0.76 to 0.82), 68% |  |
| Breast, carcinoma | Pan-Cancer | 94 patients | 98 | 0.83 (0.81 to 0.85), 73% | 0.72 (0.70 to 0.75), 58% | 0.81 (0.79 to 0.84), 72% |  |
| Cervix, adenocarcinoma (too few so far) | Pan-Cancer | 11 patients | 13 | 0.85 (0.83 to 0.89), 80% | 0.66 (0.62 to 0.73), 51% | 0.83 (0.78 to 0.87), 77% |  |
| Cervix, not stated (too few so far) | Pan-Cancer | 1 patients | 2 | 0.87 (0.87 to 0.87), 84% | 0.80 (0.80 to 0.80), 72% | 0.84 (0.84 to 0.84), 79% |  |
| Cervix, other carcinoma (too few so far) | Pan-Cancer | 2 patients | 2 | 0.89 (0.86 to 0.93), 85% | 0.80 (0.79 to 0.82), 69% | 0.89 (0.84 to 0.94), 85% |  |
| Cervix, squamous cell carcinoma | Pan-Cancer | 71 patients | 83 | 0.86 (0.84 to 0.88), 79% | 0.74 (0.72 to 0.76), 60% | 0.81 (0.78 to 0.83), 72% |  |
| Colon, adenocarcinoma | Pan-Cancer | 83 patients | 94 | 0.80 (0.78 to 0.82), 70% | 0.59 (0.55 to 0.63), 43% | 0.73 (0.70 to 0.76), 61% |  |
| Endometrium, endometrioid carcinoma | Pan-Cancer | 65 patients | 73 | 0.84 (0.82 to 0.87), 77% | 0.70 (0.66 to 0.73), 55% | 0.81 (0.79 to 0.83), 73% |  |
| Endometrium, other carcinoma (too few so far) | Pan-Cancer | 2 patients | 2 | 0.76 (0.43 to 0.81), 63% | 0.62 (0.59 to 0.71), 44% | 0.87 (0.62 to 0.91), 79% |  |
| Endometrium, serous carcinoma | Pan-Cancer | 20 patients | 25 | 0.85 (0.81 to 0.89), 80% | 0.70 (0.64 to 0.75), 56% | 0.80 (0.74 to 0.84), 71% |  |
| Eye, melanoma | Pan-Cancer | 50 patients | 89 | 0.83 (0.80 to 0.86), 76% | 0.69 (0.64 to 0.73), 56% | 0.76 (0.70 to 0.81), 66% |  |
| Lung, adenocarcinoma | Pan-Cancer | 78 patients | 93 | 0.81 (0.79 to 0.83), 71% | 0.69 (0.66 to 0.72), 55% | 0.77 (0.75 to 0.79), 68% |  |
| Lung, squamous cell carcinoma | Pan-Cancer | 89 patients | 100 | 0.85 (0.83 to 0.86), 77% | 0.72 (0.69 to 0.74), 57% | 0.80 (0.77 to 0.82), 69% |  |
| Pancreas, adenocarcinoma | Pan-Cancer | 68 patients | 94 | 0.85 (0.83 to 0.86), 75% | 0.76 (0.73 to 0.78), 62% | 0.81 (0.79 to 0.84), 72% |  |
| Pancreas, neuroendocrine carcinoma (too few so far) | Pan-Cancer | 2 patients | 3 | 0.81 (0.25 to 0.86), 76% | 0.63 (0.25 to 0.67), 48% | 0.75 (0.60 to 0.77), 74% |  |
| Prostate, adenocarcinoma | Pan-Cancer | 76 patients | 88 | 0.84 (0.82 to 0.86), 75% | 0.74 (0.71 to 0.76), 59% | 0.84 (0.82 to 0.85), 77% |  |
| Rectum, adenocarcinoma | Pan-Cancer | 71 patients | 90 | 0.82 (0.79 to 0.84), 74% | 0.63 (0.60 to 0.67), 48% | 0.75 (0.72 to 0.79), 65% |  |
| Skin, melanoma | Pan-Cancer | 82 patients | 97 | 0.84 (0.82 to 0.86), 75% | 0.69 (0.66 to 0.72), 54% | 0.80 (0.76 to 0.83), 70% |  |
| Stomach, adenocarcinoma | Pan-Cancer | 86 patients | 99 | 0.83 (0.81 to 0.84), 74% | 0.72 (0.69 to 0.74), 57% | 0.79 (0.77 to 0.82), 70% |  |
| Skin, melanoma | PUMA | 100 cases | 100 | 0.93 (0.92 to 0.93), 89% | 0.88 (0.87 to 0.89), 80% | 0.87 (0.86 to 0.88), 80% |  |
| Breast, carcinoma | NuCLS | 122 patients | 356 | 0.79 (0.78 to 0.81), 87% | 0.78 (0.77 to 0.80), 77% | 0.76 (0.75 to 0.77), 78% |  |
| Bladder, urothelial carcinoma | OCELOT | 25 patients | 64 | 0.80 (0.77 to 0.83), 82% | 0.77 (0.74 to 0.79), 71% | 0.77 (0.74 to 0.80), 75% |  |
| Endometrium, endometrioid carcinoma | OCELOT | 39 patients | 89 | 0.78 (0.75 to 0.81), 75% | 0.71 (0.67 to 0.75), 61% | 0.74 (0.71 to 0.77), 70% |  |
| Endometrium, serous carcinoma (too few so far) | OCELOT | 13 patients | 32 | 0.77 (0.70 to 0.82), 72% | 0.70 (0.60 to 0.76), 59% | 0.73 (0.66 to 0.78), 69% |  |
| Head and neck, squamous cell carcinoma | OCELOT | 20 patients | 44 | 0.80 (0.77 to 0.83), 79% | 0.73 (0.68 to 0.77), 63% | 0.75 (0.71 to 0.77), 70% |  |
| Kidney, chromophobe carcinoma | OCELOT | 41 patients | 95 | 0.83 (0.81 to 0.85), 77% | 0.85 (0.84 to 0.87), 80% | 0.84 (0.83 to 0.86), 81% |  |
| Kidney, clear cell carcinoma | OCELOT | 19 patients | 50 | 0.87 (0.85 to 0.88), 84% | 0.82 (0.78 to 0.85), 74% | 0.79 (0.76 to 0.82), 72% |  |
| Kidney, papillary carcinoma (too few so far) | OCELOT | 12 patients | 30 | 0.87 (0.82 to 0.90), 85% | 0.84 (0.77 to 0.88), 77% | 0.84 (0.80 to 0.87), 79% |  |
| Prostate, adenocarcinoma | OCELOT | 15 patients | 40 | 0.82 (0.80 to 0.84), 81% | 0.79 (0.77 to 0.81), 74% | 0.81 (0.79 to 0.83), 81% |  |
| Stomach, adenocarcinoma | OCELOT | 26 patients | 60 | 0.82 (0.79 to 0.84), 82% | 0.78 (0.74 to 0.81), 72% | 0.79 (0.76 to 0.81), 83% |  |

**OCELOT's marks are not complete.** In 17 of its 497 images each of the three networks found more than 2.5 times as many nuclei as
are marked. We looked at six of these: many nuclei that are plain to see, in muscle, stroma and vessels, have no mark. Without the 17 no cancer's
F1 moves by more than 0.02, so they stay in. It is also why images with few marked nuclei score so low: the number of marks explains 47% of the
difference in F1 between images, but 1% of the difference in the share found.

## CellBinDB by tissue, Patina as shipped

| Part | Images | Labelled nuclei | Cellpose-SAM | StarDist | KongNet | Nuclei by threshold |
| --- | --- | --- | --- | --- | --- | --- |
| Lung | 34 | 2377 | 0.89 (0.88 to 0.91) | 0.81 (0.80 to 0.82) | 0.83 (0.80 to 0.86) | 0.17 (0.13 to 0.22) |
| Ovarian | 33 | 2545 | 0.91 (0.90 to 0.93) | 0.83 (0.81 to 0.84) | 0.73 (0.67 to 0.78) | 0.38 (0.34 to 0.42) |
| Pancreas | 32 | 2121 | 0.86 (0.84 to 0.88) | 0.80 (0.78 to 0.82) | 0.59 (0.51 to 0.66) | 0.37 (0.31 to 0.43) |

The original programs on the same images:

| Part | Images | Labelled nuclei | Cellpose-SAM | StarDist | KongNet | Nuclei by threshold |
| --- | --- | --- | --- | --- | --- | --- |
| Lung | 34 | 2377 | 0.91 (0.90 to 0.92) | 0.76 (0.75 to 0.78) | 0.83 (0.80 to 0.86) |  |
| Ovarian | 33 | 2545 | 0.93 (0.91 to 0.94) | 0.75 (0.74 to 0.77) | 0.74 (0.67 to 0.79) |  |
| Pancreas | 32 | 2121 | 0.87 (0.85 to 0.89) | 0.75 (0.73 to 0.77) | 0.59 (0.51 to 0.67) |  |

## PanNuke by tissue, Patina as shipped

20 images each, so the ranges are wide. Cellpose-SAM learned from these images, and KongNet perhaps from the same patients.

| Part | Images | Labelled nuclei | Cellpose-SAM | StarDist | KongNet | Nuclei by threshold |
| --- | --- | --- | --- | --- | --- | --- |
| Adrenal Gland | 20 | 260 | 0.82 (0.76 to 0.87) | 0.74 (0.68 to 0.79) | 0.84 (0.79 to 0.88) | 0.54 (0.34 to 0.68) |
| Bile Duct | 20 | 433 | 0.85 (0.79 to 0.89) | 0.80 (0.74 to 0.83) | 0.86 (0.83 to 0.89) | 0.47 (0.38 to 0.57) |
| Bladder | 20 | 406 | 0.68 (0.41 to 0.88) | 0.79 (0.70 to 0.84) | 0.85 (0.81 to 0.88) | 0.51 (0.39 to 0.61) |
| Breast | 20 | 578 | 0.86 (0.83 to 0.88) | 0.80 (0.77 to 0.83) | 0.85 (0.83 to 0.87) | 0.45 (0.37 to 0.56) |
| Cervix | 20 | 482 | 0.85 (0.82 to 0.88) | 0.79 (0.77 to 0.82) | 0.83 (0.79 to 0.87) | 0.33 (0.17 to 0.50) |
| Colon | 20 | 442 | 0.83 (0.75 to 0.87) | 0.72 (0.61 to 0.78) | 0.83 (0.74 to 0.88) | 0.43 (0.27 to 0.57) |
| Esophagus | 20 | 564 | 0.79 (0.76 to 0.82) | 0.75 (0.72 to 0.78) | 0.84 (0.81 to 0.86) | 0.31 (0.21 to 0.41) |
| Head & Neck | 20 | 391 | 0.83 (0.79 to 0.86) | 0.76 (0.71 to 0.80) | 0.82 (0.77 to 0.87) | 0.25 (0.12 to 0.43) |
| Kidney | 20 | 480 | 0.85 (0.82 to 0.87) | 0.80 (0.68 to 0.84) | 0.82 (0.78 to 0.87) | 0.45 (0.32 to 0.69) |
| Liver | 20 | 576 | 0.85 (0.82 to 0.87) | 0.82 (0.79 to 0.85) | 0.85 (0.83 to 0.87) | 0.65 (0.57 to 0.70) |
| Lung | 20 | 920 | 0.80 (0.77 to 0.83) | 0.77 (0.74 to 0.79) | 0.79 (0.76 to 0.82) | 0.46 (0.38 to 0.51) |
| Ovarian | 20 | 510 | 0.80 (0.77 to 0.83) | 0.72 (0.68 to 0.76) | 0.79 (0.76 to 0.82) | 0.33 (0.21 to 0.45) |
| Pancreatic | 20 | 550 | 0.84 (0.81 to 0.86) | 0.78 (0.74 to 0.82) | 0.80 (0.77 to 0.83) | 0.43 (0.33 to 0.56) |
| Prostate | 20 | 419 | 0.85 (0.81 to 0.88) | 0.76 (0.70 to 0.81) | 0.84 (0.80 to 0.87) | 0.46 (0.33 to 0.59) |
| Skin | 20 | 734 | 0.81 (0.75 to 0.86) | 0.74 (0.68 to 0.79) | 0.84 (0.79 to 0.88) | 0.15 (0.08 to 0.25) |
| Stomach | 20 | 698 | 0.84 (0.80 to 0.87) | 0.80 (0.77 to 0.83) | 0.84 (0.80 to 0.86) | 0.54 (0.41 to 0.65) |
| Testis | 20 | 437 | 0.87 (0.84 to 0.89) | 0.76 (0.70 to 0.79) | 0.83 (0.80 to 0.85) | 0.38 (0.28 to 0.49) |
| Thyroid | 20 | 445 | 0.86 (0.81 to 0.89) | 0.80 (0.76 to 0.83) | 0.85 (0.81 to 0.89) | 0.46 (0.33 to 0.57) |
| Uterus | 20 | 1074 | 0.83 (0.78 to 0.86) | 0.79 (0.75 to 0.82) | 0.81 (0.78 to 0.84) | 0.25 (0.15 to 0.38) |

## KongNet's types of nuclei by organ

How many of the nuclei it found got the type people gave them, of five types, and F1 for finding them. PanNuke fold 3, 50 images for each organ or
all there are. Patients aren't named and may be among those it learned from, so no organ has a score to lean on.

| Organ | Images | Right type | F1, any type |
| --- | --- | --- | --- |
| Adrenal gland | 50 | 83% (77% to 88%) | 0.84 (0.81 to 0.86) |
| Bile duct | 50 | 78% (70% to 85%) | 0.84 (0.81 to 0.86) |
| Bladder | 50 | 91% (87% to 95%) | 0.85 (0.83 to 0.87) |
| Breast | 50 | 92% (90% to 94%) | 0.85 (0.83 to 0.87) |
| Cervix | 50 | 86% (80% to 92%) | 0.86 (0.84 to 0.87) |
| Colon | 50 | 89% (85% to 92%) | 0.76 (0.70 to 0.81) |
| Head and neck | 50 | 89% (84% to 93%) | 0.83 (0.79 to 0.86) |
| Kidney | 41 | 84% (75% to 90%) | 0.83 (0.81 to 0.86) |
| Liver | 50 | 87% (82% to 92%) | 0.87 (0.85 to 0.88) |
| Lung | 50 | 77% (72% to 82%) | 0.79 (0.77 to 0.81) |
| Oesophagus | 50 | 91% (87% to 94%) | 0.83 (0.80 to 0.85) |
| Ovary | 50 | 91% (85% to 94%) | 0.83 (0.81 to 0.85) |
| Pancreas | 28 | 74% (63% to 84%) | 0.81 (0.79 to 0.84) |
| Prostate | 50 | 92% (89% to 95%) | 0.84 (0.83 to 0.86) |
| Skin | 41 | 79% (71% to 86%) | 0.85 (0.82 to 0.87) |
| Stomach | 48 | 88% (83% to 92%) | 0.85 (0.83 to 0.87) |
| Testis | 50 | 84% (79% to 89%) | 0.85 (0.82 to 0.87) |
| Thyroid | 50 | 79% (70% to 86%) | 0.85 (0.82 to 0.87) |
| Uterus | 50 | 89% (86% to 92%) | 0.81 (0.79 to 0.83) |
| All | 908 | 86% (84% to 87%) | 0.83 (0.83 to 0.84) |

## The tables

`scores.csv`, `agreement.csv` and `speed.csv` have every number, also by organ and by TCGA study, `by-cancer.csv` has
every organ and cancer of every set, `types-by-organ.csv` KongNet's types, `people.csv` how people agree with each other, and `images.csv` the counts of each image. [The scorer](../score.py) made them in
[this run](https://github.com/jim-bo/patina/actions/runs/52699947949), and [this one](https://github.com/jim-bo/patina/actions/runs/52744637991) for OCELOT
and [this one](https://github.com/jim-bo/patina/actions/runs/52981785600) for Pan-Cancer-Nuclei-Seg.
