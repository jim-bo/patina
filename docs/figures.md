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

## Not yet

- Figure tools on the server's `/mcp` (`patina-server`) and figures kept in
  server projects.
- PDF export (SVG converts to PDF in any vector editor).
- Per-panel channel subsets for a "single channels in greyscale beside the
  merge" layout in one step; today, add the panel once per channel with the
  channels you want shown.
