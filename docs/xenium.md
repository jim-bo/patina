# Xenium runs: cells and genes

[Xenium](https://www.10xgenomics.com/platforms/xenium) is an instrument from 10x
Genomics that finds single RNA molecules (transcripts) of a chosen panel of genes on a
tissue section, and stains the section as well. Its software outlines the cells and counts
the transcripts of each gene in each cell. Patina opens the folder it writes, puts the
cells on the image and colours them by a gene.

Patina is a separate project: 10x Genomics doesn't make or endorse it. This works in the
Mac app, and in part [in the browser](#in-the-browser-and-on-a-phone). It was tested with public example runs of a human lung, two human breast and a
mouse ileum section, written by versions 2 and 3 of the Xenium software. The largest is a whole
breast cancer section with 699,110 cells and 109 million transcripts
([Xenium_Prime_Breast_Cancer_FFPE](https://www.10xgenomics.com/datasets)). On a computer with
four processor cores, its cells and counts were read in about 10 seconds and the transcripts of four genes in 4.
Patina used up to 3 GB of memory, and 435 MB on disk to keep the cells and counts. With a million transcripts or
more on show, zooming can pause for a fifth of a second.

![Part of a human breast section with its cells coloured by EPCAM transcripts](screenshots/xenium.png)

*10x Genomics' example run Xenium_V1_human_Breast_2fov (CC BY 4.0), cells coloured by
EPCAM, an epithelial gene.*

## Open a run

1. Choose **File > Open Xenium run…** and pick the run's output folder, the one with
   `experiment.xenium` in it. Dropping the folder on the window does the same.
2. The image opens at once, with a channel for each stain that was made: DAPI for the
   nuclei, and up to three more. The cells follow when they are read, in about a second for
   10,000 cells.
3. Under **Colour by** in the **On this slide** panel, type a part of a gene's name and
   choose it.

Adding a folder with Xenium runs in it to a project adds one slide for each run. Open the
slide and press **Add its cells and genes**.

## Runs from the Data catalog

The [Data catalog](datasets.md#xenium-runs) lists public Xenium runs of human cancers. Choose
**File > Data catalog…**, set **Image type** to **Spatial transcriptomics**, open a dataset and press
**Open** beside a run. Patina downloads the files it needs, from about 100 MB to 40 GB, and opens the
run with its cells. They stay on your disk, so the second time it opens at once.

## In the browser and on a phone

[patina.bio](https://patina.bio) shows a few of these runs without an account or a download. Open
**Data catalog**, set **Slide type** to **Spatial transcriptomics**, and choose a run.

1. The image and the outlines of the cells come first.
2. Open **Look** and then **Cells**, and type a part of a gene's name under **Colour cells by a gene**.
   The genes with the most transcripts are listed until you type.
3. Choose the gene. Only its counts are fetched. **Clear** brings the first colours back.

![Cells of a lung cancer section coloured by GPX2 on a phone](screenshots/xenium-phone.png)

*10x Genomics' run Xenium_V1_hLung_cancer_section (CC BY 4.0), 150,365 cells, coloured by GPX2, on a phone-sized screen.*

The colours mean the same as in the app, and the scale is under the gene's name. Single
transcripts, plots by gene and runs of your own need the Mac app.

## Which files it needs

A folder that isn't complete opens too, as public runs seldom are. Patina needs:

- an image: `morphology_focus.ome.tif`, the folder `morphology_focus`, or `morphology.ome.tif`. The
  last is a stack of focal planes, of which Patina shows the middle one
- the cells: `cells.parquet` or `cells.csv.gz`
- the counts: `cell_feature_matrix.h5`, or the folder `cell_feature_matrix`. Without them Patina
  counts the transcripts in each cell from `transcripts.parquet` or `transcripts.csv.gz`.

Without `cell_boundaries` each cell is drawn as a circle of its area, and the genes are the same. Without
`transcripts.parquet` there are no single transcripts.

A run with an image and transcripts but no table of cells opens as well, if its transcripts say which cell each
is in. Each cell is then a spot of one size in the middle of its transcripts. The spot is not the cell's outline,
the cells have no areas, and cells without a transcript are missing.

## What the colours mean

- **They show transcripts per cell**, from dark purple (none) to yellow. The scale ends where
  only one cell in 200 has more, so a few very rich cells don't darken all the others. It
  never ends below 3, so a cell with a single transcript of a rare gene is not the brightest.
- **The counts are the instrument's own.** They are not normalised: a large cell, or one
  with more transcripts in all, tends to have more of each gene.
- **A dark cell is not proof that a gene is off.** Few of a cell's RNA molecules are found, and
  a gene that isn't on the panel can't be found at all.
- A gene is also found by the name of its protein: CD31 finds PECAM1, PD-L1 finds CD274.
- **Zoomed out over more than 10,000 cells, the colours are averages**: a smooth map of the
  transcripts per cell in each place. Averages are far below what one cell can hold, so they
  have a scale of their own, and the key says "average". The scale ends at the average that
  only one place in 100 is above, places of about 30 cells each, and never below 0.5, so a
  gene that is almost absent stays dark. It stays the same while you zoom, until the single
  cells show. Places with few cells are faint.
- A cell without a value is grey.

### Several genes at once

Up to five genes can be shown on the same cells, each in a colour of its own. In the browser, choose
**Several in colour** and then the genes; in the Mac app, press **+** beside a gene in **Colour by**.

- **The key says what each colour stands for**, and from how many transcripts a cell has it in full.
  Fewer are fainter. That number is set for each gene by itself: one cell in ten of those with the gene reaches
  it, and it is never below 5, as one or two transcripts can be strays from the cell beside it. So a bright cell of one gene can hold far fewer transcripts than a bright cell of another.
- **A cell takes the colour of the gene it has most of**, measured against those numbers. A cell with
  about as much of two genes mixes their colours, so blue and pink make purple, which is not in the key. Tap a cell for its counts.
- A dark cell has few or none of the genes shown.
- **Zoomed out, each place has the colour of its averages**, with numbers of their own in the key. Few cells with
  much of a gene and many cells with little look alike there, so zoom in before you say how many cells have it.
- Blue outside the cells is the DAPI image, not a gene. The eye beside DAPI, under **Channels**, hides it.
- To compare how much of one gene there is, use **One gene**: its scale from dark to yellow shows amounts better.

On patina.bio this takes the place of Compare, as its runs are sections of different patients.

### Gene sets from papers

Patina knows sets of two to five genes that published studies used to tell cells apart or to describe a
tumour, such as *Macrophages and microglia* or *DCIS and invasive tumour*. Choose one under **Gene sets** to
see its genes together.

- **The sets for the run come first**: those of its own paper, then those of other studies of the same cancer,
  then a few on immune cells that fit any tissue. The headings say which is which.
- **Type to find more**, by gene, by name or by cancer. In the browser, the field for genes finds sets too.
- Once a set is shown, a line says what each gene stands for, in how many cells it was found, which genes this panel lacks, and
  which paper it is from. Where a gene is found in few cells, the slide stays dark, which doesn't mean that those cells are not there.
- **The genes are markers the authors used, not proof of a cell's type.** Many are found in more than one kind of cell, and
  what a paper found in its own patients may not hold in another run. No specialist has checked the choice of sets.

A run from the Data catalog is known by its name there. One that you downloaded yourself has the sets for any
tissue, and the others by typing. The genes are human ones, so a mouse run has none.
[How the sets are made](reference/gene-sets.md).

**Colour by** works for every other measurement too, such as the cell's area or the mean of
a marker, on any slide with [detected cells](analysis.md). **Class** brings the class colours back,
and so does Undo.

A gene you choose becomes a measurement, `Gene: EPCAM`. [Explore](explore.md) can plot and
select by it, and it is in the CSV file you export.

## Single transcripts

Under **Transcripts** in the same panel, press **Add a gene…** to see each transcript of that gene
as a point, at the place where the instrument found it. Up to eight genes can be shown at once,
each with its own colour and shape. The eye hides a gene and the cross removes it.

![Transcripts of four genes on a human breast section](screenshots/xenium-transcripts.png)

*The same run. EPCAM (orange discs) lies mostly in the epithelium, LUM (pink triangles) in the stroma.*

- **The number beside a gene counts all its transcripts on the slide.** Point at it to see what share lies in
  a cell. Those in cells add up to the counts that **Colour by** shows.
- **Transcripts of a quality score under 20 are left out**, as the Xenium software leaves them out of its counts.
- Zoomed out, points overlap, so an area can look full with few transcripts. Where several fall on the same
  spot, one of them is shown, picked at random, so the mixture of colours follows the mixture of
  transcripts. Zoom in, or colour the cells, before you compare how much there is.
- The points are read from the run's folder each time and are not kept with the project. If the folder has moved,
  they can't be shown.

## What comes with the cells

| Measurement | From |
| --- | --- |
| `Cell: Area µm^2`, `Nucleus: Area µm^2` | Areas as the Xenium software gives them |
| `Transcripts` | Transcripts of all genes in the cell |
| `Negative control counts` | Control probes and codewords in the cell. They should find nothing, so many of them means many false counts |

The outlines are the Xenium software's too, and they can be wrong: Patina did not check
them. A nucleus or cell that was cut badly takes a neighbour's transcripts. If a cell has
several nuclei, the largest is drawn. The **i** on the *Xenium cells* card says which version of the
software and which panel they came from. The run's own name is left out, as people write
case numbers in it.

## What it does not do

- It does not show the clusters that the Xenium software found.
- It opens the image in focus. Where only the stack of focal planes was published, it shows the middle plane, so parts can be out of focus.
- On a [server](server.md), the cells and the genes you coloured by are kept, but not the counts of the
  other genes. Read the run again to choose another.
- This page covers Xenium only. For Space Ranger 4+ Visium HD runs, see [Visium HD runs](visium-hd.md); older Visium, CosMx and MERSCOPE have other files.

Agents do all of this with `file.open-xenium`, `genes.list`, `genes.sets`, `detections.color-by` and
`genes.transcripts` ([commands](commands.md)).
