# Viewer layout mockups

Clickable mockups of the web slide viewer, for trying layouts in minutes
instead of rebuilding the app. Svelte, like `web-shell/`, so a layout that is
chosen can move there. Nothing here ships, and `web-shell/` does not use it.

* `src/layouts/`: one file per layout (Together combines Canvas and Task; it is the current direction).
* `src/parts/`: the controls they share (channels, annotations, cell types, …).
* `src/lib/state.svelte.js`: the shared state; switching layouts keeps the view.
* `src/lib/gl.js` and `src/parts/Stage.svelte` stand in for the Rust canvas.

Try it: `npm install && npm run dev`. The built page is `npm run build`, `dist/`.

## Pictures

`public/data/` (20 MB, not committed) is cut from public slides: Orion CRC33_01
(immunofluorescence, H&E, cell mask and table; Lin, Chen, Campton et al. 2023)
and CAMELYON16 `tumor_091` with its pathologist contours. Each slide has a
low-resolution whole and one sharp area. To cut it again, run the files in
`scripts/` in one scratch folder that has an `out/` in it, with
`cells.csv` (the Orion cell table) and `cam.xml` (the CAMELYON16 contours)
beside them, in this order: `whole`, `det`, `proc`, `cells.npy` from the table,
`cells2`, `thumbs`, `hist`. Then copy `out/` to `public/data/`.

The Orion annotations and the marker cut-offs behind the cell types are
examples made for the mockup, not published labels.
