# Distances between cells

How near do the immune cells lie to the tumour? Do two cell types sit side by side more often than chance would put them there? How does cell density change across the tumour border? Patina measures all three on the cells of a slide, on one slide or on every slide of a project. It needs no model and no download.

It works on any cells that have classes: from a detector that names them, from the [gates and phenotypes](multiplex.md) of a multiplex slide, from a [Xenium run](xenium.md), or imported.

**The result is only as good as the cells and their classes.** Patina finds no cells and names none here. Look at some of them on the slide first.

## Measure a slide

1. Open the slide and go to **Cells**. Open **Distances between cells** (in the Mac app it is under **Select and plot**).
2. Choose two classes: **From each** immune cell **To the nearest** tumour cell. They may be the same class.
3. If the tumour is outlined, choose its class under **Bands along the border of**.
4. Press **Measure distances**.

| Setting | What it does | At first |
| --- | --- | --- |
| Neighbours are within | Two cells whose centres are at most this far apart are neighbours | 30 µm |
| Which cells | All cells, or only those inside the outlines of one annotation class. The others are not looked at, not even as neighbours | All cells |
| Each band is | How wide the bands on each side of the border are. There are four on each side | 50 µm |

The numbers inside the outlines are only as good as the outlines, so the result also says how much of each class lies inside them. If the outlines are meant to hold the tumour and only 40% of its cells are inside, the outlines miss some of it, and the first bands "outside" are still tumour.

You can then colour the cells by their distance, save the numbers as CSV with how they were measured, and measure every slide of the project in the same way. The distances are also measurements of each cell, to [plot](explore.md) or to [select by](explore.md#the-cell-selection). Undo takes everything back.

Measuring starts at once and holds the window until it is done: about 4 seconds for a million cells in the Mac app, and longer in a browser. That is why it has no progress bar.

## What the numbers mean

**Distance to the nearest.** For each cell of the first class, the distance from its centre to the centre of the nearest cell of the second. You get the median, the middle half, the share of cells with one within the radius, and how many are there on average. The distance says nothing about whether the cells touch.

**Neighbours, against chance.** For every two classes: the pairs of neighbours, divided by the number that chance would give. 1× is chance, 2× twice as often, 0.5× half as often. Chance means the same cells in the same places, with their classes dealt out at random.

- Cells of one class nearly always lie together, because tissue has parts. A high number for a class with itself is no finding.
- For the same reason two classes can be "rarer than chance" only because one is in the tumour and the other in the stroma. To ask about cells within the tumour, choose its outline under **Which cells**.
- The CSV also has how many standard deviations the count lies from chance. On a slide with many cells that number is large for every pair, so don't read it as strength. Use the ratio.

**Bands along a border.** Cells per mm² at 0 to 50 µm, 50 to 100 µm and so on, inside and outside the outlines. The border is the edge of the outlines, wherever someone or a model drew it, not the resection margin.

- **A density needs an area.** Patina counts only the area where cells were searched for. If nothing says where that was, you get the number of cells and no density.
- **Outside the outlines it also needs to know where the tissue is**, because a band could lie on bare glass. Outline it with the class `Tissue`, by hand or with [slide QC](workflows.md#slide-qc).

- **Look at the area too.** A band deep inside a small outline holds little tissue, and a few cells there make a high density.

If the cells, their classes or the outlines change later, the result says that it is out of date, and so does a file saved from it.

## Every slide of a project

**Measure every slide like this…** uses the same settings on all slides and puts the numbers beside the [patient data](reference/clinical.md#cells-on-slides), one row for each slide. There you can compare them between patients, chart them and export them. Each set of settings has its own table. The report lists the slides that were left out, and why. A slide needs a case, which names its patient; so far cases are set in the Mac app. On a server this is a job that you can stop.

- Each cell counts once, so a slide's median is the median of its cells. Compare slides or patients, not pooled cells.
- An empty value is not zero: nobody looked for that class on that slide.

## With an AI agent

| To do | Mac app (`patina-desktop`) | Server (`patina-server`) |
| --- | --- | --- |
| Measure the open slide | `spatial_measure` | |
| Read the last result, also as CSV | `spatial_get` | |
| Remove it | `spatial_remove` | |
| Measure every slide into the patient data | `clinical_count_cells` with `distances` | `count_cells` with `distances` |

An agent can also set how many bands there are, up to 20 on each side.

## Checked against other programs

| What | Against | On | Result |
| --- | --- | --- | --- |
| Distances, share and number within the radius | SciPy 1.18 | 1,260 made-up cells | Within 0.001 µm |
| Neighbours | squidpy 1.8.5, 5,000 random draws | The same | The same number of pairs; standard deviations from chance within the error of the draws |
| Bands | shapely 2.2 | The same, with a star-shaped outline that has a hole | The same cells in every band; areas within 0.2% |
| Distances and neighbours | SciPy and squidpy, 1,000 draws | A public slide: 150,174 cells of the Xenium run `Xenium_V1_hLung_cancer_section` (10x Genomics, CC BY 4.0) in the publisher's 31 clusters | The same 1,693,028 pairs of neighbours, for each two clusters; distances within 0.001 µm |

The first three run with Patina's tests. `scripts/spatial-reference.py` makes the reference for all four.

This shows that the arithmetic is right. It doesn't show that any distance means something for a patient, and no pathologist has checked this page.

## Limits

- **The edge of the slide.** A cell at the edge of the tissue, or of the outlines chosen under **Which cells**, has fewer neighbours, and its nearest one may be missing. Patina doesn't correct for that.
- **A section is flat.** Cells above and below it are not there, so true distances are shorter.
- **Several models.** If more than one model found cells on the slide, a cell can be there twice, a few µm from itself. The result says so.
- **It needs a pixel size.** Without one there are no µm, and Patina refuses.

## Not yet

- Ripley's K, G-cross and co-occurrence over a range of distances.
- Grouping cells by their neighbourhood.
- A [workflow](workflows.md) step, and a guided demo.
- Reviewing the gates of every slide before measuring a project.
