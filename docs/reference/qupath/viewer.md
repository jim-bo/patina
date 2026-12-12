# QuPath: viewer

The viewer is where users spend most of their time: a pannable, zoomable
canvas over a multi-resolution whole-slide image, with overlays for objects
and analysis results. QuPath's viewer is fast enough that many people use it
only as a slide viewer. That is also Patina's first daily-use goal (P1).

![QuPath main window with an H&E slide, the overview thumbnail top right and the scale bar bottom left](../images/qupath/steps_overview.jpg)

*QuPath main window. Source: [QuPath docs, First steps](https://qupath.readthedocs.io/en/stable/docs/starting/first_steps.html), CC BY 4.0.*

Sources: [Viewing images](https://qupath.readthedocs.io/en/stable/docs/starting/viewing.html),
[Images concepts](https://qupath.readthedocs.io/en/stable/docs/concepts/images.html),
[Commands: View menu](https://qupath.readthedocs.io/en/stable/docs/reference/commands.html).

## Navigation

### Pan and zoom

- **What it is:** Drag to pan, scroll to zoom around the cursor. Preset zoom
  levels (400%, 100%, 10%, 1%), zoom to fit, zoom in/out commands.
- **How users use it:** Mouse drag and wheel by default. Spacebar switches
  temporarily to the Move tool while another tool is active. Arrow keys pan
  (or step z and t on stacks; or move between TMA cores).
- **Patina:** **MVP (P0/P1).** Pan and zoom exist in P0. P1 should add zoom
  around cursor, presets, fit, and keyboard panning.

### Trackpad, touch and tablet gestures

- **What it is:** Optional pinch-zoom, two-finger scroll and rotate gestures.
  Pressure-sensitive brush size on graphics tablets via an extension.
- **How users use it:** Toggled under a gestures menu; Shift+scroll to zoom
  when scroll gestures pan.
- **Patina:** **MVP (P1)** for trackpad pinch and scroll (egui gives us
  these), **Later** for rotate gestures and tablet pressure.

### Overview (navigator) thumbnail

- **What it is:** A clickable thumbnail of the whole slide in the viewer corner
  with a rectangle showing the current field of view.
- **How users use it:** Click a spot to jump there. Toggle with a menu item.
- **Patina:** **MVP (P1)**, already planned.

### Rotate view

- **What it is:** Rotates the display only; image coordinates do not change.
- **How users use it:** View > Rotate image, or rotate gesture.
- **Patina:** **Later.** Useful for slides scanned upside down, but every
  overlay and tool must then handle rotated screen space.

### Multi-viewer grid and synchronised viewers

- **What it is:** Split the window into a grid (1x2, 2x2, 3x3, add/remove rows
  and columns), open a different image in each, optionally lock pan and zoom
  together and match resolutions. A viewer can be detached into its own window.
- **How users use it:** View > Multi-view; drag an image from the project list
  into a viewer. Common for comparing serial sections (H&E next to IHC).

![Two slides side by side in a 1x2 viewer grid](../images/qupath/multiview.jpg)

*Multi-view grid. Source: [QuPath docs, Viewing images](https://qupath.readthedocs.io/en/stable/docs/starting/viewing.html), CC BY 4.0.*

- **Patina:** **Later** (after v0.1). High value for pathologists, but not
  needed for a first single-slide workflow. Design the viewer as a widget that
  can be instantiated more than once from the start. Proposed for Phase 7
  (Compare) with registration-aware linking: see
  [../viewer-research/synced-panes.md](../viewer-research/synced-panes.md).

### Mini viewer

- **What it is:** A small window showing the area around the cursor at a
  different zoom, so you can see detail and context together.
- **Patina:** **Later.**

### View tracker

- **What it is:** Records pan and zoom movements over time for playback and
  analysis (for example, studying how pathologists read slides).
- **Patina:** **Skip** for now. Niche research feature.

## Display

### Brightness, contrast, gamma and channel display

- **What it is:** Per-channel min/max display range, colour (lookup table) and
  visibility; a histogram per channel; a global gamma. Only the display
  changes, never the pixel data. Settings can be saved and reused.
- **How users use it:** View > Brightness/Contrast. Drag the min/max sliders or
  type values; double-click a channel to rename or recolour it; tick channels
  on and off. "Auto" sets the range from percentiles.
- **Patina:** **MVP (P1)** for contrast and gamma on RGB and a few channels
  (already planned). The full channel table belongs with multiplex, see
  [multiplex.md](multiplex.md).

### Colour deconvolution display (brightfield)

- **What it is:** For H&E or H-DAB images, show a single stain channel
  (hematoxylin, eosin, DAB) or optical density sum instead of RGB, using the
  image's stain vectors.
- **How users use it:** Pick the channel in Brightness/Contrast after setting
  the image type and stains.
- **Patina:** **MVP (P4)**, together with stain vectors in detection. Cheap
  once deconvolution exists.

### Interpolation

- **What it is:** Smooth (bilinear) or nearest-neighbour rendering when zoomed
  beyond 100%.
- **Patina:** **MVP (P1).** A setting on the texture sampler.

### Overlays: scale bar, cursor location, counting grid

- **What it is:** Scale bar in microns; a readout of cursor position (x, y in
  pixels and microns) and the pixel value under it; a regular counting grid
  with configurable spacing.
- **How users use it:** Toggle each from the View menu or toolbar.
- **Patina:** **MVP (P1)** for scale bar and cursor readout (scale bar is
  already planned). **Later** for the counting grid.

### Object display options

- **What it is:** Show or hide annotations, detections and TMA cores
  separately (shortcuts A, H, G); fill or outline; show names; draw cells as
  boundary, nucleus, both or centroids only; global overlay opacity; show
  object connections (for Delaunay graphs); show the pixel classification
  overlay.
- **Patina:** **MVP (P2)** for show/hide, fill and names; **MVP (P4)** for
  cell display modes and opacity; **Later** for object connections.

### Slide label and associated images

- **What it is:** Show the slide label or macro image stored in the slide file.
- **Patina:** **MVP (P1)** if the reader exposes associated images (wsi-rs and
  OpenSlide both do). Useful for identifying slides; note that labels can hold
  patient identifiers.

## Multidimensional images

### Z-stacks and time series

- **What it is:** Sliders for z-slice and time point at the top left of the
  viewer; arrow keys step through them. v0.6 added a z-projection overlay
  (for example maximum intensity).
- **Patina:** **Later.** Pathology slides are almost always 2D. Keep `z` and
  `t` in the tile address from P1 so this is not a breaking change.

## Window and utilities

### Command list (command palette)

- **What it is:** A searchable list of every command (Ctrl/Cmd+L), plus a list
  of recently used commands.
- **How users use it:** Type part of a command name and press Enter. Many
  power users never touch the menus.
- **Patina:** **MVP (P1).** Falls out of the planned command registry.

### Log, memory monitor, input display

- **What it is:** A log window for errors; a memory and cache monitor with a
  "clear cache" button; on-screen display of key presses for demos.
- **Patina:** **MVP (P1)** for the log window (also helps bug reports).
  **Later** for the memory/cache monitor. **Skip** input display.

### Preferences

- **What it is:** A searchable preferences pane (appearance, tile cache size,
  default colours, undo limit, locale, and many extension settings).
- **Patina:** **MVP (P1)** for a minimal settings file and panel; grows with
  each phase.

### Keyboard shortcuts

- **What it is:** Single-key shortcuts while the viewer has focus: tools (M, R,
  O, L, P, V, B, W, period), display toggles (A annotations, H detections, F
  and Shift+F fill, C pixel classification, number keys toggle channels), and
  menu shortcuts (Ctrl+L command list, Shift+C brightness/contrast, Ctrl+S
  save). Source: [Shortcuts](https://qupath.readthedocs.io/en/stable/docs/reference/shortcuts.html).
- **Patina:** **MVP (P1/P2).** Reuse QuPath's keys where they do not clash,
  so QuPath users feel at home. Bind them through the command registry so
  they can be remapped later.
