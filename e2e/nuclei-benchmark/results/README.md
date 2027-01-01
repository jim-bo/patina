# How well Patina finds nuclei on H&E

<!-- Made by report.py from the tables in this folder. Change that, not this page. -->

**On 15 cancers marked by the same people, Patina's three methods score F1 0.73 to 0.89. Colon and rectum are the hardest.**

![15 cancers, three methods each, highest scores at the top. Prostate is first, colon last.](figure.svg)

*1,305 H&E images. Dots are Patina as you get it, rings are the authors' own programs. Where a dot is left of its ring, the gap
is 0.01 at most. StarDist scores higher in Patina because Patina keeps nuclei the original is less sure of.*

| Cancer | People | Cellpose-SAM | StarDist | KongNet |
| --- | --- | --- | --- | --- |
| Prostate | 76 patients | 0.86 (0.84) | 0.85 (0.74) | 0.84 (0.84) |
| Cervix, squamous cell | 70 patients | 0.87 (0.86) | 0.85 (0.74) | 0.81 (0.81) |
| Brain, glioblastoma | 75 patients | 0.89 (0.87) | 0.84 (0.75) | 0.79 (0.79) |
| Bladder | 73 patients | 0.85 (0.84) | 0.83 (0.72) | 0.83 (0.83) |
| Pancreas | 66 patients | 0.85 (0.84) | 0.84 (0.76) | 0.81 (0.81) |
| Endometrium, endometrioid | 65 patients | 0.85 (0.84) | 0.83 (0.70) | 0.81 (0.81) |
| Breast | 94 patients | 0.84 (0.83) | 0.83 (0.72) | 0.81 (0.81) |
| Endometrium, serous | 20 patients | 0.85 (0.85) | 0.83 (0.70) | 0.80 (0.80) |
| Lung, squamous cell | 89 patients | 0.85 (0.85) | 0.82 (0.72) | 0.80 (0.80) |
| Stomach | 86 patients | 0.83 (0.83) | 0.83 (0.72) | 0.79 (0.79) |
| Skin, melanoma | 82 patients | 0.84 (0.84) | 0.80 (0.69) | 0.79 (0.80) |
| Lung, adenocarcinoma | 78 patients | 0.82 (0.81) | 0.79 (0.69) | 0.77 (0.77) |
| Eye, melanoma | 50 patients | 0.83 (0.83) | 0.79 (0.69) | 0.76 (0.76) |
| Rectum | 71 patients | 0.84 (0.82) | 0.79 (0.63) | 0.75 (0.75) |
| Colon | 83 patients | 0.80 (0.80) | 0.75 (0.59) | 0.73 (0.73) |

F1 for Patina, with the original program in brackets. F1 joins the share of marked nuclei that were found and the share of found
nuclei that were marked. 1 is perfect.

**People don't score 1 either.** Three students who marked 27 of the images without help agreed with each other at 0.87. A method can
score higher than that, because the marks used here began as a network's outlines, which the students corrected.

## The same methods on other images

Other people marked these, in other ways, so **don't compare a score here with one above, or between two sets.**

| Cancer | Images from | People | Cellpose-SAM | StarDist | KongNet |
| --- | --- | --- | --- | --- | --- |
| Kidney, clear cell | OCELOT | 19 patients | 0.87 (0.87) | 0.83 (0.82) | 0.80 (0.79) |
| Kidney, chromophobe | OCELOT | 41 patients | 0.83 (0.83) | 0.85 (0.85) | 0.85 (0.84) |
| Head and neck | OCELOT | 20 patients | 0.80 (0.80) | 0.77 (0.73) | 0.76 (0.75) |
| Bladder | OCELOT | 25 patients | 0.81 (0.80) | 0.76 (0.77) | 0.78 (0.77) |
| Endometrium, endometrioid | OCELOT | 39 patients | 0.78 (0.78) | 0.76 (0.71) | 0.75 (0.74) |
| Prostate | OCELOT | 15 patients | 0.82 (0.82) | 0.81 (0.79) | 0.81 (0.81) |
| Stomach | OCELOT | 26 patients | 0.82 (0.82) | 0.79 (0.78) | 0.80 (0.79) |
| Breast | NuCLS | 122 patients | 0.80 (0.79) | 0.83 (0.78) | 0.76 (0.76) |
| Melanoma | PUMA | 100 cases | 0.91 (0.93) | 0.91 (0.88) | 0.87 (0.87) |

On the breast cancer images, six pathologists agreed with each other at 0.79.

## What we can't say

- **Which method is best.** The three are close, and Cellpose-SAM and KongNet may have learned from some of these patients.
- **How a method does on ovarian, liver or thyroid cancer, or lymphoma.** We found no images with named patients. A cancer gets a
  score from 15 patients on.
- **How far to trust a count.** Check some fields of your own slides by hand.

No pathologist has checked these results.

**Don't use Nuclei by threshold on H&E.** It scored 0.25 to 0.68.

**How long it takes.** Seconds for 0.05 mm² on four processor cores: Cellpose-SAM 55, StarDist 7, KongNet 13.

**How it was done.** A nucleus counts as found when its centre is within 3 µm of a marked one. The images are from
[Pan-Cancer-Nuclei-Seg](https://doi.org/10.7937/TCIA.2019.4A4DKP9U), where students corrected a network's outlines and two pathologists
reviewed them, [PUMA](https://zenodo.org/records/15050523), [NuCLS](https://sites.google.com/view/nucls/single-rater) and
[OCELOT](https://zenodo.org/records/8417503) (by Lunit). A fixed rule chose them. The cancers are those the Genomic Data Commons records
for each patient. PUMA doesn't name patients, but its 100 cases are 50 primary and 50 metastatic tumours, so at least 50 people.
[Settings, image lists and how to run it again](../README.md), and [all the scores](details.md), also on sets we don't lean on.
