# Nuclei on H&E: Patina against the original programs, and both against people

How well do Patina's four ways to outline nuclei on H&E work, and do they give what
the authors' own programs give? [The design](../../planning/designs/method-evidence.md)
has the reasons. This folder has the image lists, the settings and the scorer. The images
are downloaded, not kept here, because most of their licences don't let us pass them on.

## The images

3,172 small images, chosen by a fixed rule that looks at no score (`choose.py`,
`lists/*.csv`). `pixels.json` holds a checksum of each and of its labels, so everyone scores the same ones.

| Set | Images | Labelled nuclei | Pixel size | A nucleus is found when |
| --- | --- | --- | --- | --- |
| [PUMA](https://zenodo.org/records/15050523): melanoma, 50 primary and 50 metastatic | 100 | 48,383 | 0.2263 µm | the outlines overlap by at least half |
| [NuCLS](https://sites.google.com/view/nucls/single-rater), corrected single-rater set: breast cancer, 3 per patient at most | 356, from 122 patients | 12,858 | 0.2 µm, worked out from the file names | the centres are within 3 µm, as many labels are boxes |
| [OCELOT 2023](https://zenodo.org/records/8417503): cancers of the kidney, endometrium, stomach, bladder, head and neck, and prostate, 3 per patient at most | 504, from 210 patients | 86,876 | 0.1943 µm | the centres are within 3 µm, as the labels are points |
| [Pan-Cancer-Nuclei-Seg](https://doi.org/10.7937/TCIA.2019.4A4DKP9U), the images corrected by hand: 14 TCGA studies, 3 per patient at most | 1,327, from 1,096 patients | 36,602 | 0.25 µm, checked against the slides | outlines |
| [NuInsSeg](https://zenodo.org/records/10518968), human part: 5 per organ | 115 | 4,984 | not stated, 0.25 µm assumed | outlines |
| [PanNuke](https://arxiv.org/abs/2003.10778) fold 3: 20 per tissue | 380 | 10,399 | 0.25 µm | outlines |
| [CellBinDB](https://zenodo.org/records/14312044), human H&E part | 100, one left out | 7,043 | not stated, 0.25 µm assumed | outlines |
| TCGA, 10 patients from each of 29 studies, one field each | 290 | none | about 0.25 µm | only the original and Patina are compared |

These are samples, because Cellpose-SAM takes up to a few minutes per image without a
graphics card. The 95% ranges show what that costs in certainty.

### Which method has seen which images

| | PUMA | NuCLS | OCELOT | Pan-Cancer | NuInsSeg | PanNuke fold 3 | CellBinDB |
| --- | --- | --- | --- | --- | --- | --- | --- |
| StarDist | Patina's threshold was chosen on 10 of its images, nobody noted which | no | no | no | no | no | no |
| KongNet | no, but the first outlines came from a network trained on PanNuke | patients may overlap: both use TCGA | patients may overlap: both use TCGA | patients may overlap: both use TCGA | no | **trained on other images of the same fields** | no |
| Cellpose-SAM | no | patients may overlap, through PanNuke | patients may overlap, through PanNuke | patients may overlap, through PanNuke | **trained on it** | **trained on it** | no |

"No" means: not in the list of training sets its authors give. OCELOT and NuCLS have slides from TCGA, as have some of the
training sets. Three patients of OCELOT, two of NuCLS and fourteen of Pan-Cancer-Nuclei-Seg are also in MoNuSeg, MoNuSAC or CryoNuSeg, which StarDist or Cellpose-SAM learned
from, and are left out. PanNuke, which KongNet and Cellpose-SAM learned from, doesn't say which patients it has, and neither do CPM-15, CPM-17 and CoNIC, from
which Cellpose-SAM learned too.

We compared the images themselves (`overlap.py`). PanNuke was cut into images of 256 pixels before it was split into folds at random, and about 90% of
fold 3 borders an image of folds 1 or 2. One of the 1,330 images of Pan-Cancer-Nuclei-Seg showed the same tissue as an image of PanNuke, and its patient is
left out. None of the 504 of OCELOT did. NuCLS was not compared. Another place on the same slide would not be found this way, so other patients may still overlap.

[OCELOT](https://arxiv.org/abs/2303.13110) is by Lunit (Ryu and others, CVPR 2023), for non-commercial use (CC BY-NC 4.0). Two pathologists marked the centre
of each cell and a third merged the two. Some nuclei that can be seen have no mark, and a method that finds one of those is counted as wrong.

Pan-Cancer-Nuclei-Seg (Hou and others, [Scientific Data 2020](https://doi.org/10.1038/s41597-020-0528-1), CC BY 3.0) is mostly outlines made
by a network. We only use its 1,356 images that people corrected: three graduate students started from a network's outlines, and two
pathologists reviewed them. We read [a copy](https://huggingface.co/datasets/MedOtter/Pan-Cancer-Nuclei-Seg) whose images and outlines are the
same, byte for byte, as in the makers' archive. Its table says each image is 100 µm wide, but next to the slides they are the middle 64 µm,
as the paper says. 171 of our images, most of the brain cancers, are from slides scanned at 0.5 µm per pixel and were enlarged.

## The runs

[runs.toml](runs.toml) has them with every setting. It was written before the first full
run. Writing it took trials on about 45 of the images, to get the programs and the scorer
going and to see why outlines differed. No setting was chosen by its score.

- `original`: the authors' program at the authors' settings, at a fixed version.
- `original-6`, KongNet only: the same with the network's sixth map, "all nuclei".
- `patina-same`: Patina at the original's settings.
- `patina-shipped`: Patina as people get it.

## The scores

[The results on one page](results/README.md) and [all the scores](results/details.md), made by `score.py` and `report.py`:

- `scores.csv`: F1 against people's labels, the share of labelled nuclei found, the share
  of outlines that were right, and the mean F1 of the worst tenth of the images. The 95%
  range comes from drawing the patients again, or the images where patients aren't known.
- `agreement.csv`: Patina against the original at the same settings, with and without the
  nuclei within 8 µm of the image's edge. There, each program makes up its own
  surroundings, which on a whole slide it doesn't have to.
- `by-cancer.csv`: the same for each organ and cancer of each set, made by `by_cancer.py`. Patients' cancers are in
  `lists/cancers.csv`, looked up at the Genomic Data Commons by `cancers.py`.
- `by-organ.csv`: all cancers of an organ together, for the Benchmarks page of the browser version. Also made by `by_cancer.py`.
- `people.csv`: how closely people agree with each other on the same fields, six pathologists on NuCLS and three students on
  Pan-Cancer-Nuclei-Seg, made by `people.py`.
- `types-by-organ.csv`: how often KongNet's type is right in each organ of PanNuke, made by `types_by_organ.py`.
- `images.csv`: the counts of each image. `speed.csv`: seconds per image, which can only be
  compared within one machine's share.

What to know when reading them:

- **A cancer needs 15 patients in one set for a score**, and cancers are compared only within a set.
  [The design](../../planning/designs/method-evidence.md#scores-by-organ-and-cancer) says why.
- **People's labels are not the truth.** They miss nuclei and draw them differently. OCELOT leaves many nuclei of muscle, stroma and
  vessels unmarked.
- **NuInsSeg's pixels may be finer than assumed.** Its labelled nuclei cover about twice as many pixels as PUMA's
  (middle values 796 and 402). If so, every method that is told 0.25 µm does worse there than it could.
- **KongNet depends on how an image is cut into pieces.** Its authors' network, cut two
  ways, agreed with itself at only F1 0.86 to 0.96 on one image. Only PanNuke's images are
  one piece each, so only there can Patina be expected to give the same nuclei.
- **Cellpose-SAM** now comes with a newer model file, `cpsam_v2`. This benchmark uses the
  one Patina has in both programs.

## Run it

On GitHub's machines: Actions > Benchmarks > Run workflow, and pick `nuclei`. By hand,
StarDist for example, with Python 3.12:

```sh
cd e2e/nuclei-benchmark
export NUC_BENCH=~/nuclei-benchmark NUC_MODELS=~/patina-models
pip install -r requirements/base.txt
python -m venv ~/stardist && ~/stardist/bin/pip install -r requirements/stardist-he.txt
cargo build --release -p patina-analysis --example find_nuclei --example fetch_models
../../target/release/examples/fetch_models "$NUC_MODELS" stardist-he
python fetch.py
./run.sh stardist-he ~/stardist/bin/python
python score.py && python by_cancer.py && python report.py
```

`python -m unittest test_score.py` checks the scorer on cases worked out by hand.

## Changes

Each was made after scores had been seen, for a fault in the labels or in our own scoring. No setting changed, and the lists only by the last two.

- **30 December 2026, after the first full run: how an outline becomes pixels.** The first
  way (Pillow's polygons) also took pixels an outline only touches, which made every nucleus
  drawn from an outline larger, up and to the left. That was all of Patina's, and the labels
  of PUMA and NuCLS, but not the original programs', which give pixels. It showed when KongNet found the
  same nuclei in both programs on PanNuke, yet Patina scored 3 points better. Now a pixel belongs to a nucleus when its
  middle is inside, and there Patina's and the original's pixels are the same. Patina's runs were
  done again; no setting changed.
- **30 December 2026: NuInsSeg's labels.** We had read its folder `label masks`, where the overlap of two nuclei has a number of
  its own and so counted as a third nucleus, 748 of 5,732 in all. The authors say to score with `label masks modify`, which
  gives the overlap to one of the two. Every method's F1 there went up. It showed when StarDist found fewer
  nuclei than in an earlier test of ours.
- **30 December 2026: one image of CellBinDB is left out,** `Xenium_V1_human_Pancreas_FFPE_he_image_4275`. Its published label map has
  5,500 pieces, mostly of one pixel, for about 40 nuclei. That was 44% of the set's labels, and pulled every method's score down.
  The rule, for any set: leave out an image when more than half of its labels are smaller than 10 pixels. No other image is.
- **30 December 2026: OCELOT added,** because melanoma and breast cancer are too few to say how a method does elsewhere.
  Its images, the 3 µm rule and the settings were fixed before anything was run on it. Each of its six cancers gets its own score.
- **30 December 2026: two patients of NuCLS are left out,** 6 images. We found them in MoNuSeg and MoNuSAC when we checked OCELOT. No
  F1 there moved by more than 0.003. NuCLS is now also marked as possibly seen by Cellpose-SAM, through PanNuke.
- **31 December 2026: scores by cancer type instead of by organ.** OCELOT's kidney is now clear cell, chromophobe and papillary, and its
  endometrium is endometrioid and serous. No image was added or left out and nothing was run again. Papillary and serous have fewer
  than 15 patients, a number chosen after their scores had been seen, so the front page has 898 of the 960 images.
- **31 December 2026: Pan-Cancer-Nuclei-Seg added,** for lung, bowel, pancreas, cervix, brain and eye, and because the same people marked all
  its cancers, so they can be compared. The rule for choosing images, the 3 µm and the settings are the ones used for OCELOT. While preparing it
  we saw the scores of StarDist's original program, and changed nothing after that. Its 15 scored cancers are now the figure, and the nine cancers scored before are a second table.
  Patina's runs on it have the fix for the edge of an image ([issue 996](https://github.com/jim-bo/patina/issues/996)), the runs on the other sets don't.
- **31 December 2026: three patients of Pan-Cancer-Nuclei-Seg are left out,** one image each ([issue 1175](https://github.com/jim-bo/patina/issues/1175)). Two are in
  CryoNuSeg, which Cellpose-SAM learned from, and one is in PanNuke. They were found after the first scores. No F1 of a cancer moved by more than 0.004.
  The images that compare Patina with the originals (3,175) still have them.
