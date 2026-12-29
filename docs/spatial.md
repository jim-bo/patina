# Distances between cells

How near do the immune cells lie to the tumour? Do two cell types sit side by side more often than chance would put them there? How does cell density change across the tumour border? Patina measures all three on the cells of a slide, on one slide or on every slide of a project, and draws the first two as curves over distance: G-cross, Ripley's K and co-occurrence. It needs no model and no download. To put cells in groups by the mix of cells around them, see [Cellular neighbourhoods](neighbourhoods.md).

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
| Curves up to | How far the [curves over distance](#curves-over-distance) go, in 20 steps. 0 for none | 100 µm |
| Which cells | All cells, or only those inside the outlines of one annotation class. The others are not looked at, not even as neighbours | All cells |
| Each band is | How wide the bands on each side of the border are. There are four on each side | 50 µm |

The numbers inside the outlines are only as good as the outlines, so the result also says how much of each class lies inside them. If the outlines are meant to hold the tumour and only 40% of its cells are inside, the outlines miss some of it, and the first bands "outside" are still tumour.

You can then colour the cells by their distance, save the numbers as CSV with how they were measured, and measure every slide of the project in the same way. The distances are also measurements of each cell, to [plot](explore.md) or to [select by](explore.md#the-cell-selection). Undo takes everything back.

Measuring starts at once and holds the window until it is done: about 8 seconds for a million cells in the Mac app, half of it for the curves, and longer in a browser. That is why it has no progress bar.

## What the numbers mean

### Distance to the nearest

For each cell of the first class, the distance from its centre to the centre of the nearest cell of the second. You get the median, the middle half, the share of cells with one within the radius, and how many are there on average. The distance says nothing about whether the cells touch.

### Neighbours, against chance

For every two classes: the pairs of neighbours, divided by the number that chance would give. 1× is chance, 2× twice as often, 0.5× half as often. Chance means the same cells in the same places, with their classes dealt out at random.

- Cells of one class nearly always lie together, because tissue has parts. A high number for a class with itself is no finding.
- For the same reason two classes can be "rarer than chance" only because one is in the tumour and the other in the stroma. To ask about cells within the tumour, choose its outline under **Which cells**.
- The CSV also has how many standard deviations the count lies from chance. On a slide with many cells that number is large for every pair, so don't read it as strength. Use the ratio.

### Curves over distance

One distance is a choice, and the answer can depend on it. The curves show the answer at every distance up to 100 µm. Choose which one to see, and point at the plot to read it.

| Curve | What it says |
| --- | --- |
| **G-cross** | The share of the first class that has one of the second this near. It asks whether there is one, not how many |
| **Ripley's L** | How many of the second class lie around each of the first: Ripley's K as a distance, √(K/π), less the distance itself, in µm: 0 is an even field of cells. Needs the tissue outlined |
| **Pairs against chance** | The pairs of the two classes this far apart (since the step before), over the number that chance gives, and the same for all pairs up to this far apart. The text says where the first line reaches chance |
| **Co-occurrence** | What lies around the first class: the share of each class there, over its share around any cell. The eight most common classes, and the second one you chose; the CSV has them all |

- **Compare with the dashed line, chance.** As in the table of neighbours, it is the same cells in the same places with their classes dealt out at random. Papers often compare K with πr² instead, an even field of cells. Tissue has glands, vessels and holes, so nearly every class is "clustered" by that measure. Ripley's L shows both.
- **"Up to" is not "at".** All curves but one count everything nearer too. If two classes keep apart close by, a sum up to 200 µm still holds that gap, and it meets chance much later than the pairs that are 200 µm apart do. To say at what distance something stops, use **Pairs against chance**, the line for this far apart. For spatstat users: it is the cross pair correlation over that of all cells, in rings, without smoothing.
- **Where chance is reached also depends on the parts of the tissue.** Chance deals the classes out over tumour and stroma alike. To ask about cells within the tumour, choose its outline under **Which cells**.
- **The edge of the tissue.** Near it, part of the circle around a cell is empty glass. Ripley's K leaves out the cells nearer to the edge than the distance asked about (border correction). For that Patina has to know where the tissue ends: outline it with the class `Tissue`, or choose an outline under **Which cells**. Without one there is no K. Where fewer than 30 cells are that far from the edge it is not drawn, but the CSV has it with the number of cells. The other curves are compared with a chance that has the same edges. The CSV also has G-cross corrected for the edge (Kaplan-Meier).
- **Pointwise.** The grey area holds 95 of 100 results by chance at each distance, not for the whole curve. It counts cells, and neighbouring cells are not independent. Don't use it as a test. To compare groups of patients, use one number for each patient.
- **That number, for a project,** is the mean of G-cross from 0 to 100 µm, with what chance gives beside it: the "area under the curve" of papers, divided by its width.

### Bands along a border

Cells per mm² at 0 to 50 µm, 50 to 100 µm and so on, inside and outside the outlines. The border is the edge of the outlines, wherever someone or a model drew it, not the resection margin.

- **A density needs an area.** Patina counts only the area where cells were searched for. If nothing says where that was, you get the number of cells and no density.
- **Outside the outlines it also needs to know where the tissue is**, because a band could lie on bare glass. Outline it with the class `Tissue`, by hand or with [slide QC](workflows.md#slide-qc).
- **Look at the area too.** A band deep inside a small outline holds little tissue, and a few cells there make a high density.

If the cells, their classes or the outlines change later, the result says that it is out of date, and so does a file saved from it.

## Every slide of a project

**Measure every slide like this…** uses the same settings on all slides and puts the numbers beside the [patient data](reference/clinical.md#cells-on-slides), one row for each slide. There you can compare them between patients, chart them and export them. Each set of settings has its own table. The report lists the slides that were left out, and why. A slide needs a case, which names its patient; cases are set in the Mac app or by an agent on the server, not in the browser yet. On a server this is a job that you can stop.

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
| Ripley's K, G-cross with edge correction | spatstat 3.2 (R) | The same made-up cells in the tissue outline, three pairs of classes, 5 to 100 µm | K within 0.1%, G within 0.2% |
| Co-occurrence | squidpy 1.8.5 | The same, and the public slide below | Within 0.0001% |
| Chance, for G-cross and for pairs at and up to each distance | 2,000 random draws | The same | Within the error of the draws |
| Distances and neighbours | SciPy and squidpy, 1,000 draws | A public slide: 150,174 cells of the Xenium run `Xenium_V1_hLung_cancer_section` (10x Genomics, CC BY 4.0) in the publisher's 31 clusters | The same 1,693,028 pairs of neighbours, for each two clusters; distances within 0.001 µm |

All but those on the public slide run with Patina's tests. `scripts/spatial-reference.py` makes the references.

This shows that the arithmetic is right. It doesn't show that any distance means something for a patient, and no pathologist has checked this page.

## Limits

- **The edge of the slide.** A cell at the edge of the tissue, or of the outlines chosen under **Which cells**, has fewer neighbours, and its nearest one may be missing. Patina corrects for that only in Ripley's K and, in the CSV, G-cross.
- **A section is flat.** Cells above and below it are not there, so true distances are shorter.
- **Several models.** If more than one model found cells on the slide, a cell can be there twice, a few µm from itself. The result says so.
- **It needs a pixel size.** Without one there are no µm, and Patina refuses.

## Not yet

- A [workflow](workflows.md) step, and a guided demo.
- Reviewing the gates of every slide before measuring a project.
