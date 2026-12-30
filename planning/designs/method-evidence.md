# A record of how well each method works

**Being built.** Designed 2026-12-29, chosen by the owner the same day.
How it looks today: [How well each method works](../../docs/evidence.md).

Patina had tests for most of its methods, spread over more than ten pages in
different forms. Nobody could see which cancers a method was tried on, or whether
the original program does better than Patina's version. A search of published work
in December 2026 found no benchmark that compares originals with rewrites by
cancer type.

## Decided

- **One record per method, and the page is made from the records.** A number is
  written once, with the page it comes from, and a check fails when the two disagree.
  The licence and training data come from the model catalogue.
- **"Same as the original" and "right" are kept apart.** StarDist matched its
  original, yet at our earlier settings it found 41% of the nuclei in melanoma. Today it finds 89%.
- **The word for the evidence follows from facts, and nobody picks it:** where the answer
  comes from, how many images, and whether the method or our settings had seen them.
- **Gaps are shown.** "Not tested" is a result.
- **Bad results stay**, also when a later test goes better.
- **No advice.** The page says what was tested. It never says "use this for that cancer".

## The pilot: nuclei on H&E

StarDist, KongNet, Cellpose-SAM and nuclei by threshold, on the same images. Three
runs each: the original program at its authors' settings, Patina at those settings,
and Patina as shipped. The paper's own score stands beside them.

| Images | Setting | Watch out for |
| --- | --- | --- |
| [PUMA](https://zenodo.org/records/15050523) | Melanoma | StarDist's threshold was chosen on 10 of them. The outlines began from a network trained on PanNuke |
| [NuCLS](https://sites.google.com/view/nucls/single-rater) | Triple-negative breast cancer | Many labels are boxes, not outlines |
| [OCELOT](https://zenodo.org/records/8417503), added later | Cancers of the kidney, endometrium, stomach, bladder, head and neck, and prostate | Centres only, and some nuclei have no mark. Not for commercial use |
| [NuInsSeg](https://zenodo.org/records/10518968), human part | 23 organs | Cellpose-SAM learned from it. No pixel size stated, and its nuclei look larger than 0.25 µm would make them |
| [PanNuke](https://arxiv.org/abs/2003.10778), fold 3 | 19 tissues | Cellpose-SAM learned from it. Split by image, not by patient |
| [CellBinDB](https://zenodo.org/records/14312044), human H&E part | Lung and ovarian cancer, pancreas | It seems to come from three slides, so it counts as "Tried". One image has a broken label map and is left out |
| 10 small fields from each of 29 TCGA studies, one per patient | 29 cancers | No labels: they show only whether Patina matches the original |

The labelled sets are sampled, [1,555 images in all](../../e2e/nuclei-benchmark/README.md#the-images), because
Cellpose-SAM is slow without a graphics card.

- **Measure:** F1, a nucleus being found when its outline overlaps the label by at least
  half (intersection over union). Where labels are boxes, its centre has to be within 3 µm.
  A 95% range comes from resampling patients, or images where patients aren't known.
- **A rewrite is faithful** when, at the same settings, it scores within 1 percentage
  point of the original on every set and the two agree at F1 0.99 or more. A miss is a bug, or
  gets a reason: KongNet's own network changes its answer with how an image is cut up.
- **Methods are compared with each other** only on images that are fresh for both.
- **Settings, rules and image lists are committed before the first run.**

## What came out

- **Cellpose-SAM is the same program in Patina.** StarDist is too, except where an image ends
  ([issue 996](https://github.com/jim-bo/patina/issues/996)). It misses the 1 point rule there. KongNet is the same on images
  that its network sees in one piece.
- **Nuclei by threshold isn't fit for H&E** ([issue 924](https://github.com/jim-bo/patina/issues/924)).
- **Comparing with the originals found faults in our own scoring**, three of them, all in
  [the list of changes](../../e2e/nuclei-benchmark/README.md#changes).

**Rolled back on 30 December 2026.** The owner found the write-up confusing and the benchmark not defensible yet. The
claims now rest on sets with many patients of one cancer, on one page with one figure: melanoma, breast cancer and, since
later that day, OCELOT's six. The other three sets stay in
[the full tables](../../e2e/nuclei-benchmark/results/details.md): one has a single slide for each tissue, and Cellpose-SAM learned from the
other two.

## Steps

1. Records for every method, from what is known, and the page. *Done.*
2. Download steps, fixed image lists and one scorer: [the nuclei benchmark](../../e2e/nuclei-benchmark/README.md).
3. The original programs at fixed versions, and all the runs.
4. [The results](../../e2e/nuclei-benchmark/results/README.md), and someone who didn't build it trying to choose a method with the page.

Then decide whether to go on. It is worth it if the page would change someone's
choice, and if adding a method takes a record and a run. Next would be slide alignment
against VALIS, reporting pairs that failed and how much the tissue was distorted as
well as the error, and then cells on fluorescence.

## Open

- **We judge our own work.** Scripts and settings are public, each test says who ran it, and
  the original authors should be asked to comment before this is published as a benchmark.
- **No pathologist or radiologist has checked the page.**
- **More cancers with labels.** Most public sets of labelled nuclei were used to train at
  least one of the methods.
