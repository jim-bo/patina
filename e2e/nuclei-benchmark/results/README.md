# Finding nuclei on H&E: Patina against the original programs

<!-- Made by report.py from the tables in this folder. Change that, not this page. -->

**On eight cancers, Patina finds nuclei about as well as the programs its methods come from.**

![Eight cancers, three methods each. Patina's score is at most 0.02 below the original program's.](figure.svg)

*960 H&E images, scored against nuclei that people marked. Dots are Patina as you get it, rings are the
authors' own programs. Where a dot is left of its ring, the gap is 0.02 at most. StarDist often scores higher in Patina
because Patina starts with other settings.*

| Cancer | Cellpose-SAM | StarDist | KongNet |
| --- | --- | --- | --- |
| Melanoma | 0.91 (0.93) | 0.91 (0.88) | 0.87 (0.87) |
| Breast | 0.80 (0.79) | 0.83 (0.78) | 0.76 (0.76) |
| Kidney | 0.85 (0.85) | 0.85 (0.84) | 0.83 (0.83) |
| Endometrium | 0.78 (0.78) | 0.75 (0.71) | 0.75 (0.74) |
| Stomach | 0.82 (0.82) | 0.79 (0.78) | 0.80 (0.79) |
| Bladder | 0.81 (0.80) | 0.76 (0.77) | 0.78 (0.77) |
| Head and neck | 0.80 (0.80) | 0.77 (0.73) | 0.76 (0.75) |
| Prostate | 0.82 (0.82) | 0.81 (0.79) | 0.81 (0.81) |

F1 for Patina, with the original program in brackets. 1 is perfect.

**What we can't say**

- **Which method is best.** The three are close, StarDist's settings were chosen on 10 of the melanoma images, and
  Cellpose-SAM and KongNet may have learned from some of the patients of the other seven cancers.
- **That melanoma is easier.** Scores are 0.87 to 0.91 there and 0.75 to 0.85 on the others, but other people marked those images, and
  some nuclei you can see have no mark. A method that finds one is counted as wrong.
- **How far to trust a count.** Check some fields of your own slides by hand.

No pathologist has checked these results.

**Don't use Nuclei by threshold on H&E.** It scored 0.27 to 0.59.

**How long it takes.** Seconds for 0.05 mm² on four processor cores: Cellpose-SAM 55, StarDist 7, KongNet 13.

**How it was done.** A nucleus counts as found when its centre is within 3 µm of a marked one. F1 joins the share
of marked nuclei that were found and the share of found nuclei that were marked. The images are
[PUMA](https://zenodo.org/records/15050523) (melanoma), [NuCLS](https://sites.google.com/view/nucls/single-rater) (breast) and
[OCELOT](https://zenodo.org/records/8417503) (the other six, by Lunit), chosen by a fixed rule before any was scored.
[Settings, image lists and how to run it again](../README.md), and [all the scores](details.md), also on sets we don't lean on.
