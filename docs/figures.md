# Figure mode

Figure mode builds a multipanel figure for a paper or a talk from views of
one or more slides: an H&E overview with magnified insets, serial sections
or stains side by side, a multiplex merge. It lays the panels out at a
journal's column width, draws what reviewers look for (a scale bar on every
panel, boxes marking where each inset comes from, panel letters, a key to
the channel colours), checks the figure against published guidance on image
figures, and exports PNG, TIFF or SVG at 300 dpi with a draft legend and
methods text.

![A figure: an H&E overview with two insets, and a multiplex panel](screenshots/figure-sample.png)

Panels are references to the slides, not screenshots. Each keeps its slide,
its region at full resolution and its display settings, so the figure is
rendered from the original slide at whatever resolution you export, and
every panel can be traced back to where it came from.

## Build a figure

1. **View > Figure mode…** opens the window, with an empty figure.
2. Open a slide and frame what you want to show. Set brightness, contrast
   or channel ranges as you want them in the figure. **Add current view**
   adds it as a panel, with those settings.
3. To magnify part of a panel, draw a rectangle on the slide, keep it
   selected and click **Add inset from selection**. The inset goes after its
   overview, a box in the inset's colour marks the region on the overview,
   and the inset gets a frame in the same colour.
4. Type a caption under each panel: the stain or markers and the tissue.
   Captions go into the legend.
5. Pick the width (Nature's single, 1.5 or double column, or A4 or Letter
   text width), the panels per row, the resolution and the letter style.
   Each row is scaled so its panels share one height and fill the width.
6. Read the **Checks** and fix what they point out.
7. **Export PNG…**, **Export TIFF…** or **Export SVG…**.

![The Figure mode window](screenshots/figure-mode.png)

**Preview as** shows the figure as a reader with deuteranopia, protanopia
or tritanopia sees it, or in greyscale.

## What is drawn

- **Scale bars** on every panel, from the slide's pixel size: a round length
  (1, 2 or 5 times a power of ten) near a fifth of the panel, with its length
  above it, on a box that contrasts with the tissue under it (black on white
  for brightfield, white on black for fluorescence). Set a length or move
  it to another corner with `figure.panel`. A slide with no recorded pixel
  size gets no scale bar, and the check says so.
- **Panel letters** top left: a, b, c (Nature, Cell) or A, B, C, at 8 pt.
- **Inset boxes** on the overview and a matching frame on the inset. The
  colour defaults to black on brightfield and white on fluorescence; yellow
  and cyan stand out on H&E.
- **A colour key** on multichannel panels: each visible channel's name in its
  colour, top right. Dark colours such as pure blue are lightened for the
  text so they read on black.
- **Marks**: arrows, boxes and short labels placed in slide coordinates with
  `figure.mark`.

Text is 7 pt and panel letters 8 pt by default, within the 5 to 7 pt most
journals ask for.

## Checks

`figure.check`, and the window's Checks list, test the figure against the
guidance collected in [Good pathology figures](reference/figure-guidance.md)
(mainly Jambor et al. 2021, PLoS Biology, and the QUAREP-LiMi checklists,
Nature Methods 2024):

| Code | Level | What it means |
| --- | --- | --- |
| `no-scale-bar`, `no-pixel-size` | warning | A panel has no scale bar, or its slide has no pixel size to draw one from |
| `upsampled` | warning | The panel is enlarged beyond the scan's resolution at the export dpi: choose a larger region, a smaller panel or a lower dpi |
| `low-dpi`, `small-text` | warning | Below 300 dpi, or text below 5 pt |
| `red-green` | warning | Red and green channels in one merge: use magenta and green, or cyan, magenta and yellow |
| `group-display` | warning | Panels in the same comparison group have different display settings |
| `inset-parent`, `inset-slide`, `inset-outside` | error or warning | An inset whose overview is missing, on another slide, or does not contain it |
| `contains-phi` | error | The slide was found to contain patient information (PHI): use its de-identified copy |
| `phi-flagged`, `phi-original`, `phi-copy-out-of-date`, `phi-blackouts-unchecked` | warning | The PHI check flagged the slide and nobody has signed it off, the slide has a de-identified copy to use instead, the copy is out of date, or the copy's blackouts wait for a second check |
| `phi-not-checked`, `phi-not-reviewed` | note | Nobody has checked the slide for PHI, or the check found nothing and nobody has signed it off. A slide from a public dataset is not named |
| `no-caption`, `many-channels`, `green-blue`, `gamma`, `custom-width`, `inset-order` | note | Worth a look; often fine |

Put panels that are compared with each other (treated against control, two
patients) in the same **group** (`figure.add` or `figure.panel` with
`group`): their brightness, contrast or channel ranges should then be the
same, and the check says when they are not.

## Exported files

- **PNG** and **TIFF**: RGB at the figure's dpi, with the dpi recorded in the
  file, so a layout program places it at its print size. TIFF is
  uncompressed.
- **SVG**: the figure at its size in millimetres, each panel embedded as an
  image at the export dpi, and every letter, scale bar, box and arrow as
  editable vector shapes and text (Arial or Helvetica), ready for Illustrator
  or Inkscape.
- A **sidecar** beside each file (`figure-1.png.json`): the figure itself,
  each panel's resolution (µm per figure pixel) and scale bar, the checks,
  and a draft **legend** and **methods** paragraph: the slides, regions,
  pixel sizes and every display adjustment. `figure.open` with the sidecar's
  path opens the figure again to change and re-export it.

Figures are also kept in the settings folder (`figures/<name>.json`) as you
build them; `figure.list` lists them and `figure.open` opens one.

## From scripts and agents

Every step is a command, so an agent over MCP (`patina-desktop`) or an
`--automation` script builds figures the same way. `figure.render` returns
the figure as a PNG for an agent to look at.

```text
demo
run figure.new {"name": "Figure 1", "preset": "double", "columns": 3}
run figure.add {"region": [10000, 8000, 60000, 60000], "caption": "H&E overview"}
run figure.inset {"region": [55000, 42000, 10000, 10000], "color": "yellow", "caption": "Tumour region"}
run figure.inset {"parent": "a", "region": [25000, 11000, 5000, 5000], "color": "cyan", "caption": "Tumour edge"}
run figure.mark {"panel": "c", "arrow": [26000, 12000, 27300, 13300]}
run figure.check {}
run figure.export {"path": "figure-1.png"}
run figure.export {"path": "figure-1.svg"}
```

All the `figure.*` commands are in the [command reference](commands.md).

## On a server (`patina-server`)

Figures can also live in a server project, built by an agent over the
server's `/mcp` (Claude Desktop with `patina-server` connected, say) with no
viewer at all. The panels are project slides, named by id, so a figure shows
only slides of its own project, and only to people who may see the project.

| Tool | What it does |
|---|---|
| `list_figures` | The project's figures |
| `create_figure` | Start one, at a preset width (`single`, `one-half`, `one-half-wide`, `double`, `a4`, `letter`) or `width_mm`, with `columns`, `dpi` and letter style |
| `add_figure_panel` | A region of a slide (`slide`, `region`; the whole slide when left out), with the slide's saved display settings and, for multiplex slides, the `channels` to show; or a magnified inset with `inset_of` and `region` |
| `update_figure_panel` | Caption, scale bar, inset colour, region, channels, position (`to`, `by`), marks (`mark`, `clear_marks`) |
| `remove_figure_panel`, `set_figure`, `delete_figure` | As named |
| `get_figure` | Panels with letters and placement, the [checks](#checks), a draft legend and methods text, and the revision |
| `preview_figure` | A small PNG (96 dpi), optionally as seen with a colour-vision deficiency |
| `export_figure` | PNG (as an image), TIFF or SVG (as an embedded file) at print resolution, with the checks after rendering, the legend and the methods text |

A prompt such as "In the tonsil project, make Figure 2 at double-column
width: the H&E overview of slide 1, an inset on the germinal centre, and the
multiplex slide with DAPI and PanCK; then show me the issues and export it
as TIFF" is enough; the agent finds regions with `slide_info` and `get_tile`.

The same figures are routes under `/api/v1/projects/{p}/figures` (see the
[API reference](api.md)); people download an export from
`.../figures/{f}/export?format=tiff`, and `format=json` returns what an
export records beside the file. The rules:

- Seeing figures needs the right to see the project; making one needs the
  right to annotate it; changing or deleting someone else's figure needs the
  right to edit other people's annotations.
- Every change can name the revision it was made from (`base_revision`); a
  newer one on the server is a conflict, never an overwrite.
- Exports are at most 60 megapixels (183 x 240 mm at 600 dpi fits).
- Creating, exporting and deleting a figure go in the audit log; a deleted
  figure's definition is kept there.

The desktop app and the server share the editing code (`patina_figure::edit`),
so both take the same arguments and refuse the same mistakes. Server figures
do not yet open in the desktop app's Figure mode.

## Not yet

- Opening a server project's figures in the desktop app's Figure mode.
- PDF export (SVG converts to PDF in any vector editor).
- Per-panel channel subsets for a "single channels in greyscale beside the
  merge" layout in one step; today, add the panel once per channel with the
  channels you want shown.
