# Finding nuclei on H&E: Patina against the original programs

<!-- Made by report.py from the tables in this folder. Change that, not this page. -->

**On melanoma and breast cancer, Patina finds nuclei about as well as the programs its methods come from.**

![Two cancers, three methods each. Patina's score is within 0.02 of the original program's, or higher.](figure.svg)

*462 H&E images, scored against nuclei that people marked. Dots are Patina as you get it, rings are the
authors' own programs. StarDist scores higher in Patina because Patina starts with other settings.*

| Method | Melanoma | Breast cancer | Time for one image |
| --- | --- | --- | --- |
| Cellpose-SAM | 0.91 (0.93) | 0.80 (0.79) | 55 s |
| StarDist | 0.91 (0.88) | 0.83 (0.78) | 7 s |
| KongNet | 0.87 (0.87) | 0.76 (0.76) | 13 s |

F1 for Patina, with the original program in brackets. The time is for Patina, for 0.05 mm² on four processor cores.

**What we can't say yet**

- **Which method is best.** Two cancers are too few. StarDist's settings were chosen on 10 of the melanoma images, and
  KongNet may have learned from some of the breast cancer patients.
- **How they do on other cancers.** We ran three more image sets, but one has a single slide for each tissue, and
  Cellpose-SAM was trained on the other two. StarDist and KongNet scored lower on one of these. [All the scores](details.md).
- **How far to trust a count.** For every 100 marked nuclei StarDist found 96 in melanoma and 112 in breast cancer.
  Check some fields of your own slides by hand.

No pathologist has checked these results.

**Don't use Nuclei by threshold on H&E.** It scored 0.27 and 0.38.

**How it was done.** A nucleus counts as found when its centre is within 3 µm of a marked one. F1 joins the share
of marked nuclei that were found and the share of found nuclei that were marked. The images are
[PUMA](https://zenodo.org/records/15050523) and [NuCLS](https://sites.google.com/view/nucls/single-rater), drawn by a fixed rule.
[Settings, image lists and how to run it again](../README.md).
