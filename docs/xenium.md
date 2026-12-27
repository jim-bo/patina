# Xenium runs: cells and genes

[Xenium](https://www.10xgenomics.com/platforms/xenium) is an instrument from 10x
Genomics that finds single RNA molecules (transcripts) of a chosen panel of genes on a
tissue section, and stains the section as well. Its software outlines the cells and counts
the transcripts of each gene in each cell. Patina opens the folder it writes, puts the
cells on the image and colours them by a gene.

Patina is a separate project: 10x Genomics doesn't make or endorse it. This works in the
Mac app and was tested with public example runs of a human lung, a human breast and a
mouse ileum section, written by versions 2 and 3 of the Xenium software.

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

## What the colours mean

- **They show transcripts per cell**, from dark purple (none) to yellow. The scale ends where
  only one cell in 200 has more, so a few very rich cells don't darken all the others.
- **The counts are the instrument's own.** They are not normalised: a large cell, or one
  with more transcripts in all, tends to have more of each gene.
- **A dark cell is not proof that a gene is off.** Few of a cell's RNA molecules are found, and
  a gene that isn't on the panel can't be found at all.
- Zoomed out over more than 10,000 cells, small squares show the mean of the cells in them.
- A cell without a value is grey.

**Colour by** works for every other measurement too, such as the cell's area or the mean of
a marker, on any slide with [detected cells](analysis.md). **Class** brings the class colours back,
and so does Undo.

A gene you choose becomes a measurement, `Gene: EPCAM`. [Explore](explore.md) can plot and
select by it, and it is in the CSV file you export.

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

- It does not show single transcripts, or the clusters that the Xenium software found.
- It opens the image in focus, not the stack of focal planes.
- On a [server](server.md), the cells and the genes you coloured by are kept, but not the counts of the
  other genes. Read the run again to choose another.
- It reads Xenium only. Visium, CosMx and MERSCOPE have other files.

Agents do all of this with `file.open-xenium`, `genes.list` and `detections.color-by`
([commands](commands.md)).
