# What makes a good digital pathology figure: research notes for Figure mode

Compiled 2026-12-17 as input to planning Patina's Figure mode (build a multipanel figure from several images). What was built is described in [Figure mode](../figures.md).
Literature found via PubMed and web search; DOIs and links are in the reading list at the end.

## The short version

The sources agree on a small set of rules, and almost every one is something software can enforce or default:

1. **Every panel carries correct scale information.** A scale bar computed from pixel size, legible at print size, placed consistently (bottom right is the common convention), on a contrasting box or outside the image.
2. **Insets are marked on their parent image** with a high-contrast box, the magnified view sits beside the full field, and the marks stay correct after export.
3. **Comparable panels use identical display settings.** No auto-contrast, no clipping, nonlinear changes (gamma) disclosed. Adjustments apply to the whole image.
4. **Colour is accessible.** Avoid red/green and green/blue pairs; cyan/magenta (and yellow) are safest; show single channels in greyscale beside the merge; label each colour on the figure.
5. **Brightfield colour is faithful.** White balance on true background, flat-field (even illumination), consistent stain appearance between panels; colour-managed output (sRGB).
6. **Pixels are never resampled or recompressed along the way.** Keep the source, place images at the needed size, render once at the final dpi; avoid lossy JPEG.
7. **The figure is sized for the journal.** Column widths (Nature: 89 / 120-136 / 183 mm), 5-7 pt sans-serif text, 8 pt bold panel letters, at least 300 dpi for photographic content, RGB, vector text and lines.
8. **Annotations are sparse and explained.** Arrows, outlines and labels point at key features; every symbol, colour, stain and abbreviation is defined on the figure or in the legend; the legend states species, tissue and stain for each panel.
9. **The figure is reproducible.** It records which slide, region, magnification, channels and display settings each panel came from, and every processing step can be disclosed in methods.

## What each source contributes

### Jambor et al. 2021, PLoS Biology: "Creating clear and informative image-based figures for scientific publications"
Audit of 580 papers in top journals. Only 2-16% of papers met all good-practice criteria. Complete scale information on all images in only 28-55% of papers; inset positions were wrong or missing in up to about 40%; 21-45% of papers had images not readable by deuteranopic readers.
Recommendations:
- Scale bars on every image, not thin or short, contrasting with the image or in a box or outside it, with large legible units.
- Mark the inset origin with high-contrast (black or white) lines; check the marks did not shift on export.
- Colour: cyan/magenta best; avoid green/red and green/blue; show separate channels in greyscale next to the merge; test with a colourblind simulator; check greyscale contrast; avoid dark hues on black.
- Annotations: limit to key features; pair colour with shape or line style; define abbreviations on the figure.
- Legends: species, tissue or object for every panel; explain every label, colour, stain and inset.

### Schmied and Jambor 2021, F1000Research: "Effective image visualization for publications - a workflow using open access tools and concepts"
Practical Fiji workflow; reads like a spec for a figure tool:
- Work on a duplicate; keep visualisation separate from quantification.
- Fixed identical brightness/contrast for compared images; no auto buttons; no clipping of highlights; disclose nonlinear changes.
- Avoid rotation (it interpolates); size the figure in layout, not by resampling.
- Crop to the result but never remove data that changes interpretation; show where an inset comes from.
- Single channels in greyscale (inverted greyscale works on white pages); declare any false-colour LUT.
- Scale bar with units on every image; label colours and symbols inside the image.
- Archive as TIFF, final as PNG/PDF; avoid JPEG; watch bit-depth conversions; 300 dpi RGB is the common requirement.

### Schmied et al. 2024, Nature Methods (QUAREP-LiMi): "Community-developed checklists for publishing images and image analyses"
The consensus checklist, in three tiers (minimal, recommended, ideal) covering image formatting, annotation, colour, data availability and analysis reporting. A good candidate for a built-in "figure check" that grades a figure against the minimal tier.

### Journal-level pathology guidance
- **Toxicologic Pathology guidance (via NIEHS "Publication images: the good, the bad and the impossible")**: even illumination, focus and white balance must be right at capture and cannot be rescued later; highest resolution; submit originals, not images pulled from PowerPoint; panel letter lower left, scale bar lower right; acceptable edits are illumination balancing, removing background artifacts, cropping borders and mild sharpening; brightening to hide poor exposure and removing scale bars are not.
- **PathologyOutlines "How to take and edit images"**: clean slide, flat-field correction, capture large and downscale (never upscale), white balance with a levels eyedropper on true white background or a vessel lumen, mild unsharp mask, edit only to remove dust or debris; arrows, insets and collages are fine.
- **Aeffner et al. 2019, ILAR Journal: "Digital microscopy, image analysis, and virtual slide repository"**: side-by-side panels of serial sections or different stains on the same tissue; a whole-slide overview with a marker for the magnified region; review on a colour-calibrated display; consider supplying the whole slide as a supplement.
- **Current Protocols 2023, "A primer for research scientists on assessing mouse gross and histopathology images"**: a good pathology image has quality, composition and correct interpretation; IHC panels need controls and the legend should address distribution, intensity and localisation; includes a checklist.
- **UW Digital Microscopy "Making figures for publication"**: ppi vs dpi; no resampling; add scale bars from pixel size; same adjustments for all images including controls; layers so originals stay intact; even gutters; record every step.

### Image integrity
Cromey 2010 ("Avoiding twisted pixels"; "Digital images are data") and Rossner and Yamada 2004 (JCB): adjustments must apply to the whole image, controls get the same treatment, no selective enhancement, splicing of separate images must be shown with a visible divider, and the original must be retained. Most publishers (Springer Nature, Elsevier, Cell Press) now screen for this.

### Colour in brightfield
Revie et al. 2014, "Color management in digital pathology" and the Clarke and Treanor review "Colour in digital pathology": scanner, compression and display all shift colour; display-only ICC profiles do not correct scanner differences. For figures this means honouring a slide's embedded ICC profile, converting to sRGB on export, and keeping panels from the same scanner/stain looking consistent.

### Multiplex and storytelling
- **Rashid et al. 2022, Nature Biomedical Engineering (Minerva)**: guided "waypoints" each with field of view, channel group, arrows and text; pre-defined channel groups; links from plots (UMAP) back to image positions; segmentation overlays to show errors. Useful as an interactive companion to a static figure.
- **Schapiro et al. 2022, Nature Methods (MITI)**: reporting standard for multiplexed tissue images; channel and reagent metadata (antibody, RRID) that a figure legend could draw from.

### Journal specifications (Nature as an example)
89 mm single column, 120 or 136 mm 1.5 column, 183 mm double, 247 mm full page depth; sans-serif (Arial/Helvetica) 5-7 pt; panel letters 8 pt bold lowercase; photographic content at least 300 dpi at final size; RGB; text and lines kept as vectors; no upscaling. Other journals differ in details (Cell, Science, JAMA, Modern Pathology), so presets are better than one hard-coded spec.

### Prior art in tools
- **OMERO.figure**: the closest model. Panels link to the source image rather than copying pixels; per-panel rendering settings (channels, LUTs, ranges) are stored, not baked in; crops are non-destructive; scale bars from pixel size are vector objects; dpi computed from on-page size; PDF (vector labels) and TIFF export; the figure file can be regenerated from the originals. It also offers labels from image metadata and insets from ROIs (from my knowledge of the tool; not rechecked in this pass).
- **FigureJ / ScientiFig** (Fiji plugins), Inkscape/Illustrator for assembly; Color Oracle for colourblind simulation.

## What this suggests for Patina's Figure mode (for the planning step)

- **Panels are live references, not screenshots**: slide id, region, level/magnification, channels and display settings, so a figure can be re-rendered at any dpi and audited later. This mirrors OMERO.figure and fits Patina's project and MCP model.
- **Auto scale bars** from slide pixel size, consistent position and style across panels, always on by default, with a warning if a panel has none.
- **Inset tool**: draw a box on a parent panel, get a linked zoom panel; the box colour and position follow edits; optional connector lines.
- **Shared display settings**: "lock settings across panels" for comparisons; flag panels whose settings differ; never auto-contrast silently.
- **Colour guards**: colourblind simulation preview (deuteranopia/protanopia/tritanopia), warnings on red/green pairs, one-click "split channels in greyscale + merge" layout, channel legend generated from channel names.
- **Brightfield helpers**: white balance from a picked background point, applied to the whole panel and recorded; honour ICC profile; sRGB export.
- **Journal presets**: page width, font sizes, panel letter style and minimum dpi; a resolution check that warns when a panel would be upsampled at its placed size.
- **Annotation layer**: arrows, outlines, text, existing Patina annotations and detections as overlays, consistent stroke widths in mm.
- **Exports**: vector PDF/SVG with embedded rasters at target dpi, plus TIFF; a sidecar (JSON) with the provenance and a generated methods/legend paragraph listing slides, stains, magnification, adjustments.
- **Figure check**: run the QUAREP-LiMi minimal checklist and the Jambor criteria as an automated lint before export.
- **Optional**: export a Minerva-style interactive story from the same figure definition (waypoints = panels).

## Reading list

- Jambor H, et al. Creating clear and informative image-based figures for scientific publications. PLoS Biol 2021;19(3):e3001161. https://doi.org/10.1371/journal.pbio.3001161 (PubMed 33788834)
- Schmied C, Jambor HK. Effective image visualization for publications - a workflow using open access tools and concepts. F1000Research 2020/2021;9:1373. https://pmc.ncbi.nlm.nih.gov/articles/PMC7931257/
- Schmied C, et al. Community-developed checklists for publishing images and image analyses. Nat Methods 2024;21(2):170-181. https://doi.org/10.1038/s41592-023-01987-9 (PubMed 37710020)
- Aeffner F, et al. Digital microscopy, image analysis, and virtual slide repository. ILAR J 2018;59(1):66-79. https://pmc.ncbi.nlm.nih.gov/articles/PMC6927898/
- A primer for research scientists on assessing mouse gross and histopathology images in the biomedical literature. Curr Protoc 2023;3(9):e891. https://doi.org/10.1002/cpz1.891
- NIEHS / Toxicologic Pathology. Publication images: the good, the bad and the impossible. https://www.niehs.nih.gov/research/atniehs/labs/cmp/image-analysis/publication_images_the_good_the_bad_and_the_impossible_508.pdf
- NIEHS. Image ethics: to adjust or not to adjust. https://www.niehs.nih.gov/sites/default/files/research/atniehs/labs/cmp/image-analysis/image_ethics_to_adjust_or_not_to_adjust_508.pdf
- PathologyOutlines. How to take and edit images. https://www.pathologyoutlines.com/imagehowto.html
- UW Digital Microscopy. Making figures for publication. https://depts.washington.edu/digmicro/process_pdf/Making%20Figures%20for%20Publication.pdf
- Cromey DW. Digital image ethics (handout and papers). https://microscopy.arizona.edu/learn/digital-image-ethics
- Revie WC, et al. Color management in digital pathology. Anal Cell Pathol 2014. https://pmc.ncbi.nlm.nih.gov/articles/PMC4334042
- Clarke EL, Treanor D. Colour in digital pathology: a review. https://eprints.whiterose.ac.uk/id/eprint/105136/
- Rashid R, et al. Narrative online guides for the interpretation of digital-pathology images and tissue-atlas data. Nat Biomed Eng 2022. https://pmc.ncbi.nlm.nih.gov/articles/PMC9079188
- Schapiro D, et al. MITI minimum information guidelines for highly multiplexed tissue images. Nat Methods 2022. https://pmc.ncbi.nlm.nih.gov/articles/PMC9009186
- Nature final artwork guide. https://nature.com/documents/nature-final-artwork.pdf ; Nature research figure guide https://research-figure-guide.nature.com/
- OMERO.figure. https://www.openmicroscopy.org/2018/02/08/figure.html ; guide https://omero-guides.readthedocs.io/en/latest/figure/docs/omero_figure.html
- Nature Index blog: 3 ways to make your scientific images accurate, informative and accessible. https://www.nature.com/nature-index/news/three-ways-to-make-your-scientific-images-accurate-informative-accessible
