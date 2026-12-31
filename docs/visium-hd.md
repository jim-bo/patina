# Visium HD runs: cells and genes

[Visium HD](https://www.10xgenomics.com/platforms/visium) is a spatial transcriptomics assay
from 10x Genomics that measures the whole transcriptome on an H&E tissue section. From
Space Ranger 4.0 onwards, its software segments cells on the H&E image and counts the
transcripts of each gene in each cell. Patina opens the run's folder, puts the cells on
the full-size H&E image and colours them by a gene.

Patina is a separate project: 10x Genomics doesn't make or endorse it. Opening your own
run folder works in the desktop app, and prepared public runs also open in a browser and
on a phone ([view-only site](view-only.md#xenium-and-visium-hd-runs)). It was tried on 10x
Genomics' public human colon cancer run
(`Visium_HD_Human_Colon_Cancer`, Space Ranger 4.0.1, CC BY 4.0: 220,704 cell outlines,
18,132 genes and an 11 GB H&E `.btf` image) and human brain cancer run
(`Visium_HD_6p5mm_Human_Brain_Cancer`, Space Ranger 4.1.0, anaplastic oligodendroglioma,
CC BY 4.0: 104,369 cell outlines, 18,085 genes and a 2.8 GB H&E `.btf` image).

## Open a run

1. Choose **File > Open Visium HD run…** and pick the run's folder (either the folder
   containing `outs/`, or `outs/` itself). Dropping the folder on the window does the same.
2. The full-size H&E image opens first. The cells and gene counts follow when they are read.
3. Under **Colour by** in the **On this slide** panel, type a part of a gene's name and
   choose it, or press **+** beside a gene to show up to five at once.

To try a public human cancer run without assembling the files by hand, open
**File > Data catalog…**, search for `visium-hd-10x`, choose **Open dataset**,
and press **Open** on any run.
Patina downloads the H&E image and streams `segmented_outputs.tar.gz`, keeping only the
cell and nucleus outlines, filtered matrix and scale factors on disk (skipping the large
Loupe file and secondary analyses), then opens the run with its cells and genes.

If you open the H&E image directly from inside a run folder — or add a folder of runs to a
[project](projects.md) — Patina recognises the run beside it and shows a **Visium HD run**
card on the slide. Press **Add its cells and genes** to load Space Ranger's cells onto it.

## Which files it needs, and where the H&E has to be

Patina reads Space Ranger 4+'s segmented outputs from `outs/segmented_outputs/` (or
`segmented_outputs/` if you picked `outs/`):

- **the cells:** `cell_segmentations.geojson`
- **the counts:** `filtered_feature_cell_matrix.h5`, or the folder
  `filtered_feature_cell_matrix/` (`barcodes.tsv.gz`, `features.tsv.gz`, `matrix.mtx.gz`)
- **optional nuclei:** `nucleus_segmentations.geojson`, drawn inside each cell when present
- **optional alignment metadata:** `spatial/scalefactors_json.json` and
  `spatial/tissue_hires_image.png` (or `tissue_lowres_image.png`, falling back to
  `outs/binned_outputs/*/spatial/` or `outs/spatial/`), used to check that the H&E image
  matches the coordinates of the cells and as a pixel-size fallback.

**Where the H&E image goes:** Space Ranger does not copy the full-size H&E image into
`outs/`. Put the H&E file (`.btf`, `.tif`, `.tiff`, `.ome.tif` or `.ome.tiff`) beside
`outs/` in the run folder (or directly inside `outs/` if you open `outs/`). Patina ignores
CytAssist images (`*cytassist*`), segmentation masks (`*_mask*`) and the small preview PNGs
(`tissue_hires_image.png`, `tissue_lowres_image.png`).

- If there is no H&E image beside `outs/`, or more than one candidate image, Patina asks
  you to pick it.
- If the image you pick does not match the size Space Ranger segmented, Patina warns you
  instead of drawing cells in the wrong place.

## Space Ranger before 4.0

Runs written by Space Ranger 3 and earlier only have binned square grids under
`outs/binned_outputs/` and no `outs/segmented_outputs/` cell outlines. Patina tells you
that there are no cells to load and opens the H&E image on its own.

## What the colours mean

The single-gene and multi-gene scales work the same way as for [Xenium runs](xenium.md#what-the-colours-mean):
counts are Space Ranger's raw transcript counts (not normalised), protein aliases work
(CD31 finds PECAM1, PD-L1 finds CD274), and zoomed out over more than 10,000 cells the
colours are local averages with their own scale in the key.

Because Visium HD measures the whole transcriptome (~18,000 genes) on brightfield H&E,
three details matter:

- **Most genes are zero in most cells.** A cell without counts of a gene is normal rather
  than proof that the gene is absent.
- **Outline only means `0`.** On brightfield H&E, cells that Space Ranger counted with `0`
  transcripts of the shown gene (or of all shown genes) are drawn as an outline without
  fill, so the H&E stain shows through and positive cells stand out.
- **Grey means not counted.** Space Ranger sometimes writes a cell outline that has no row
  in `filtered_feature_cell_matrix` (for example, a cell filtered out for too few reads).
  Patina keeps the outline, draws it in grey, and shows `no counts` in the cell table
  rather than turning it into `0`.

**Pixel size:** Patina takes the pixel size from OME-XML metadata in the H&E file when
present, and otherwise from `scalefactors_json.json`. It does not rely on a plain TIFF's
`XResolution` tag, which many slide scanners write as 96 dpi.

## What comes with the cells

| Measurement | From |
| --- | --- |
| `Cell: Area µm^2`, `Nucleus: Area µm^2` | Areas computed from Space Ranger's outlines using the slide's pixel size |
| `Transcripts` | Sum of all gene counts in the cell (`no counts` for unmatched outlines) |

A gene you choose becomes a measurement, `Gene: EPCAM`. [Explore](explore.md) can plot and
select by it, and it is included in exported CSV files.

The outlines are Space Ranger's own and Patina does not check them. The **i** on the
*Visium HD cells* card shows how many cells and genes were read and how many outlines had
no counts.

## What it does not do

- **No single-transcript points.** Visium HD captures RNA on 2 µm squares rather than at
  single-molecule coordinates, so there is no **Transcripts** card.
- **No automatic cell-type guesses.** Space Ranger's Pan-Human Azimuth labels are not
  imported, as its reference excludes cancer tissues and routinely mislabels tumour cells.
- **No binned square grids yet.** Only Space Ranger 4+ segmented cells are shown.
- **Not all genes of a very large run are kept.** The 11 mm colon cancer run in the data
  catalog (1.3 million cells) opens and can be coloured by any gene, and an error then says
  that its cells could not be saved. When you open the slide again, only the genes you
  coloured by are there ([#1169](https://github.com/jim-bo/patina/issues/1169)). The other
  runs in the catalog have fewer counts than this limit.
- On a [server](server.md), the cells and the genes you coloured by are kept, but not the
  counts of the other genes. Read the run again to choose another.

Agents do all of this with `file.open-visium-hd`, `genes.list` and `detections.color-by`
([commands](commands.md)).
