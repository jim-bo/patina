# Trident folders

[Trident](https://github.com/mahmoodlab/TRIDENT) is a program from the Mahmood Lab
that finds the tissue on whole slides, cuts it into patches and describes each patch
with a foundation model. Patina opens the folder it writes, so that you
can see what it found on the slide, correct it, and give it back.

Patina is a separate project: Trident's authors don't make or endorse it, and none
of Trident's code is in it. You install and run Trident yourself, under its own
licence (CC BY-NC-ND 4.0: non-commercial use, and no sharing of changed copies).
This works in the Mac app and was tested with folders from Trident 0.3.2.

![A slide with Trident's tissue outlines and patches, and the Trident folder window](screenshots/trident.png)

## Look at what it found

1. Open **File > Open Trident folder…** and choose the folder you gave Trident as
   `--job_dir`.
2. Click a slide in the list. It opens from where Trident read it. If the slide
   has moved, open it yourself: Patina recognises it by its name and size.

- **The tissue outlines** become annotations of class *Tissue*, in their own section of the
  **On this slide** panel. Undo takes them away again.
- **The patches** are drawn over the slide. They are only drawn, not kept as cells or
  annotations, so no count changes. When a slide has several sets, choose
  one under **Patches**.
- **The window says how it was made**: which tissue finder ran, with which settings, and
  which encoders described the patches. Older versions of Trident kept no such record, and
  then it says that. The outlines keep this record in your project.

Check the outlines before you use the features. Look for pale tissue that was missed, and for pen marks,
folds and bubbles that were taken for tissue.

## Correct the outlines

1. Change the outlines with the [Annotate tools](getting-around.md), delete the wrong ones, and
   draw what is missing with the class *Tissue*.
2. Press **Save corrected outlines**. All *Tissue* outlines on the slide go
   into the folder. If you ran Patina's [slide QC](workflows.md), you can save its
   outlines instead.
3. Run Trident's `coords` step again with a new `--coords_dir`, then its `feat` step with
   the same one. Trident skips slides that already have patches, so without
   a new folder it keeps the old ones. Until then Patina marks the old
   patches as made before the change.

What Trident found itself is kept the first time you save, as
`contours_geojson/SLIDE.geojson.before-patina`.

An AI agent can do all of this too, and asks you before it saves outlines.

## What it does not do

- It does not start Trident.
- It does not show the features themselves.
- Two slides with the same name in different folders share one entry in Trident's
  output. Patina refuses the entry when the slide's size differs.
