# How well Patina finds nuclei on H&E

<!-- Made by report.py from the tables in this folder. Change that, not this page. -->

**On nine cancers, the three methods score F1 0.75 to 0.91. Each does about as well in Patina as in its authors' own program.**

![Nine cancers, three methods each. Patina's score is at most 0.02 below the original program's.](figure.svg)

*898 H&E images, scored against nuclei that people marked. Dots are Patina as you get it, rings are the
authors' own programs. Where a dot is left of its ring, the gap is 0.02 at most. StarDist often scores higher in Patina
because Patina starts with other settings.*

| Cancer | Images from | People | Cellpose-SAM | StarDist | KongNet |
| --- | --- | --- | --- | --- | --- |
| Melanoma | PUMA | 100 cases | 0.91 (0.93) | 0.91 (0.88) | 0.87 (0.87) |
| Breast | NuCLS | 122 patients | 0.80 (0.79) | 0.83 (0.78) | 0.76 (0.76) |
| Kidney, clear cell | OCELOT | 19 patients | 0.87 (0.87) | 0.83 (0.82) | 0.80 (0.79) |
| Kidney, chromophobe | OCELOT | 41 patients | 0.83 (0.83) | 0.85 (0.85) | 0.85 (0.84) |
| Endometrium, endometrioid | OCELOT | 39 patients | 0.78 (0.78) | 0.76 (0.71) | 0.75 (0.74) |
| Stomach | OCELOT | 26 patients | 0.82 (0.82) | 0.79 (0.78) | 0.80 (0.79) |
| Bladder | OCELOT | 25 patients | 0.81 (0.80) | 0.76 (0.77) | 0.78 (0.77) |
| Head and neck | OCELOT | 20 patients | 0.80 (0.80) | 0.77 (0.73) | 0.76 (0.75) |
| Prostate | OCELOT | 15 patients | 0.82 (0.82) | 0.81 (0.79) | 0.81 (0.81) |

F1 for Patina, with the original program in brackets. 1 is perfect. **Compare cancers only where the images are from the same set:**
other people marked the others.

**People don't score 1 either.** Six pathologists who marked the same breast cancer fields on their own agreed with each other
at F1 0.79 (from 0.71 to 0.85 for the 15 pairs, 5 patients).

**Too few patients so far** for a score of their own: endometrium, serous (13); kidney, papillary (12). We ask for 15.
PUMA counts cases, 50 primary and 50 metastatic, and doesn't name patients. Even if everybody gave one of each, that is 50 people.

**No images of named patients yet** for lung, colorectal, ovarian, pancreatic, liver, thyroid and brain cancer, or for lymphoma.

**What we can't say**

- **Which method is best.** The three are close, StarDist's settings were chosen on 10 of the melanoma images, and
  Cellpose-SAM and KongNet may have learned from some of the patients of the other cancers.
- **How far to trust a count.** Some nuclei you can see have no mark, and a method that finds one is counted as wrong.
  Check some fields of your own slides by hand.

No pathologist has checked these results.

**Don't use Nuclei by threshold on H&E.** It scored 0.27 to 0.68.

**How long it takes.** Seconds for 0.05 mm² on four processor cores: Cellpose-SAM 55, StarDist 7, KongNet 13.

**How it was done.** A nucleus counts as found when its centre is within 3 µm of a marked one. F1 joins the share
of marked nuclei that were found and the share of found nuclei that were marked. The images are
[PUMA](https://zenodo.org/records/15050523), [NuCLS](https://sites.google.com/view/nucls/single-rater) and
[OCELOT](https://zenodo.org/records/8417503) (by Lunit), chosen by a fixed rule before any was scored. The cancers are those the
Genomic Data Commons records for each patient, and were looked up afterwards.
[Settings, image lists and how to run it again](../README.md), and [all the scores](details.md), also on sets we don't lean on.
