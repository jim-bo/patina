<!-- Generated from the command registry by a test in crates/patina-app/src/extensions.rs. Do not edit by hand: run
     PATINA_UPDATE_DOCS=1 cargo test -p patina-app --lib commands_reference -->

# Command reference

Every action in Patina is a registry command: menus, shortcuts, `--automation` scripts and agents all run the same ones. An MCP tool's name is the command id with `.` and `-` replaced by `_` (see [mcp.md](mcp.md)). This list covers the commands built into the desktop app; the browser build leaves out the desktop-only ones and study commands, and compiled-in extensions add their own.

Columns: **Args** marks commands that take a JSON object of arguments (its schema is in the MCP tool list); **Read** marks pure queries, which are never logged or undone; **Notes** marks commands that are not MCP tools (they need the keyboard or a file dialog) and those the browser build leaves out.

## `analysis`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `analysis.detect-dialog` | Detect cells… |  |  |  | Open the cell detection dialog for the selected annotation. |
| `analysis.detectors` | List detectors | yes | yes |  | List the cell detectors (models) this build has, whether each can run, their parameters, and cautions: why each may do badly on the open slide (too coarse, or a stain it wasn't trained on). default is the one used when none is named. With the open brightfield slide's stain (null when not known); for a slide on a server, also the server's (server_detectors). |
| `analysis.detect` | Detect cells | yes |  |  | Start cell detection in the background on an area annotation, a rectangle or the whole slide, here or on the slide's server. Detections already inside the region are replaced. Poll analysis.status or call wait. |
| `analysis.download-models-dialog` | Download models… |  |  |  | Open the dialog to download detection models and choose the data folder. |
| `analysis.list-models` | Models available to download | yes | yes | desktop only | List the models a source offers, with licences, sizes and whether each is installed. |
| `analysis.download-models` | Download models | yes |  | desktop only | Download models into the data folder's models folder in the background, checking each file's SHA-256. Poll analysis.download-status or call wait; new models then appear in analysis.detectors. |
| `analysis.download-status` | Model download status | yes | yes | desktop only | Progress of the running model download, or the outcome of the last one. |
| `analysis.status` | Analysis status | yes | yes |  | Progress of the running analysis, or the outcome of the last one. |
| `analysis.cancel` | Cancel analysis |  |  |  | Stop the running analysis; detections stay as they were. |

## `anatomy`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `anatomy.dialog` | Outline anatomy… | yes |  |  | Open the dialog that outlines organs, bones, muscles and vessels on the CT series open. |
| `anatomy.outline` | Outline anatomy | yes |  |  | Have a model (TotalSegmentator) outline up to 117 organs, bones, muscles and vessels on the CT series open, and work out their volumes. It runs in the background on this computer for a few minutes and needs about 6 GB of memory: ask anatomy.status how far it is, then read anatomy.volumes. The first run downloads the network from its authors (about 200 MB). The outlines are kept with the scan and start hidden; series.structure shows them. They replace earlier ones from here, which edit.undo brings back. Nobody has checked them: say so whenever you report them. |
| `anatomy.status` | Anatomy progress | yes | yes |  | How far anatomy.outline is, or how the last run ended. |
| `anatomy.cancel` | Cancel outlining anatomy | yes |  |  | Stop anatomy.outline. Outlines from before stay as they were. |
| `anatomy.volumes` | Anatomy volumes | yes | yes |  | The structures a model outlined on the series open, with their volumes in mL. reaches_end_of_scan means part of it may lie outside the scan, so that its volume may be too small. A structure that is not listed was not found, which does not mean it is absent. Nobody has checked these. |
| `anatomy.export-volumes` | Save anatomy volumes… | yes | yes |  | Write the volumes of the anatomy outlined on the series open as CSV. |
| `anatomy.export` | Save anatomy outlines… | yes | yes |  | Write the anatomy outlined on the series open as a DICOM Segmentation, which other programs read. It names the patient as the scan does. |
| `anatomy.remove` | Remove anatomy outlines | yes |  |  | Remove the anatomy outlined on the series open. Undo brings it back. |

## `catalog`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `catalog.browse` | Data catalog… | yes |  | not an MCP tool | Show the Data catalog: search public datasets where their publishers keep them, see a dataset's slides, and add them to a project (streamed) or keep a local copy. |
| `catalog.search` | Search public datasets | yes | yes |  | Search the public dataset catalog. Returns the matching datasets (best first) with their licence, size, contents and how they load, and every facet's values with how many datasets each would match. |
| `catalog.list` | List public datasets | yes | yes |  | The public datasets in the catalog: id, title, licence, terms, slide count, size and source. Patina never hosts these; it reads them from their publishers. |
| `catalog.show` | Show a public dataset | yes | yes |  | One dataset: licence and note, citation, description, file rules, and the last resolve if any. |
| `catalog.access` | Check access to a public dataset | yes | yes |  | Whether the person can read a dataset whose publisher asks each reader to accept terms first (access:needs-access in catalog.search), and what is missing. The person accepts the terms and connects their account themselves, in the Data catalog window; an agent cannot do it for them and must not ask for their token. |
| `catalog.resolve` | Resolve a public dataset | yes |  |  | List the dataset's source and save a lock file (URL, size, checksum, case, slide, role, licence and action per file). Read-only at the source; reports drift since the last lock. |
| `catalog.slides` | Slides of a public dataset | yes | yes |  | The slides of a resolved dataset with their fields (from the lock and, for IDC datasets, the slide table), filtered by words and field terms, with the fields worth choosing by and their counts. |
| `catalog.open` | Open a public slide | yes |  |  | Open a slide or a scan from a public dataset. A slide streams from its source with range requests and a local block cache (nothing is downloaded whole). A CT, MRI or PET scan, or a Xenium or Visium HD run, is fetched whole into the config folder in the background (follow with catalog.job); then the scan opens in the slice viewer, and the run as a slide with its cells and genes. A slide opens by itself, in the slide library: an open project stays open behind it (go.projects goes back to it), and catalog.add-open adds the slide to it. Give id and slide (a scan or a run by its key), or url. |
| `catalog.section` | Go to a section of the stack | yes |  |  | Open another section of the same stack, when the open slide is one of a series of sections through the same tissue (the catalog's htan-em-stacks; state's stack then says which section it is, of how many). The view and the display settings stay. Each section is a slide of its own in the slide library, with its own annotations, and is fetched when it is opened (12 to 92 MB). The sections are as the publisher aligned them. |
| `catalog.add-open` | Add the open slide to the project | yes |  |  | Add the slide that was opened by itself (catalog.open, or a slide file from disk) to the project that was open before it, and show it there. Refused when no project is open behind it. |
| `catalog.previous-section` | Previous section of the stack | yes |  |  | Open the section before this one in the stack it belongs to, with the view kept. |
| `catalog.next-section` | Next section of the stack | yes |  |  | Open the section after this one in the stack it belongs to, with the view kept. |
| `catalog.job` | Data catalog job | yes | yes |  | The Data catalog's background job, if one runs: annotation layers being fetched and added, an add to a server, or a scan being fetched. {running, label, done, total, unit} while it runs; {running: false, result or error} once it ends. |
| `catalog.stop` | Stop the Data catalog job | yes |  |  | Stop the Data catalog's background job. What is done stays; adding again picks up the rest. |
| `catalog.plan` | Plan adding public slides | yes | yes |  | What catalog.add-to-project with the same arguments would do, without doing it: where the slides go, how many slides, cases and datasets, their size at the source (they stream; nothing is copied), slides that are download-only and left out, each annotation layer's slides and the bytes still to fetch for it against the free disk space (fits), and whether the slides are checked for PHI (by default not: public data is marked public_source). Use it before a large load. |
| `catalog.add-to-project` | Add public slides to project | yes |  |  | Add a resolved dataset's streamable slides to the open project (or the library when none is open). Each slide's entry gets the catalog's case, label, stain, licence and file as key-values under source catalog:&lt;id&gt;, and slides go into a dataset per label. The dataset's annotation layers (such as CAMELYON16's tumour contours) come too, as locked annotations credited to their maker, unless layers says otherwise. Slide images are not downloaded or changed. |
| `catalog.keep-copy` | Keep a local copy | yes |  |  | Keep a local copy of a public study (or chosen slides of it) on this computer or an attached drive. It returns at once: slides open right away by streaming, the files download in the background (checked, resumed after a restart), and each slide is read from its file once that is there, with its annotations and links unchanged. Slides somebody opens are fetched first. Refused when it does not fit with 1 GB to spare. Calling it again with other slides adds them to the copy. Follow with catalog.copies. |
| `catalog.copies` | Local copies | yes | yes |  | The studies kept on this computer: folder, state (checking, downloading, waiting, paused, incomplete, complete), files and bytes done of the total, speed, why one waits, and files that could not be had. |
| `catalog.pause-copy` | Pause a local copy | yes |  |  | Pause the download of a local copy, or carry on with it. What is there stays and is used. Only a person can delete a copy, in the Data catalog. |
| `catalog.add-layer` | Add annotation layers | yes |  |  | Put a public dataset's annotation layers on the open project's slides from that dataset (matched by source URL). Each layer file is fetched once into the config folder, checked against the lock, and becomes locked annotations credited to their maker, with ids catalog-&lt;dataset&gt;-&lt;layer&gt;-&lt;n&gt;; detection layers (such as IDC's nuclei on TCGA slides) become detections whose parent is &lt;dataset&gt;/&lt;layer&gt;. Adding a layer again replaces its shapes or detections; other annotations and detections stay. |

## `cellsets`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `cellsets.list` | List sets of cells | yes | yes |  | The open slide's current cells and the sets of cells kept beside them, each with its name, number of cells and the model that found it. The other commands on cells (detections.*, multiplex.*, explore.*) work on the current ones. When another model takes the place of the current cells, those are kept as a set by themselves. |
| `cellsets.keep` | Keep a copy of the cells | yes |  |  | Keep the current cells as they are now, with their classes and measurements, as a set beside the current ones. With Undo. |
| `cellsets.add` | Add a set of cells | yes |  |  | Add cells found elsewhere as a set of their own, without touching the current ones. With Undo. |
| `cellsets.use` | Switch to a set of cells | yes |  |  | Make a kept set the current cells, to measure, classify and explore. The cells that were current are kept as a set in turn, so nothing is lost. With Undo. |
| `cellsets.set` | Show a set of cells | yes |  |  | Show or hide the outlines of a kept set over the current cells, in a colour of its own. Only in this window. |
| `cellsets.rename` | Rename a set of cells | yes |  |  | Give a set of cells another name. A kept set gets another id with it. With Undo. |
| `cellsets.remove` | Remove a set of cells | yes |  |  | Remove a kept set of cells from the slide. The current cells stay. With Undo. |
| `cellsets.compare` | Compare two sets of cells | yes |  |  | Compare the current cells with a kept set: how many cells both have, how many only one has, and how their classes agree on the shared ones. Cells are paired by how close their centres are, only in the area searched for both sets when that is recorded. It says nothing about the outlines, and neither set is the truth. |

## `channels`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `channels.views` | List channel views | yes | yes |  | List the open slide's channel views (named channel sets such as "Immune 1"): their markers, whether they fit this slide's channels, markers it lacks, where they came from and which one is on screen. |
| `channels.view` | Show channel view | yes |  |  | Show a channel view: its channels on in its colours and every other channel off (ranges stay as they are). |
| `channels.save-view` | Save channel view | yes |  |  | Save the channels shown now, with their colours, as a named view of this slide. |
| `channels.delete-view` | Delete channel view | yes |  |  | Delete a channel view from this slide. |
| `channels.clean-names` | Clean channel names | yes |  |  | Clean channel names and groups for a public dataset's slide, from the mapping Patina ships for it: each published name with its marker, dye, antibody, what it shows and the sources. For slides Patina ships none for, the project's own mapping, drafted with mapping.draft. The file and its own names never change. |

## `classify`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `classify.dialog` | Pixel classifier… | yes |  |  | Open the pixel classifier dialog: the open slide's annotation classes to learn from, and the classifiers kept. Returns both. |
| `classify.train` | Train pixel classifier | yes |  |  | Train a pixel classifier on the area annotations of the given classes on slides (default the open slide): a random forest on stain, texture and edge features at one resolution, or with a model, a classifier on what the model sees. Slides with the pair Classifier use = held out are never learnt from; the areas drawn on them score the result. Kept in the settings folder; returns its accuracy on held-back examples and its score on the held-out slides. |
| `classify.pixels` | Apply pixel classifier | yes |  |  | Label every pixel of slides with a pixel classifier: one annotation per class (replacing the classifier's earlier ones) and each class's area in mm² as pairs under source classify. Glass is left out. |
| `classify.score` | Score pixel classifier | yes |  |  | Compare a pixel classifier's map with the areas people drew on the project's held-out slides (pair Classifier use = held out): dice, precision and recall per class, and the share of labelled pixels it gets right. Kept with the classifier. |
| `classify.approve-drafts` | Approve drafted example areas | yes |  |  | Approve the example areas an agent drafted (objects.add with draft) on slides, so classifiers learn from them. A person's to do: refused to agents. |
| `classify.list` | List pixel classifiers | yes | yes |  | The pixel classifiers kept: name, classes, resolution, accuracy, examples per class, the pretrained model it learnt from, whether unapproved drafts were learnt from, and its score on held-out slides. |
| `classify.delete` | Delete pixel classifier | yes |  |  | Delete a kept pixel classifier. Annotations it made stay. |

## `clinical`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `clinical.import` | Import patient data… | yes |  | desktop only | Import a table of patients or samples from a file, joined to slides by their Case value. Every column is kept as published, except those that look as if they identify a person (names, dates, record numbers), which are left out. Call it with dry_run first: suggested lists columns that could give a shared field, how many values fit and which do not. Show the person what you would map, then pass the agreed ones as columns; none are mapped otherwise. The same file again replaces the table and keeps its mapping. |
| `clinical.add-published` | Add published patient data… | yes |  | desktop only | Add the patient and sample tables that the studies of this project's catalog slides published, read from the publisher now (it takes a few seconds). Their columns are already mapped to the shared fields. Each comes with its licence, citation and notes on what cannot be compared; tell the person about them. Adding one again reads it anew. Patina knows such tables for TCGA and a few other studies. |
| `clinical.tables` | Patient data tables | yes | yes |  | The project's tables of patients and samples: where each comes from, its licence, how many rows, every column, and which columns give a shared field. |
| `clinical.patients` | Find patients | yes | yes |  | The project's patients with their slides, scans, samples and shared values, for all studies in it. Each value has the published words beside the comparable one, and detail says what to know before comparing (pathologic or clinical, the grading system). A value of null was published but does not fit the field. With filters, fitting has for each patient shown the ids of the slides that fit: a patient's samples can differ, so use those and not all of their slides. imageless names the patients of the tables that no slide or scan is of: they are in no number here. A measured number with changed was counted before the slide's cells last changed: count them again (clinical.count-cells) before you report it. |
| `clinical.count-cells` | Count cells on slides… | yes |  |  | Put the cells already detected on the project's slides into its patient data, a row for each slide, to compare between patients: how many, the share of each class and of each positive marker, and cells per mm² where the area searched is known. Counts all cells of a slide or, with within, only those inside the outlines of one annotation class: give it to compare densities, because a whole slide has bare glass on it. The answer names the table, the slides left out and those without a density, and why: tell the person about both. Then clinical.tables lists the numbers under measured. Nobody has checked the cells of a model: say so. Counting again replaces the slides' earlier numbers. You can undo it. |
| `clinical.export` | Save patients as a table… | yes |  |  | Save the patients who fit as a table (CSV): a column for each shared field that anyone has a value for, with how it was stated, and for each number in measured. A row for each patient or, with measured numbers, for each scan or slide they were measured on. It holds the patients' names as the project has them, so tell the person where it is. |
| `clinical.summary` | Summarise patients | yes | yes |  | Count the project's patients by each shared field, and estimate how long they lived. Every count comes twice: of all patients, and of those who fit the filters; a field's own chart leaves out the filter on that field. Survival is the Kaplan-Meier estimate in days with a log-rank test, not adjusted for anything: say so when you report it. The person sees the same under the project's Summary tab (go.projects with tab summary). |
| `clinical.fields` | Shared patient fields | yes | yes |  | The fields that can be compared between studies: id, what each means, its unit or its values, with NCI Thesaurus codes. |
| `clinical.map` | Map patient data columns | yes |  |  | Set which columns of a table give a shared field, in place of those it has now. The published values do not change. Agree the mapping with the person first. |
| `clinical.remove` | Remove patient data | yes |  |  | Remove a table of patients or samples from the project. Slides stay. It can be undone until Patina is closed; after that it has to be imported again. |

## `cluster`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `cluster.dialog` | Clusters… | yes |  |  | Set up a Slurm cluster that this computer reaches over SSH, and follow what runs there. |
| `cluster.list` | List clusters and their runs | yes | yes |  | The Slurm clusters set up on this computer, the detectors and encoders each has, and the runs given to them with the state of every slide. |
| `cluster.set` | Set up a cluster | yes |  |  | Add a cluster or change one. Only a person can: the settings are commands that run on it. |
| `cluster.remove` | Remove a cluster | yes |  |  | Forget a cluster and delete the key made for it. Nothing changes on the cluster. Only a person can. |
| `cluster.make-key` | Make a key for a cluster | yes |  |  | Make a new SSH key pair for Patina and one cluster, and return the line to add to authorized_keys there. Only a person can. |
| `cluster.test` | Test a cluster | yes |  |  | Sign in to a cluster and try what a run needs, in the background: Slurm, the folder, the options and the patina-server there. cluster.test-status has the outcome. |
| `cluster.test-status` | How the test of a cluster went | yes | yes |  | Whether the test that cluster.test started is over, and what it found. |
| `cluster.run` | Run on a cluster | yes |  |  | Run cell detection, slide QC or embedding on a Slurm cluster, as one job. Slides the cluster doesn't see are copied there and removed at the end. The results come back to the slides by themselves; follow it with cluster.list. |
| `cluster.cancel` | Cancel a run on a cluster | yes |  |  | Stop a run and remove what it put on the cluster. Results that came back already stay. |
| `cluster.retry` | Connect to clusters again | yes |  |  | Try again now to reach clusters with runs, also those that refused to let Patina in. |

## `compare`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `compare.layout-1x1` | Single pane |  |  |  | Show only the main slide (pane 0). |
| `compare.layout-1x2` | Two panes side by side |  |  |  | Split the canvas into two panes; the main slide is pane 0. |
| `compare.layout-2x2` | Four panes (2 × 2) |  |  |  | Split the canvas into a 2 × 2 grid of panes. |
| `compare.layout` | Pane layout | yes |  |  | Arrange the canvas as rows × cols panes. Pane 0 is the main slide; commands act on it unless they take a pane. |
| `compare.open` | Open slide in pane | yes |  |  | Show a slide in a pane, growing the layout if needed. Links and registrations apply at once. |
| `compare.select-pane` | Make a pane the active one | yes |  |  | Make a pane the active one, as pressing it does: the person's display keys and menu commands then act on its slide. |
| `compare.close` | Close pane | yes |  |  | Empty a pane (1 and up). |
| `compare.view` | Set a pane's view | yes |  |  | Move one pane (level-0 pixels or microns) and zoom it; linked panes follow. |
| `compare.state` | Compare state | yes | yes |  | Layout, panes with their views and displays (channels, ranges, brightness), link mode, overlay, lens, registrations and the running registration. Change a pane's display with image.set-channel, image.adjust and the other display commands and `pane`. |
| `compare.link-off` | Unlink panes |  |  |  | Panes move independently. |
| `compare.link-screen` | Link panes: same screen movement |  |  |  | Every pane pans and zooms by the same screen amount (QuPath's synchronise). |
| `compare.link-physical` | Link panes: same position in microns |  |  |  | Panes show the same position and field of view in microns. |
| `compare.link-offset` | Link panes: keep current offsets |  |  |  | Panes keep their hand-set offsets (nudge a pane, then move them together). |
| `compare.link-registered` | Link panes through registrations |  |  |  | Panes follow each other through the project's registrations; unregistered pairs link physically. |
| `compare.shared-cursor` | Shared cursor in linked panes |  |  |  | Draw the pointer's matching position in every other pane. |
| `compare.link` | Link panes | yes |  |  | Choose how panes follow the pane being moved, and turn the shared cursor on or off. |
| `compare.nudge` | Nudge pane | yes |  |  | Shift a pane's offset in microns (offset link, or a correction on top of a registration). |
| `compare.map-point` | Map a point to another slide | yes | yes |  | Where a point (level-0 pixels) on one slide lies on another, through the registration in use, with how far to trust it. Fails when the two are not registered. |
| `compare.overlay` | Registered overlay | yes |  |  | Draw another slide over pane 0 through a registration (warped for deformable), with an opacity. |
| `compare.lens-registered` | Lens: registered slide |  |  |  | A circular lens at the pointer, over any pane: over the main slide it shows the second slide, over another pane the main one, with how far to trust the registration on its rim. |
| `compare.lens-split` | Lens: split |  |  |  | A split lens: the other slide in the right half, the pane's own in the left. |
| `compare.lens-off` | Lens off (compare) |  |  |  | Hide the registered-image lens. |
| `compare.lens` | Registered-image lens | yes |  |  | Show a lens over the pane under the pointer: the other slide (the second one over the main slide, the main one over any other pane), a split view, or a magnifier. Pin it with `at` and `pane` for screenshots. |

## `density`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `density.create` | Create density map | yes |  |  | Draw a density map over the slide: cells per mm² of a set of cells, or the percent of them that are positive (a class, population or query), smoothed with a Gaussian. Returns the peak (hotspot) position. |
| `density.set` | Change density map | yes |  |  | Show, hide, fade or recompute a density map. |
| `density.remove` | Remove density map | yes |  |  | Remove a density map. |
| `density.list` | List density maps | yes | yes |  | The density maps with their peaks, ranges and units. |
| `density.value` | Density map value | yes | yes |  | The value of a density map at a level-0 slide position. |

## `detections`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `detections.summary` | Detection summary | yes | yes |  | Count, classes, the measurements and cut-offs the cells were classified by (with how many cells each decided), and per-measurement mean, std, min and max of the detections. |
| `detections.table` | Detection table | yes | yes |  | Rows of the measurement table: id, class, parent, centroid and measurements. |
| `detections.select` | Select detection | yes |  |  | Select a detection by table row, optionally centring the view on it. |
| `detections.classify` | Classify by measurement | yes |  |  | Classify detections by one measurement against a threshold, as QuPath's single measurement classifier. Cells with a value lose the class they had: the answer says how many had another one, and Undo brings those back until the slide closes. |
| `detections.export-csv` | Export measurements… | yes |  | desktop only | Write the measurement table as CSV with QuPath's columns. |
| `detections.export-geojson` | Export detections as GeoJSON… | yes |  | desktop only | Write the detections as QuPath-compatible GeoJSON cells with measurements. |
| `detections.import-geojson` | Import detections… | yes |  | desktop only | Add cells or detections from GeoJSON written by QuPath or Patina. |
| `detections.clear` | Clear detections | yes |  |  | Delete all detections, or those inside the selected annotation. Undo brings them back until the slide closes. |
| `detections.show-class` | Show a cell class | yes |  |  | Show or hide the cells of one class on the slide, as the layer legend does. |
| `detections.color-by` | Colour cells by | yes |  |  | Colour the cells by a gene's transcript count or any other measurement, from dark (little) to bright (much), instead of by class. A gene becomes a measurement column, so plots, gates and exports have it too. Counts are as the instrument gave them, not normalised. The colours are kept with the project; Undo brings the old ones back. |

## `edit`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `edit.undo` | Undo | yes |  |  | Undo the last change, whoever made it (person, script or agent): to annotations, gates, phenotypes, populations, channel and brightness settings, or the open project's tags, datasets, values, names and slides. The state's undo names it. |
| `edit.redo` | Redo | yes |  |  | Redo the last undone change. |
| `edit.cut` | Cut | yes |  |  | Cut the selected annotations: copy them to the clipboard as GeoJSON and delete them (locked ones are copied but kept). |
| `edit.copy` | Copy |  |  | not an MCP tool | Copy the selected annotations to the clipboard as GeoJSON. |
| `edit.paste` | Paste | yes |  |  | Paste annotations (GeoJSON) from the clipboard onto the open slide. Ids already present get new ids. |
| `edit.delete` | Delete selected | yes |  |  | Delete annotations (the selection by default). Locked ones are kept unless force is set. With no ids, while one point of a set of points is picked by itself, only that point goes. |
| `edit.select-all` | Select all annotations |  |  |  | Select every annotation. |
| `edit.escape` | Cancel |  |  | not an MCP tool | Step back once: end the shape being drawn, where an outline with corners enough is kept; with none, put the drawing tool down; with the Move tool in hand, clear the selection, of annotations and of cells. |

## `embedding`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `embedding.compute` | Compute embedding | yes |  |  | Compute a 2D embedding of the cells (UMAP or PCA, in Rust) from standardised measurements, stored as measurement columns ("UMAP 1", "UMAP 2" or "PC 1", "PC 2") with the parameters and seed, and open a linked scatter of it. UMAP of more than 5,000 cells runs in the background: the reply has state running, and analysis.status reports when it is done. |
| `embedding.import` | Import embedding or clusters | yes |  |  | Import embedding coordinates, cluster labels or other per-cell columns from a CSV (such as one written by scanpy, scimap or Squidpy), matched by detection id or UUID or by row order. |

## `explore`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `explore.panel` | Explore panel |  |  |  | Show or hide the Explore panel: the cell selection, populations, linked plots, embeddings and density maps. |
| `explore.state` | Explore state | yes | yes |  | What the Explore panel shows: selection size, populations, embeddings, open plots and density layers. |

## `features`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `features.dialog` | Measure features… | yes |  |  | Open the dialog that measures a structure outlined on the CT series open. |
| `features.measure` | Measure features | yes |  |  | Measure structures outlined on the CT series open: size, shape, attenuation (HU) and texture by the IBSI definitions. Works on outlines of any kind: Patina's anatomy, those stored with the scan and published ones. It runs in the background: ask features.status, then read features.list. The numbers are kept with the scan, and edit.undo takes them back. For research: do not call a value normal or abnormal, and say when nobody has checked the outline. |
| `features.status` | Measuring progress | yes | yes |  | How far features.measure is, or how the last run ended. |
| `features.cancel` | Cancel measuring features | yes |  |  | Stop features.measure. Numbers from before stay as they were. |
| `features.list` | Measured features | yes | yes |  | The features measured on the series open, by structure and with units, with who or what drew each outline and whether a person checked it. |
| `features.export` | Save features… | yes | yes |  | Write the features measured on the series open as CSV. |
| `features.remove` | Remove measured features | yes |  |  | Remove the features measured on the series open. Undo brings them back. |

## `figure`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `figure.mode` | Figure mode… | yes |  |  | Open Figure mode: the multipanel figure being built, its preview, and checks against figure guidance. Starts an empty figure if there is none. Returns the figure. |
| `figure.add` | Add view to figure | yes |  |  | Add the open slide's view (or a region of it) as a new panel, with the current brightness/contrast or channel settings. Starts a figure if none is open. Returns the figure with its panels, issues and draft legend. |
| `figure.inset` | Add inset from selection | yes |  |  | Add a magnified panel of a region inside another panel (by default the last panel of the open slide). A box in the inset's colour marks the region on the parent, and the inset gets a frame in the same colour. |
| `figure.new` | New figure | yes |  |  | Start a new, empty figure (the current one stays saved, and so does a kept one of the same name: the new one then gets the next number). Defaults: double column (183 mm), 2 panels a row, 300 dpi, 7 pt text, 8 pt letters. |
| `figure.set` | Figure settings | yes |  |  | Change the figure's page width, columns, gutter, resolution, text sizes or letter style. |
| `figure.panel` | Change figure panel | yes |  |  | Change one panel: caption, group, scale bar, inset colour, region, or take its region and display settings from the open view. |
| `figure.remove` | Remove figure panel | yes |  |  | Remove a panel. Its insets stay as plain panels. |
| `figure.move` | Move figure panel | yes |  |  | Move a panel; letters follow the new order. |
| `figure.mark` | Mark figure panel | yes |  |  | Point at a feature on a panel with an arrow, a box or a short label, in slide coordinates. Keep marks to the key features. |
| `figure.export` | Export figure… | yes |  |  | Render the figure from the original slides and write it, plus a .json sidecar with the figure, each panel's resolution, the checks, and draft legend and methods text. Returns the same. |
| `figure.show` | Show figure | yes | yes |  | The figure: settings, panels with their letters, slides, regions and placement in mm, issues, draft legend and methods. |
| `figure.check` | Check figure | yes | yes |  | Check the figure against published figure guidance (Jambor et al. 2021; QUAREP-LiMi checklists): scale bars, insets, colour-blind safe colours, matching display settings for compared panels, resolution, text size. |
| `figure.render` | Render figure preview | yes | yes |  | Render the figure as a base64 PNG to look at, optionally as a colour-blind reader sees it. |
| `figure.preview` | Preview figure colour vision | yes | yes |  | Show the Figure mode preview as a reader with this colour vision sees it. |
| `figure.list` | List figures | yes | yes |  | The figures kept on this computer. |
| `figure.open` | Open figure | yes |  |  | Open a kept figure, or the figure behind an exported file's sidecar, to change or export it again. |

## `file`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `file.open` | Open slide… |  |  | not an MCP tool | Show the file dialog and open a slide file. |
| `file.open-folder` | Open folder (OME-Zarr or DICOM)… |  |  | not an MCP tool | Show a folder dialog and open an OME-Zarr (.zarr) folder, or a folder of CT, MRI or PET DICOM files in the slice viewer. |
| `file.open-url` | Open from server… |  |  | not an MCP tool | Ask for a Patina server or slide URL and open it. |
| `file.demo` | Open demo slide |  |  |  | Open the generated H&E-like demo slide. |
| `file.demo-multiplex` | Open multiplex demo slide |  |  | not an MCP tool | Open the generated 6-channel, 16-bit multiplex demo slide. |
| `file.open-path` | Open slide by path or URL | yes |  | desktop only | Open a slide file (SVS, NDPI, MRXS, OME-TIFF, DICOM...) or a patina-server URL. |
| `file.import-annotations` | Import annotations… | yes |  | desktop only | Import annotations from a QuPath-compatible GeoJSON file. |
| `file.export-annotations` | Export annotations… | yes |  | desktop only | Export annotations as QuPath-compatible GeoJSON. |
| `file.open-xenium` | Open Xenium run… | yes |  |  | Open the output folder of a Xenium run (10x Genomics): its image with a channel for each stain, and on it the cells that the Xenium software outlined, each with its counts of transcripts of every gene. The cells are read in the background (analysis.status); Undo takes them off. Then detections.color-by colours them by a gene. |
| `file.open-visium-hd` | Open Visium HD run… | yes |  |  | Open a Space Ranger 4+ Visium HD run (10x Genomics): its full-size H&E image, and on it the cells that Space Ranger outlined, each with its counts of transcripts of every gene. Outlines without a matrix row stay as no counts, never zero. The cells are read in the background (analysis.status); Undo takes them off. Then detections.color-by colours them by a gene. |
| `file.export-notes` | Export agent notes… | yes |  | desktop only | Export the open slide's agent notes as a markdown report or as GeoJSON. |
| `file.import-notes` | Import agent notes… | yes |  | desktop only | Bring agent notes exported from another slide or computer into the open slide's notes; notes already here are skipped. |

## `findings`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `findings.list` | Findings on the scan | yes | yes |  | The findings of the patient whose scan is open from a server project, with each outline and its size. A mark with carried is a place a program proposed; until checked is true nobody has looked at it, so don't call it the lesion. |
| `findings.find-next` | Find a finding on the next CT | yes |  |  | Look for a finding outlined on one CT on another CT of the same patient: the server lays the two scans on each other and adds a dashed circle to look in. It runs in the background: ask findings.list until looking is null. Only a person says whether the finding is there. |

## `genes`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `genes.transcripts` | Show transcripts | yes |  |  | Show each transcript of up to 8 genes as a point where it was found, on the image of a Xenium run that has its cells on it, in a colour and shape for each gene. They are read in the background: call it again without arguments for the state, the colours, how many transcripts there are and how many of them are in a cell. Transcripts below quality 20 are left out, as they are from the counts of the cells. The points are not kept with the project. |
| `genes.list` | List genes | yes | yes |  | The genes counted in the slide's cells, most found first: symbol, accession, how many cells have at least one transcript and how many transcripts there are. |
| `genes.sets` | List gene sets | yes | yes |  | Sets of 2 to 5 genes to see together on this spatial run, each from a published paper: those of the run's own paper first (from: paper), then of other studies of the same cancer (same-cancer), then ones that fit any tissue (anywhere). Each says what its genes stand for, where that comes from, and which genes this panel lacks. Give a set's show to detections.color-by to colour the cells by it. shown is the set that the cells have now. The genes are markers that authors used; a cell with one is not proof of its type. |

## `go`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `go.find-command` | Find anything… |  |  |  | Open command search (⌘K): type what you want to do and run the command, including ones with no menu item. |
| `go.home` | Home | yes |  |  | Show Home: the last slide to continue with, My work, projects from every source, recent slides and the servers. The open slide and project stay open underneath. |
| `go.projects` | Projects | yes |  |  | Show the open project's browser, or the slide library when no project is open. A project has tabs: slides, results (numbers analysis and checks wrote on each slide), figures made from its slides, reader studies using it, workflows with their progress, and details. The slide library has slides, results and details. |
| `go.viewer` | Viewer | yes |  |  | Show the open slide. Fails when no slide is open. |
| `go.catalog` | Catalog | yes |  |  | Show the Data catalog of public datasets. |
| `go.work` | Work | yes |  |  | Show My work: every case handed to you, on this computer and on each signed-in server. |
| `go.back` | Back | yes |  |  | Go back to the place, or the Viewer's task, shown before this one, with the slide or project that was open there. Undoes no change to your data. |
| `go.forward` | Forward | yes |  |  | Go forward again after going back. |
| `go.where` | Where am I | yes | yes |  | The place shown (home, projects, viewer, catalog or work), the places that can be gone to now, and whether back and forward lead anywhere. |

## `guide`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `guide.open` | Guided demos… | yes |  |  | Open the list of guided demos: a workflow walked through step by step in Patina, on public slides, with the control to press pointed out. |
| `guide.list` | List guided demos | yes | yes |  | The guided demos: id, title, what each shows, minutes and number of steps. |
| `guide.start` | Start a guided demo | yes |  |  | Start a guided demo from its first step, in a fresh project of its own with public slides. The open project is saved and closed. A card over the app says what to do and waits for the person to do it. |
| `guide.next` | Next step | yes |  |  | Go to the guided demo's next step, whether or not this one was done. |
| `guide.do-step` | Do this step | yes |  |  | Let the guided demo do the current step itself, with a pointer the person can follow. |
| `guide.close` | Close the guided demo | yes |  |  | End the guided demo and close its project. |
| `guide.fold` | Fold or unfold the guide | yes |  |  | Fold the guided demo's card to one line, or open it again. |
| `guide.state` | Guided demo state | yes | yes |  | The guided demo that is running: its step, and whether the step is waiting, done or went wrong (with why). |

## `help`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `help.panel` | Help for this screen | yes |  |  | Show or hide the Help panel: the manual's page for the place or Viewer mode shown (Projects, Compare, Explore, Figure, Review mode, Work…), bundled with the app, with a link to the manual online. |

## `image`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `image.adjust-panel` | Brightness and contrast |  |  |  | Show or hide the brightness, contrast and gamma panel. |
| `image.reset` | Reset display | yes |  |  | Reset brightness, contrast and gamma to unchanged. |
| `image.adjust` | Set brightness and contrast | yes |  |  | Set the display's brightness, contrast and gamma (only the ones given). Changes the picture only; measurements use the raw pixels. |
| `image.auto-range` | Auto range | yes |  |  | Set every channel's display range: black at its background level, the brightest 0.1% of pixels saturated, or fewer where tissue is a small part of the slide. |
| `image.min-max-range` | Min/Max range | yes |  |  | Set every channel's display range to its smallest and largest value. |
| `image.full-range` | Full range | yes |  |  | Set every channel's display range to the whole pixel type, such as 0 to 65535. |
| `image.reset-channels` | Reset channels | yes |  |  | Put every channel back to its default colour, visibility and Auto range. |
| `image.show-all-channels` | Show all channels | yes |  |  | Show every channel of a multichannel slide. |
| `image.hide-all-channels` | Hide all channels | yes |  |  | Hide every channel of a multichannel slide. |
| `image.channel-1` | Toggle channel 1 | yes |  |  | Show or hide channel 1 of a multichannel slide. |
| `image.channel-2` | Toggle channel 2 | yes |  |  | Show or hide channel 2 of a multichannel slide. |
| `image.channel-3` | Toggle channel 3 | yes |  |  | Show or hide channel 3 of a multichannel slide. |
| `image.channel-4` | Toggle channel 4 | yes |  |  | Show or hide channel 4 of a multichannel slide. |
| `image.channel-5` | Toggle channel 5 | yes |  |  | Show or hide channel 5 of a multichannel slide. |
| `image.channel-6` | Toggle channel 6 | yes |  |  | Show or hide channel 6 of a multichannel slide. |
| `image.channel-7` | Toggle channel 7 | yes |  |  | Show or hide channel 7 of a multichannel slide. |
| `image.channel-8` | Toggle channel 8 | yes |  |  | Show or hide channel 8 of a multichannel slide. |
| `image.channel-9` | Toggle channel 9 | yes |  |  | Show or hide channel 9 of a multichannel slide. |
| `image.set-channel` | Set channel display | yes |  |  | Change one channel's visibility, colour, display range or gamma on a multichannel slide. |
| `image.pixel` | Pixel values | yes | yes |  | Raw values at a level-0 pixel: one per channel, or R, G, B for brightfield slides. |

## `layers`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `layers.list` | List layers | yes | yes |  | The layers on the open slide, as the layer panel shows them: each source of detections, each catalog annotation layer, and the annotations drawn here, with title, description, who made it, method, licence, citation, count and classes. A catalog layer's classes list the published labels behind them, each with what it marks (an area, single cells, or no type of tissue), its standard term, how closely it fits that term, its meaning and sources; for cells without classes, `each` says what every shape is. Compare datasets only where both labels fit the same term. Use the id with layers.describe for the measurement columns. |
| `layers.describe` | Describe layer | yes | yes |  | One layer's full record: what it is, who made it and how, licence and citation, its classes with counts and meanings, and (for detections) the measurement columns each object carries. |

## `lens`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `lens.set` | Set lens | yes |  |  | Turn the lens on or off, set its magnification, size and channels, and pin it to a point. |
| `lens.state` | Lens state | yes | yes |  | The lens's settings and the slide region under it. |
| `lens.stats` | Cells under the lens | yes | yes |  | Cells under the lens by class and positive marker. |

## `library`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `library.open` | Slide library | yes |  |  | Show the slide library: every slide opened or added on this computer, wherever it is, with the projects that hold them. |

## `mapping`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `mapping.inspect` | Inspect channel names | yes |  |  | The channel names of the project's slides, to draft a mapping from: each name with how many slides have it, the marker it most likely is, what the open file records about its antibody, and what to look at twice; the panels (sets of channels) and the ids of their slides; the panels saved in this project; the open slide's annotation classes, counted; and how a draft stands. Names and labels only, no pixels. Agents and scripts get a name that looks like it holds a patient detail as withheld-1, and can use that word in a draft. |
| `mapping.draft` | Draft clean channel names | yes |  |  | Write a project's own mapping: clean names, dyes, antibodies, purposes and groups for its channels. Without text it returns a starting draft. With text it checks it and keeps it with the slides it knows, in place of an earlier draft. Cite a source (a table, figure or page, with a link) on the row for every fact; what no source supports goes in the row's question, for a person. A draft changes nothing on screen until a person approves it in the Channel names window. |
| `mapping.reuse` | Use channel names from another project | yes |  |  | Look through your other projects for a saved panel that knows this slide's channels, and start a draft from the one that knows most of them. Channels it does not know, or that were stained with another antibody, are marked. A person approves the draft in the Channel names window; the other project does not change. |
| `mapping.check` | Check a channel name draft | yes |  |  | Check a mapping draft against the project's slides: names it does not cover, unknown markers, two channels with one name, facts without a source, antibodies that differ from the file's record. Lists what waits for a person. |
| `mapping.discard` | Discard a channel name draft | yes |  |  | Throw away the project's draft of clean channel names. Only a person does this. Names already approved stay on the slides. |

## `method`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `method.dialog` | Run method… | yes |  |  | Open the window that runs an outside method on the open slide, or on many slides of the project. A person also switches outside methods on and allows each one there. |
| `method.list` | List outside methods | yes | yes |  | The outside methods on this computer: what each does, its parameters as JSON Schema, whether a person has allowed it, and why it can't run on the open slide if it can't. They are off until a person switches them on in Analyze &gt; Run method…; no command does that. |
| `method.run` | Run an outside method | yes |  |  | Run an outside method that a person has allowed, on the open slide, or with slides or all on many slides of the project, one after another. A slide has to be a file on this computer, in a project, and public or signed off as de-identified. It runs in the background: ask method.status, then read predictions.list. The results are kept with the slide as prediction layers, marked unreviewed, and edit.undo takes them back. On many slides, one that can't be used is left out with the reason, one that fails doesn't stop the others, and one that has these results already is not run again, so the same call goes on where a stopped run ended. Their numbers also go to the slides' metadata, and for slides with a case to a table beside the patient data (clinical.tables). |
| `method.status` | Outside method progress | yes | yes |  | How far method.run is, or how the last run ended: its layers, the numbers it gave, or what went wrong. For many slides: how many are done, failed, left out and waiting, and at the end the numbers or the reason for each. |
| `method.cancel` | Cancel the outside method | yes |  |  | Stop method.run. Nothing of the slide it is on is kept. Earlier results stay, and so do those of the slides that a run on many has finished. |

## `multiplex`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `multiplex.panel` | Gating panel |  |  |  | Show or hide the multiplex gating panel: marker thresholds, phenotypes and counts. |
| `multiplex.markers` | List markers | yes | yes |  | List the slide's channels as markers: cycle, nuclear or background stain, the measurements each has and its gate, if any. `about` holds what the dataset's mapping says: published name, dye, antibody, what it shows and sources. |
| `multiplex.set-channel-names` | Set channel names | yes |  |  | Rename the slide's channels from a list or an MCMICRO markers.csv (cycle-aware), saved with the project. Measure or detect again for measurement names to follow. |
| `multiplex.measure-dialog` | Measure cell compartments… |  |  |  | Open the dialog to measure every channel in nucleus, cytoplasm, membrane and cell. |
| `multiplex.measure` | Measure cell compartments | yes |  |  | Measure intensity per channel in each cell's nucleus, cytoplasm, membrane and whole cell, in the background, here or on the slide's server (poll analysis.status or call wait). Columns are named like 'Membrane: CD3 mean' and replace earlier ones. |
| `multiplex.gating` | Gating | yes | yes |  | The marker gates, phenotypes and overrides, with positive counts per marker and cells per class. |
| `multiplex.set-gate` | Set marker gate | yes |  |  | Set one marker's positivity threshold (a value, or auto: otsu, otsu-log, percentile:N) and re-classify the cells at once. |
| `multiplex.remove-gate` | Remove marker gate | yes |  |  | Stop gating a marker and re-classify the cells. |
| `multiplex.set-phenotype` | Set phenotype | yes |  |  | Add or change a phenotype (for example Cytotoxic T = CD3+ CD8+, parent T cell) and re-classify the cells. Cells take the most specific phenotype that fits. |
| `multiplex.remove-phenotype` | Remove phenotype | yes |  |  | Remove a phenotype and re-classify the cells. |
| `multiplex.set-gating` | Set gating | yes |  |  | Replace the gating (from JSON or a file saved from another slide or reader) and re-classify the cells. |
| `multiplex.save-gating` | Save gating… | yes | yes |  | Write the marker gates and phenotypes as JSON, to reuse on other slides or compare readers. |
| `multiplex.load-gating` | Load gating… |  |  |  | Pick a gating JSON file and apply it to this slide's cells. |
| `multiplex.load-markers` | Load channel names (markers.csv)… |  |  |  | Pick an MCMICRO markers.csv or a list of names and rename the channels. |
| `multiplex.override` | Override a cell's call | yes |  |  | Call one cell positive or negative for a marker regardless of the threshold (a reader's correction), or clear the override. |
| `multiplex.histogram` | Marker histogram | yes | yes |  | A histogram of one marker's measurement with the current and automatic thresholds. |
| `multiplex.counts` | Phenotype counts | yes | yes |  | Cells per phenotype and positive cells per marker in each area annotation, with area and density per mm². |
| `multiplex.export-counts` | Export phenotype counts… | yes | yes |  | Write cells per phenotype and positive marker per region, with densities, as CSV. |
| `multiplex.export-positivity` | Export positivity… | yes | yes |  | Write every cell's positive/negative call per marker and its class as CSV (stable object ids, for reader studies), with the gating beside it as JSON. |
| `multiplex.compare` | Compare positivity | yes | yes |  | Agreement between two readers' marker calls, matched by object id: per marker agreement, Cohen's kappa and positive rates, and class agreement. |

## `notes`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `notes.start` | Start notes session | yes |  |  | Start a notes session on the open slide, so the person sees your notes grouped under your name and goal in Patina's Notes panel. Optional: notes.post starts one for you. |
| `notes.post` | Post a note | yes |  |  | Post a note about the open slide to Patina's Notes panel, where the person watching sees it live; anchored findings, questions and observations also get a numbered pin on the slide. Say what you see and why, anchor claims to where you saw them, and post findings for anything the person should check. Returns the note id and its pin number. |
| `notes.update` | Change a note | yes |  |  | Change one of your notes. A finding a person has accepted or rejected can no longer be changed. |
| `notes.list` | List notes | yes | yes |  | The open slide's notes and sessions: earlier sessions' findings, the person's replies to your questions, and which findings they accepted or rejected. |
| `notes.focus` | Show where the agent is looking | yes |  |  | Draw a labelled box on the slide where you are looking now, without moving the person's view. It fades after 10 seconds; nothing is saved. |
| `notes.end` | End notes session | yes |  |  | End your notes session on the open slide, with a closing summary. |
| `notes.review` | Review a finding | yes |  |  | Accept, amend, reject or make an annotation of an agent's finding (a person only). |
| `notes.resolve` | Resolve a note | yes |  |  | Close the thread a note starts, or open it again (a person only). Nobody it mentions is waited for any more. A reply opens it again. |
| `notes.report` | Agent notes report | yes | yes |  | The open slide's notes as a markdown report: each session's summary, findings with their review, and questions with answers. |
| `notes.ask` | Ask the person | yes |  |  | Ask the person watching a question in the Notes panel (with a pin when anchored) and wait for their answer: returns answer (their words, or null if they have not answered within timeout; ask again later with notes_wait or notes_list). Ask when the answer changes what you do next, not for things you can check yourself. |
| `notes.wait` | Wait for the person | yes | yes |  | Wait until the person does something on this slide's notes: replies or asks you something (notes), accepts or rejects one of your findings (notes with review), or pauses, resumes or stops your session (sessions). Returns what changed and rev to pass as since next time; timed_out when nothing did. To stay on a slide when asked to, call it again in a loop; stop when they stop your session or after 30 idle minutes. |
| `notes.control` | Pause or stop an agent | yes |  |  | Pause, resume or stop an agent's notes session on this slide (a person only). While paused or stopped, that agent's calls to this window are held or refused. |
| `notes.follow` | Follow the agent's view | yes |  |  | Whether an agent can move your view, switch your slide and go to another place without asking (a person only). Off when Patina starts: a box on the slide shows where it looks, and a card asks before it opens a slide or goes to another place. |
| `notes.let-move` | Answer an agent that asks first | yes |  |  | Answer the card an agent's call puts up before it moves the screen with Follow off, or does what can't be undone (a person only). |
| `notes.trail` | Show the agent's trail | yes | yes |  | Show or hide where agents have looked on this slide: outlines of where one looked while taking notes, and on a server a shade over every region agents have seen, stronger the finer the zoom. Off until asked for. On a server it returns the number of views and the coverage at each zoom. |
| `notes.panel` | Notes panel | yes |  |  | Show or hide the Notes panel. |

## `objects`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `objects.people` | Who drew on this slide | yes | yes |  | Who drew shapes on the open slide: each person's login, how many, the colour they have when shapes are coloured by person, and whether theirs are shown. On a server an agent's shapes count as those of the person it worked for. |
| `objects.differences` | Compare two people's outlines | yes | yes |  | Compare what two people outlined on the open slide: the area both outlined, what only the first and only the second did, the Dice coefficient (1 is the same area, 0 is none in common), and the areas only one of them outlined, largest first, with where each is as [x0, y0, x1, y1] in slide pixels. Strips along an edge both drew are counted but not listed. Lines and points have no area and are left out (without_area). It says how far they agree, not who is right. |
| `objects.add` | Add annotation | yes |  |  | Add an annotation from a GeoJSON geometry, a rectangle or an ellipse, with optional name, class, colour, lock and description. Returns its id. |
| `objects.update` | Update annotation | yes |  |  | Change an annotation's shape, name, class, colour, lock or description. |
| `objects.settle-conflicts` | Mark conflicts settled | yes |  |  | Keep both versions of shapes changed in two places at once and drop their conflict mark (the given ids and their other versions; by default the selection, or every conflict when nothing is selected). To keep only one version, delete the other instead. |
| `objects.select` | Select annotations | yes |  |  | Select annotations by id. |
| `objects.select-in` | Select annotations in a shape | yes |  |  | Select the visible annotations whose centre lies inside an area (or that a line crosses), as selection mode does with the drawing tools. An area also selects the cells inside it (Explore); toggle adds them. |
| `objects.wand` | Wand annotation | yes |  |  | Grow a wand region from a seed point, using the displayed colours, and add it as an annotation (as the wand tool does with one click). Returns its id and geometry. |
| `objects.properties` | Set properties… |  |  | not an MCP tool | Edit the selected annotation's name, class, colour, lock and description. |
| `objects.set-class` | Set class of selected | yes |  |  | Set the classification of annotations (the selection by default). Locked ones stay as they are. |
| `objects.lock` | Lock selected | yes |  |  | Lock annotations (the selection by default) so tools cannot move or delete them. |
| `objects.unlock` | Unlock selected | yes |  |  | Unlock annotations (the selection by default). |
| `objects.translate` | Move annotations | yes |  |  | Move annotations (the selection by default) by dx, dy slide pixels. Locked ones stay put. |
| `objects.move-point` | Move one point | yes |  |  | Move one point of a set of points; the others stay. |
| `objects.remove-point` | Remove one point | yes |  |  | Remove one point of a set of points; the others stay. The last one takes the set with it. |
| `objects.merge` | Merge selected | yes |  |  | Merge the selected area annotations into one. |
| `objects.subtract` | Subtract from first selected | yes |  |  | Cut the other selected areas out of the first selected one. |
| `objects.fill-holes` | Fill holes | yes |  |  | Remove the holes from the selected areas. |
| `objects.simplify` | Simplify shapes | yes |  |  | Reduce the vertices of the selected polygons and polylines. |
| `objects.full-image` | Create full image annotation | yes |  |  | Add a rectangle covering the whole slide. |
| `objects.import` | Import GeoJSON | yes |  |  | Add annotations from GeoJSON text or an object. Ids already present get new ids; unknown classes are added. |
| `objects.add-class` | Add class | yes |  |  | Add a classification, or recolour an existing one. |
| `objects.get` | Get annotations | yes | yes |  | Annotations as a QuPath-compatible GeoJSON FeatureCollection, with measurements (area, perimeter, length in px and µm) under properties.patina. |
| `objects.classes` | List classes | yes | yes |  | The classification list with colours. |

## `phi`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `phi.check` | Check for PHI | yes |  |  | Check slide files on this computer for PHI: every metadata field, the file name, label and macro text and barcodes, and writing on the slide. Keeps the result with each slide (pairs under source phi), tags flagged slides needs-review and adds Candidate boxes where writing is. Returns each slide's status and finding count; excerpts stay masked. A clean result is not a certificate. |
| `phi.report` | PHI report | yes | yes |  | One slide's last PHI check report: status, findings with masked excerpts, and regions on its images. {status: unchecked} when it has not been checked. |
| `phi.status` | PHI status | yes | yes |  | Every slide in the project with its PHI status (unknown, flagged, no_findings, contains_phi, deidentified or public_source), who set it and when. standing says where that and the review leave it: out_of_date_copy is a de-identified copy that a newer one replaced or whose sign-off no longer stands, not to be shared. Slides start unknown; the PHI check sets flagged or no_findings. Slides streamed from a public dataset in Patina's catalog start public_source (released by their publisher, not checked unless asked). |
| `phi.set` | Set PHI status | yes |  |  | Mark slides 'flagged' (likely PHI; say why in reason) or 'contains_phi' (a person confirmed PHI is present and the data is meant to be identified). Agents and scripts can tighten a status but never clear one: 'unknown' (check again) is a person's, 'no_findings' comes only from the PHI check and 'deidentified' only from a person who certifies it. |
| `phi.install-models` | Download PHI check OCR models | yes |  |  | Download the OCR models the PHI check uses to read label and macro text (ocrs, about 12 MB) from the ocrs project's own storage, pinned by size and SHA-256, into the data folder. |

## `population`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `population.save` | Save population | yes |  |  | Save the selected cells (or the cells of a query) as a named population, kept with the detections in the project. |
| `population.list` | List populations | yes | yes |  | The saved populations with their colours, cell counts and how they were made. |
| `population.delete` | Delete population | yes |  |  | Delete a saved population (the cells stay). |
| `population.combine` | Combine populations | yes |  |  | Make a population from two others: their union, intersection or difference. |
| `population.apply-class` | Classify population | yes |  |  | Set the class of a population's cells (default: the population's name), so it shows in counts and QuPath-compatible exports. Gating again re-classifies them. |

## `predictions`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `predictions.list` | List prediction layers | yes | yes |  | List every prediction layer (PredictionMap or ScoredPoints) on the open slide, with its provenance, channels, display settings and value range. |
| `predictions.add` | Add prediction layer | yes |  |  | Add or replace a prediction layer (PredictionMap or ScoredPoints) on the open slide without overwriting cell detections. Refused when it can't be shown: a tile without a width or height, an opacity outside 0 to 1, a range whose min is more than its max. The answer, like predictions.list, says in outside (partly or wholly) and outside_count what lies outside the slide, which usually means coordinates at another level or in µm. Supports Undo and saves to the project. |
| `predictions.remove` | Remove prediction layer | yes |  |  | Remove a prediction layer from the open slide. In a project it goes to the trash: Undo puts it back, and so does project.restore later, still saying who saved it. |
| `predictions.set` | Adjust prediction layer | yes |  |  | Change how a prediction layer is shown: visibility, opacity, colourmap, channel, threshold cut-off or value range. Only in this window: the stored layer keeps the look it was saved with. |
| `predictions.top` | Top prediction tiles or points | yes |  |  | Return the highest-scoring tiles or points of a prediction layer that the cut-off leaves (in a difference map, the largest differences either way), and optionally jump the viewport straight to one of them. |
| `predictions.compare` | Compare two prediction maps | yes |  |  | Create a diverging difference map (A - B) across matching tiles of two prediction maps on the open slide. |
| `predictions.export` | Export prediction layer | yes |  |  | Export a prediction layer as GeoJSON, CSV or JSON (returned directly or saved to a file on desktop). |

## `project`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `project.new` | New project… | yes |  | desktop only | Create a project and open it. With the slide library (the normal desktop app) it is made in the library and only `name` is needed; use project.export to write it to a file. Slides stay where they are. |
| `project.open` | Open project… | yes |  | desktop only | Open a project and show its browser: one of the library's projects by id or name (see project.recent), or a project file, which is imported into the library the first time (the file is not changed). |
| `project.export` | Save project as file… | yes |  |  | Write the open project to a standalone project file, to share or back up: slides (paths beside the file stored relative to it), datasets, tags, metadata, display settings, annotations and detections. Slide files are not copied. |
| `project.close` | Close project |  |  |  | Save and close the open project. |
| `project.browser` | Project browser |  |  |  | Switch between the project browser and the open slide. |
| `project.add-slides` | Add slides… | yes |  |  | Add slide files or folders (searched recursively; OME-Zarr folders count as one slide) to the open project, or to the slide library when none is open, optionally into a dataset and with tags. Files are not copied or moved, and a file already in the library is the same slide, with its annotations: annotations belong to the slide and are shared by every project it is in. The reply's came_with lists added slides that already had annotations, with their count and the other projects they are in ("Library" when only browsed). |
| `project.register-slides` | Add slides with their cases | yes |  |  | Add slide files to the open project as a study's slides, each with its case (kept as the 'Case' key-value) and optional key-values, and put them all in a dataset (by id or name; created if missing) and under tags. Each file is opened first; a file already in the project is reused, not added twice, so a retry is safe. One bad file does not stop the rest: the reply lists each file's slide id or error. At most 200 files per call; a larger study is imported by a person. Tag slides 'needs-review' to queue them for review. New local slides are checked for PHI in the background (phi.status shows the result). |
| `project.add-folder` | Add folder of slides… | yes |  |  | Add every slide in a folder and its subfolders (or the folder itself if it is an OME-Zarr image) to the open project, optionally into a dataset and with tags. Files of scans (CT, MRI, PET) stay out, and the reply counts them. Without a path, a person picks the folder. |
| `project.import-csv` | Import metadata from CSV… | yes |  | desktop only | Import key-value metadata from a CSV file: one column names slides (by name or file name), every other column becomes a key. Re-importing the same file name replaces the last import. |
| `project.import-qupath` | Import QuPath project… | yes |  |  | Import a QuPath project's images, names, descriptions, metadata and tags (not its objects; export those as GeoJSON). |
| `project.relink` | Relink moved slides… | yes |  | desktop only | Point slides whose path starts with one prefix at another, for slide files that moved. |
| `project.info` | Project info | yes | yes |  | The open project: name, slide count, datasets and tags. patient_data_missing lists its studies that have no table of patients, with what to do next about each. |
| `project.list-slides` | List slides | yes | yes |  | The project's slides that pass a filter (dataset, unsorted or tag node; name text; tags; key-value conditions such as age &gt; 60), sorted by name, date added or a key. |
| `project.slide` | Slide details | yes | yes |  | Everything the project records about one slide. |
| `project.trash` | Project trash | yes | yes |  | What was removed from the project (slides with their annotations, datasets, tags, prediction layers). project.restore puts one back by its id. |
| `project.open-trash` | Trash… |  |  |  | Show what was removed from the open project or the slide library, to put it back. An agent reads it with project.trash. |
| `project.restore` | Put back from the trash | yes |  |  | Put something back from the trash, by its id in project.trash: a slide with its annotations, cells, tags, values, datasets and registrations; a dataset or a tag on the slides that had it; a prediction layer on its slide; in the library also a project. The reply's left_out says what could not come back. An entry of kind 'annotations' changes places with the slide's present annotations, which are in the trash afterwards. |
| `project.recent` | Recent projects | yes | yes | desktop only | The slide library's projects, last opened first: id, name, slide and dataset counts. |
| `project.open-slide` | Open slide from project | yes |  |  | Open one of the project's slides in the viewer with its saved annotations and display settings. |
| `project.filter` | Filter slides | yes |  |  | Set the project browser's tree node, filters and order (empty arguments clear them). |
| `project.select` | Select slides | yes |  |  | Select slides in the project browser; later commands act on the selection by default. |
| `project.update` | Edit project | yes |  |  | Rename the project or change its description. |
| `project.update-slide` | Edit slide | yes |  |  | Change a slide's name, description, pixel size (or reset it) or channel names. |
| `project.remove-slides` | Remove from project | yes |  |  | Remove slides from the project. Their annotations go to the project trash, from which project.restore puts them back; slide files are never touched. |
| `project.datasets` | Datasets | yes | yes |  | The project's datasets with slide counts. |
| `project.create-dataset` | New dataset | yes |  |  | Create a dataset, optionally with slides in it. |
| `project.update-dataset` | Edit dataset | yes |  |  | Rename a dataset or change its description. |
| `project.delete-dataset` | Delete dataset | yes |  |  | Delete a dataset. Its slides stay in the project, in their other datasets or Unsorted. It goes to the project trash (project.restore puts it back). |
| `project.link` | Add to dataset | yes |  |  | Put slides in a dataset as well as any they are already in. |
| `project.unlink` | Remove from dataset | yes |  |  | Take slides out of a dataset; they stay in the project. |
| `project.move` | Move to dataset | yes |  |  | Move slides into a dataset, out of the one named in from (or out of every other). |
| `project.tags` | Tags | yes | yes |  | The project's tags with slide counts. |
| `project.tag` | Tag slides | yes |  |  | Add and remove tags (by name) on slides; new tag names are created project-wide. |
| `project.update-tag` | Edit tag | yes |  |  | Rename a tag or change its description or colour (created if missing). |
| `project.delete-tag` | Delete tag | yes |  |  | Delete a tag from the project and every slide. |
| `project.set-metadata` | Set metadata | yes |  |  | Set key-value pairs on slides (one value per key per source; source defaults to user). |
| `project.remove-metadata` | Remove metadata | yes |  |  | Remove keys from slides. |
| `project.copy-display` | Copy display settings | yes |  |  | Copy the open slide's brightness, contrast, gamma and channel colours and ranges. |
| `project.paste-display` | Paste display settings | yes |  |  | Apply copied display settings to slides, or to every slide in a dataset. Channel settings apply to slides with the same number of channels. |
| `project.reset-display` | Reset saved display settings | yes |  |  | Go back to default display settings on slides. |
| `project.access` | Project access | yes | yes |  | What you may do in the open project (view, annotate, edit others' annotations, organise, manage) and why not. Local projects allow everything. |
| `project.share` | Share project… | yes |  |  | Show who can open the open project of a server, and share it with people and groups. A person only. |
| `project.finish-reading` | I've finished this slide… | yes |  |  | In a project read independently: the person has finished the open slide, so they and everyone else who has see each other's outlines and notes. It can't be taken back. A person only. |

## `qc`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `qc.dialog` | Slide QC… | yes |  |  | Open the Slide QC dialog: pick the smallest piece of tissue that counts, then check this slide, the selected ones or all of them (qc.check). |
| `qc.check` | Run slide QC | yes |  |  | Slide QC on slide files on this computer. Outlines as annotations, replacing those of an earlier QC run (the reply says how many): the tissue (Tissue, pale tissue such as fat included, holes over empty glass left open), pieces too small to count (Ignored), and Out of focus, Fold and Pen areas. Measures tissue and usable tissue (mm²), the share of the tissue each problem covers, brightness, contrast, mean stain colour and pen marks. On a slide without pixels of 2.6 µm or finer the problems are not outlined, and not_outlined says why. Kept with each slide as pairs under source qc, which slide QC workflows read. Bubbles are not looked for. Outlines can be wrong or missing: a person decides. A multiplex slide is checked with other rules: areas of 333 µm with blur, folds, debris, glow, antibody specks, a dim patch, lost tissue or a weak stain are outlined, and multiplex says how much of the tissue each marker can be read in. Each area is compared with the rest of its slide, so a fault over the whole slide is not found, and the settings are a starting point that each lab checks for itself (template mxif-qc-check, on a server). |
| `qc.status` | Slide QC progress | yes |  |  | The slide QC running in the background, or the last one: whether it runs, how many slides are done, and each one's reply as qc.check gives it. |

## `registration`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `registration.run-similarity` | Register panes (rigid) |  |  |  | Register pane 1's slide onto pane 0's: features, RANSAC and a similarity transform (VALIS's rigid step). |
| `registration.run-non-rigid` | Register panes (deformable) |  |  |  | Register pane 1's slide onto pane 0's, then add a smooth deformable (non-rigid) field (after VALIS). |
| `registration.run` | Register slides | yes |  |  | Start an automatic registration in the background; poll registration.status. The result is saved in the project with a status: verified (with its error), not_verified or failed. |
| `registration.status` | Registration status | yes | yes |  | The running or last registration: state (running, with fraction and message; done, failed or cancelled), registration id, status (verified, not_verified, failed) and, only when verified, the error in microns that half (error_um) and 90% (error_p90_um) of the tissue is within, as upper limits held with 95% confidence. fit_residual_um is how closely the fit follows its own points, not an error. |
| `registration.cancel` | Cancel registration | yes |  |  | Stop the running registration. Nothing is saved, and the slides' other registrations stay as they were. |
| `registration.list` | Registrations | yes | yes |  | Every registration in the project with its slides, method, kind, status and, only when verified, its error in microns. |
| `registration.delete` | Delete registration | yes |  |  | Delete a registration from the project. |
| `registration.landmark-mode` | Place landmarks |  |  |  | Toggle landmark mode: click a point in pane 0, then the same point in another pane, to add a pair. The registration is fitted to them. |
| `registration.check-mode` | Place check points |  |  |  | Toggle placing check points: click a point in pane 0, then the same point in another pane. They measure every registration of the two slides, and none is ever fitted to them. |
| `registration.add-check-point` | Add check point | yes |  |  | Add one matching point (level-0 pixels) that only checks registrations. No transform changes. With 5 or more, every registration between the two slides, deformable ones too, gets its error measured there. Choose points by looking at the tissue, not by mapping one slide's point through the registration being checked. |
| `registration.remove-check-point` | Remove check point | yes |  |  | Remove a check point between two slides. |
| `registration.check-points` | Check points | yes | yes |  | The check points between two slides, and how far off each registration of the two is at every one, in microns. |
| `registration.add-landmark` | Add landmark pair | yes |  |  | Add a landmark pair (level-0 pixels) and refit: translation for 1 pair, similarity for 2, affine for 3+. Returns residuals in microns: how closely the fit follows these points, not its error elsewhere. |
| `registration.remove-landmark` | Remove landmark pair | yes |  |  | Remove a landmark pair by index and refit. |
| `registration.import` | Import registration | yes |  |  | Import landmarks (CSV: moving_x,moving_y,fixed_x,fixed_y) or a Patina transform or registration (JSON). |
| `registration.use` | Use a registration made elsewhere | yes |  |  | Use a registration made elsewhere for two of the project's slides, until Patina closes. Nothing is saved, so it works on projects that can only be looked at. registration.delete puts it away. |
| `registration.export` | Export registration | yes |  |  | Write a registration (transform, landmarks, error) as JSON. |
| `registration.review` | Check registrations… |  |  |  | Go through the project's registrations in one window: failed and unverified pairs first, with a picture of each to judge it by. |
| `registration.worklist` | Registrations to check | yes | yes |  | Every pair of slides that has been registered, once each with the registration in use, in the order to check them: failed, then not verified, then verified: those with part of the tissue unmatched, then the largest error first. Counts say how many of each there are. See one with registration.picture. |
| `registration.picture` | Picture of a registration | yes |  |  | Write one picture to judge a registration by: the whole tissue with the nuclei of the fixed slide in magenta and of the moved slide in green (white where they agree), each slide alone, and four places up close, the one furthest off first. Drawn in the background: while state is drawing, wait and call again; written gives the file once it is there, with each place's position and how far off it is. A place counts in places_matched however far off its match is: go by within_5_um, within_30_um (beyond 5 µm) and further_off, which are null for slides with no pixel size. |
| `registration.show` | Show a registration | yes |  |  | Open a registration's two slides side by side, linked through the registration. |

## `review`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `review.start` | Start review | yes |  |  | Start or resume a review queue of the project's slides with one tag (default needs-review): fixes the queue order, shows the review panel and opens the first undecided slide. Returns the queue status. |
| `review.stop` | Stop review |  |  |  | Hide the review panel. Decisions stay in the project; Start review resumes. |
| `review.status` | Review status | yes | yes |  | The running review: queue size, decided and remaining counts, counts per decision, and the open slide's position, decision and note (names left out in a blind review). |
| `review.decide` | Record review decision | yes |  |  | Record a decision on a queue slide: pen-mark (marker ink only, nothing to redact), text (writing to redact; draw Redact regions over it), clear (nothing written) or unsure. Saved as the slide's review.* key-value pairs with who and when. |
| `review.mark-pen` | Pen mark only |  |  |  | Record this decision on the open queue slide and open the next undecided one. |
| `review.mark-text` | Text: redact |  |  |  | Record this decision on the open queue slide and open the next undecided one. |
| `review.mark-clear` | Clear |  |  |  | Record this decision on the open queue slide and open the next undecided one. |
| `review.mark-unsure` | Unsure |  |  |  | Record this decision on the open queue slide and open the next undecided one. |
| `review.next` | Next slide in review | yes |  |  | Open the next slide in the review queue (wrapping). |
| `review.previous` | Previous slide in review | yes |  |  | Open the previous slide in the review queue (wrapping). |
| `review.next-undecided` | Next undecided slide | yes |  |  | Open the next slide in the review queue that has no decision. |
| `review.export` | Export review decisions | yes | yes |  | Write the queue's decisions as CSV (order, slide id, name, path, decision, note, who, when) and, optionally, every annotation of class Redact on queue slides as one GeoJSON FeatureCollection with the slide named in each feature. |
| `review.sheet` | PHI decision sheet | yes | yes |  | A slide's PHI decision sheet: every finding of its PHI check as a numbered item (metadata fields, label, macro, marks on the slide) with a plain reason, the masked value, the answers it takes and the answer given; the outcome so far; and any sign-off. Agents may read it; a person answers and signs off in the review panel. |
| `review.answer` | Answer a PHI sheet item | yes |  |  | Answer one item on a slide's PHI decision sheet (null clears it). A person's to do. |
| `review.sign-off` | Sign off PHI review | yes |  |  | Sign off a slide's PHI review once every item is answered and none is unsure. Sets its PHI status to contains_phi (something must be removed; it needs a de-identified copy) or deidentified (certified as it stands). A person's to do. |
| `review.suggest` | Suggest sheet answers | yes |  |  | Suggest answers to items on a slide's PHI decision sheet, each with a reason, for the person reviewing to accept or overrule. A suggestion is never an answer, and nothing is signed off. For agents triaging a review; refused on a slide not checked yet or signed off. |
| `review.triage` | Suggest a triage | yes |  |  | Record how risky slides look before a person reviews them, with a reason, and a line on their case. Shown on the decision sheet and in review mode's case bar. It answers nothing, changes no PHI status and signs nothing off; refused on a slide already signed off. |
| `review.accept-suggestions` | Accept suggested answers | yes |  |  | Take the suggested answers on a slide's sheet as your own, for unanswered items (answers you gave stay). A person's to do; signing off is still separate. |
| `review.sign-off-clean` | Sign off slides with nothing found | yes |  |  | Sign off, together, the slides whose PHI check found nothing (an empty decision sheet), each as deidentified, as signing each off would. Slides with any finding, not checked, checked under older rules or signed off already are skipped with a reason. A person's to do. |
| `review.second-look` | Send for a second look | yes |  |  | Record the slide-level decision unsure, with a note for whoever looks next. The PHI status is unchanged. |
| `review.second-check` | Second check | yes |  |  | Second-check a slide someone else signed off: confirm it, or send it back to its reviewer with a note (the sign-off is withdrawn and the PHI status returns to flagged). A person only, never the signer. |
| `review.withdraw` | Withdraw PHI sign-off | yes |  |  | Withdraw a slide's PHI sign-off, your own or someone else's, with a reason. The answers stay, the slide waits for a new sign-off (PHI status flagged), and its record keeps both steps. Anyone who may sign off may do this; a person's to do. |
| `review.make-copy` | Make de-identified copy | yes |  |  | Make a de-identified copy of a signed-off slide (the open one by default) from its reviewer's answers: fields answered strip and anything outside the allowlist left out, label and macro left out unless kept, Redact regions blacked out. The copy is checked again, added to the project as a new slide named deid-&lt;id&gt; with PHI status deidentified, and the original is only read. |
| `review.note` | Save review note | yes |  |  | Keep a note on the slide for whoever reviews it next (the pair review.note), without deciding anything. The panel saves the note when you leave the box. |
| `review.show-item` | Show a PHI sheet mark | yes | yes |  | Zoom to a mark on the open slide's PHI decision sheet and select its box. |
| `review.import-candidates` | Import candidate regions | yes |  |  | Add regions a detector flagged to each queue slide's saved annotations, from &lt;slide name&gt;.geojson in a folder (the name with or without its extensions). Features without a class get Candidate. The open slide's boxes go into its live annotations; importing again replaces earlier Candidate boxes, and boxes the reviewer reclassified stay. |

## `scans`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `scans.list` | Scans of the project | yes | yes |  | The scans (DICOM studies) in the open server project's archive, each patient's in the order they were taken. Open one with series.open, giving server, project and study. |

## `selection`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `selection.set` | Select cells | yes |  |  | Select cells by a query (measurement range, class, population, a shape on the slide, a lasso on a scatter of two measurements, ids or a scope). The selection is shared by the slide, the measurement table and every plot. |
| `selection.clear` | Clear cell selection |  |  |  | Clear the cell selection. |
| `selection.invert` | Invert cell selection |  |  |  | Select every cell that is not selected, and none that is. |
| `selection.get` | Cell selection | yes | yes |  | The selected cells: count, table rows, ids, bounds and class counts. |

## `series`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `series.open` | Open DICOM series | yes |  |  | Open a radiology series in the slice viewer: from DICOM files on disk (path), a study in a server project's DICOM archive (project and study), or a public IDC series (source idc:&lt;uuid&gt;). Returns the series found and the view, or {opening} while a fetched listing is on its way. |
| `series.state` | Series view | yes | yes |  | The open series: modality, size, spacing, what is wrong with it (spacing_note: slices missing or unevenly spaced), unit of its values, slice shown, window, loading progress. |
| `series.slice` | Go to slice | yes |  |  | Show another slice by number, by a step, or by position in mm. |
| `series.window` | Set window/level | yes |  |  | Set the display window by preset or by width and centre (level), in the series' own unit (HU for CT; unit in series.state). |
| `series.invert` | Invert series | yes |  |  | Show the series black on white, or back. |
| `series.zoom` | Zoom series | yes |  |  | Zoom the slice view: fit it, set a zoom (1 = fit) or multiply by a factor. |
| `series.overlay` | Series overlay | yes |  |  | Show or hide the corner text (slice, location, window) over the image. |
| `series.show` | Show series with slide | yes |  |  | Web viewer: which of the open series and the open slide is on screen. Both stay open where they were, each with its own place, zoom and contrast. Side by side they move on their own: the scan and the slide are not registered. |
| `series.gestures` | Series mouse and touch | yes |  |  | What scrolling, dragging and swiping do over a series, for every series opened in this window: as in a radiology viewer (the default), or as on a slide (zoom and move). What is left out stays as it is. |
| `series.marks` | Show marks on series | yes |  |  | Outline things on the open series, each on its own slice, with its name and a tick on the slice scrollbar. Give each a name; the person sees them on the scan and, in the browser, in a list beside it. They are not saved: they go when the scan is closed. The project's findings, also shown this way, stay as they are. |
| `series.agent-marks` | Agent's marks on series | yes |  |  | The outlines an agent put on the open series with series.marks: each with its slice, points and pixel spacing in mm (row, column). Can hide them or take some off. |
| `series.draw` | Draw on series | yes |  |  | Web viewer: let the person draw one outline or line on the slice shown with the next drag. The page keeps it as a finding. |
| `series.show-mark` | Go to mark | yes |  |  | Go to the slice a mark given to series.marks is on. |
| `series.outlines` | Show published outlines | yes |  |  | Outlines stored with the scan (in its folder, or its study in the project's DICOM archive) show by themselves and are listed by series.state with stored: true; this keeps them. It adds what others have marked on the open series, from their published masks (DICOM Segmentation) and radiotherapy contours (RTSTRUCT). A file shows only on the scan it was drawn on. Returns each one's structures and the slices they are on; status is loading until it has been fetched. On a scan opened from the desktop's data catalog, outlines that only software made (only_software: true) are listed with status waiting and read when series.structure turns them on; nobody drew or corrected them, so say so whenever you report them. Nothing is measured, and nothing is saved. |
| `series.structure` | Show or go to structure | yes |  |  | Show or hide one structure of the outlines on the scan, published or stored with it, or go to the slice that shows most of it, on whichever series of the study that is. |
| `series.touch-window` | Touch window/level | yes |  |  | On a touch screen, make one finger set window/level (on) or move through slices (off, the default). |
| `series.rendered` | Rendered slice | yes | yes |  | A slice as shown with the current window and invert, at its own size: a hash of its 8-bit pixels (to compare builds) and optionally a PNG. |
| `series.choose` | Choose series | yes |  |  | Show another series found at the opened path (see the state's series list). |
| `series.probe` | Pixel value | yes | yes |  | The value at a pixel (column x, row y) of a slice, with its unit: HU for CT, the files' own for PET, which Patina does not turn into SUV. |
| `series.close` | Close series | yes |  |  | Close the slice viewer. |

## `server`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `server.sign-in` | Sign in to a server… | yes |  | desktop only | Sign in to a Patina server with a login and password. The server is remembered, so Home lists it next time. |
| `server.sign-in-guest` | Try a server as a guest | yes |  |  | Sign in to a server that offers guest access (sign_in includes "guest" in server.sign-in-methods) as a new guest account with no password. Guests' projects are deleted after they go unused. |
| `server.open-view-only` | Open a view-only site | yes |  |  | Open a view-only Patina site (anonymous is true in server.sign-in-methods): no account, no sign-in; its projects can be looked at but not changed. It is remembered like a server. |
| `server.sign-in-methods` | Sign-in methods | yes | yes |  | What a server offers for signing in, before signing in: password and single sign-on, with each provider's id and label; anonymous is true for a view-only site that needs no sign-in (server.open-view-only), read_only when it takes no changes. |
| `server.sign-in-sso` | Sign in with single sign-on | yes |  | desktop only | Sign in to a server through its single sign-on provider (Keycloak, Entra ID, Google, ...) in the system browser. Returns at once; the person finishes in the browser and the server then shows as signed in (see server.list). Needs a browser on this computer: use server.sign-in-device otherwise. |
| `server.sign-in-device` | Sign in with a code | yes |  | desktop only | Sign in with a device code, for when there is no browser here (headless, over SSH, an agent). Returns user_code and verification_uri: tell the person to open the address and type the code, then sign in there with single sign-on or a password. The server shows as signed in (server.list) once they approve; codes last 10 minutes. |
| `server.sign-out` | Sign out of a server | yes |  |  | Sign out of a server and forget its sign-in. |
| `server.accept-terms` | Accept a server's terms of use | yes |  |  | Accept the terms of use a server asks for (server.list shows them under terms, with their text). Only on the person's say-so: it records that they agreed. Until then nothing else on that server works; to decline, sign out (server.sign-out). |
| `server.sign-out-menu` | Sign out… | yes |  |  | Sign out of the server you are signed in to. With several, shows Home to choose one (or call server.sign-out with its address). |
| `server.list` | Servers | yes | yes |  | The servers the app knows: URL, name, login, whether signed in, and any error. |
| `server.projects` | Server projects | yes | yes |  | The projects on a server you may see, with group, permission level, owner and what you may do in each. |
| `server.new-project` | New server project | yes |  |  | Create a project on a server, in one of your groups, and open it. |
| `server.open-project` | Open server project | yes |  |  | Open a project on a signed-in server in the browser. It behaves like a local project, within your group's permissions. |

## `settings`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `settings.data-folder` | Data folder | yes |  | desktop only | Get or set the data folder, where Patina keeps downloaded models (in its models folder). PATINA_DATA_DIR overrides it. |

## `spatial`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `spatial.measure` | Measure distances between cells | yes |  |  | Measure how the slide's cells are arranged, by their classes. pair: the distance from each cell of one class to the nearest of another (quartiles and mean in µm), the percent with one within the radius, and the mean number there. contacts: for every two classes, how many pairs of cells are neighbours, and ratio, how many times more than if the same cells had their classes dealt out at random; z is large on any slide with many cells, so report ratio. curves: the same from 5% of curve_um to all of it (at_um): g is G-cross in percent and g_chance what dealing the classes out gives, ripley the edge-corrected cross-K and L (l; compare with l_chance, not with an even field), times_chance the pairs up to that distance against chance, around the co-occurrence of each class with from. bands: cells of each class and cells per mm² at distances from an outline's border, negative inside. Read notes, and tell the person: they say why a density is missing. The classes are a model's or a threshold's unless checked says otherwise. The result is kept with the cells, replaces the one before, adds each cell's distances as measurements to plot or colour by, and can be undone. |
| `spatial.get` | Distances between cells | yes | yes |  | The last result of spatial.measure on this slide, with its settings, or measured: false. current is false when the cells, their classes or the outlines have changed since: measure again before using it. |
| `spatial.remove` | Remove distances between cells |  |  |  | Take the result of spatial.measure and its measurements off the slide's cells. The cells stay, and Undo brings it back. |
| `spatial.export` | Export distances between cells… | yes | yes |  | Write the last result of spatial.measure as CSV, with what found the cells, the settings, gates and versions. |
| `spatial.group` | Group cells by neighbourhood | yes |  |  | Put the slide's cells in groups by who their neighbours are (cellular neighbourhoods): each cell is described by the classes of the cells nearest to it, itself among them, and k-means puts alike surroundings together. groups: for each, the cells in it, their percent, and around, the percent of each class among the cells near them; the names say what is most common there, and are no diagnosis: suggest what a group may be, and let a person look. The number of groups is a choice, not a finding. To compare slides, give the model of one result as like on the next, or use clinical.count-cells with groups for a whole project. The result is kept with the cells, replaces the one before, colours the cells and adds each one's group as a measurement, and can be undone. |
| `spatial.groups` | Neighbourhood groups | yes | yes |  | The last result of spatial.group on this slide, or grouped: false. current is false when the cells, their classes or the outlines have changed since: group again before using it. |
| `spatial.remove-groups` | Remove neighbourhood groups |  |  |  | Take the groups of spatial.group off the slide's cells. The cells stay, and Undo brings the groups back. |
| `spatial.export-groups` | Export neighbourhood groups… | yes | yes |  | Write the groups of spatial.group as CSV: how many cells each has and what is around them, with the settings, gates and versions. |

## `state`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `state.get` | Viewer state | yes | yes |  | The viewer state as JSON: slide, size, pixel size, viewport, visible region, channels, layers, tool, selection, undo labels. |
| `state.action-log` | Read the action log | yes | yes |  | Recent commands with who ran them (user, script or agent), their arguments and results. |

## `stats`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `stats.scatter` | Scatter points | yes | yes |  | Two measurements of an even sample of the cells, for drawing a scatter plot, with each point's class and whether it is in the cell selection. |
| `stats.summary` | Summarise cells | yes | yes |  | Statistics of the cells in a scope (slide, view, lens, annotation, selection, population or any query): count, class counts, and per measurement the mean, standard deviation, quantiles, minimum and maximum, optionally per class. cautions: why the runs that found these cells may have done badly. For an annotation, looked_in: whether cells were looked for in all of it, part (with the share), nowhere, or unsure; null when not known. classified_by: the measurements and thresholds that classes among them were made from. |
| `stats.histogram` | Histogram of a measurement | yes | yes |  | A histogram of one measurement over a scope, with the selected cells counted separately (highlighted). |
| `stats.class-means` | Class by measurement means | yes | yes |  | Mean of each measurement per class over a scope, and the same as z-scores across classes: the data of the heatmap plot. |
| `stats.open-plot` | Open a plot | yes |  |  | Open a linked plot in the Explore panel: a histogram of a measurement, a scatter of two (such as an embedding), or a class by measurement heatmap. Brushing in a plot selects cells everywhere. |
| `stats.set-plot` | Change a plot | yes |  |  | Change a plot's measurements or log scale. |
| `stats.close-plot` | Close a plot | yes |  |  | Close a plot in the Explore panel. |

## `study`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `study.list` | Reader studies | yes | yes |  | Reader studies on a server that you coordinate or read in: id, title, status and your role. |
| `study.open` | Open reader study | yes |  |  | Open a reader study. Readers see it blinded: case ids, the task form and their own worklist, never slide names or other readers' answers. |
| `study.state` | Study state | yes | yes |  | The open study and the case being read: arm, mode, typed answers, time spent, whether AI output is available or shown. |
| `study.worklist` | Study worklist | yes | yes |  | Your cases in reading order, per arm, with status and any washout date. |
| `study.start` | Start case | yes |  |  | Open a case from your worklist (the next one if none is given) with your saved draft. Draw regions and points with the annotation tools, detect cells and gate markers for cells questions, and type the rest with study.answer. |
| `study.next` | Next case | yes |  |  | Save the current case as a draft and open the next one on your worklist. |
| `study.answer` | Answer question | yes |  |  | Answer a typed question of the task form for the open case. |
| `study.save` | Save read | yes |  |  | Save the open case's answers, drawn shapes and cells as a draft. |
| `study.submit` | Submit read | yes |  |  | Submit the open case. In a second-read arm the first submit locks your first answers and reveals the AI output; submit again to finish. A submitted read can still be changed, as a new audited revision. |
| `study.ai` | Show AI output | yes |  |  | Show or hide the AI output on the open case, where the arm allows it. Every toggle is recorded with the read. |
| `study.close` | Close study | yes |  |  | Save the open case as a draft and close the study. |
| `study.create` | Create study | yes |  |  | Create a draft reader study in a server project; you become its coordinator. |
| `study.update` | Update study | yes |  |  | Replace a draft study's definition. |
| `study.publish` | Open study for reading | yes |  |  | Check a draft study and open it to its readers. The case list, form and arms are frozen from then on. |
| `study.lock` | Lock study | yes |  |  | Lock a study: no more reads. Results and exports become available to a blinded coordinator. |
| `study.reference` | Set reference | yes |  |  | Set the reference (ground-truth) answers for a case. |
| `study.ai-reads` | AI reads from detections | yes |  |  | Make the AI model's read of every case from the detections and gating stored on the project's slides. |
| `study.progress` | Study progress | yes | yes |  | Reads done per reader and arm, without answers. |
| `study.results` | Study results | yes | yes |  | Agreement per question and arm (kappa, weighted kappa, Fleiss, Krippendorff, ICC, Bland-Altman, Dice, IoU, Hausdorff, point and cell F1, aggregated Jaccard, per-marker kappa), against the reference and the AI, second-read changes, seeded-error follow rate, assisted versus unaided with a non-inferiority test, and cases ranked by disagreement. |
| `study.export` | Export study | yes | yes |  | Export a locked study: reads as CSV for R or Python, drawn answers as GeoJSON, the iMRMC input file, the protocol or the audit log. Writes to path, or returns the text. |

## `tools`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `tools.move` | Move |  |  |  | Move tool: pan, click to select, drag a selected annotation to move it, drag its vertices to edit. |
| `tools.rectangle` | Rectangle |  |  |  | Rectangle tool: drag a box. |
| `tools.ellipse` | Ellipse |  |  |  | Ellipse tool: drag a box to fit an ellipse in. |
| `tools.line` | Line |  |  |  | Line tool: drag a straight line. |
| `tools.polygon` | Polygon |  |  |  | Polygon tool: click vertices, then double-click, press Enter or click the first vertex to close; or drag freehand. Stopping closes it too, and Undo takes back the last vertex. |
| `tools.polyline` | Polyline |  |  |  | Polyline tool: click vertices and double-click to finish, or drag freehand. |
| `tools.brush` | Brush |  |  |  | Brush tool: paint an area; the brush scales with zoom. Hold Alt to erase. Starting inside the selected area adds to it. |
| `tools.wand` | Wand |  |  |  | Wand tool: like the brush, but grows into nearby pixels of similar colour so it snaps to tissue edges. Hold Alt to erase. |
| `tools.points` | Points |  |  |  | Points tool: click to add points, such as cell counts. |
| `tools.selection-mode` | Selection mode |  |  |  | Turn selection mode on or off: the rectangle, ellipse, polygon, brush and wand tools select the annotations whose centre lies inside the shape, and line tools select what they cross, instead of drawing. |
| `tools.class` | Class for new shapes | yes |  |  | Pick the class that new shapes get, as the toolbar's class picker does. |

## `trident`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `trident.open` | Open Trident folder… | yes |  |  | Open the output folder of Trident (Mahmood Lab's slide processing): lists its slides and, if the open slide is one of them, adds the tissue outlines Trident found as annotations and draws its patches. Undo takes the outlines away. |
| `trident.show` | Show a slide of the Trident folder | yes |  |  | Choose what of the open Trident folder is shown. |
| `trident.status` | What the Trident folder holds | yes | yes |  | The slides in the open Trident folder, with the patches there are, and for the slide on the canvas: how its tissue was found (null where Trident kept no record), its patches, the encoders that described them, and whether the outlines were changed since. |
| `trident.export-outlines` | Save corrected outlines for Trident | yes |  |  | Write the open slide's tissue outlines into the Trident folder, where Trident takes them for the patches it cuts next. What Trident found itself is kept beside them, the first time, as SLIDE.geojson.before-patina. Trident does not cut patches again for a slide that has them (old_patches lists those): its coords step needs a new --coords_dir. |
| `trident.close` | Close the Trident folder | yes |  |  | Stop drawing patches and forget the folder. Outlines that were added stay. |

## `view`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `view.zoom-in` | Zoom in | yes |  |  | Zoom in 1.5 times about the centre of the view. |
| `view.zoom-out` | Zoom out | yes |  |  | Zoom out 1.5 times about the centre of the view. |
| `view.fit` | Fit slide | yes |  |  | Zoom out to show the whole slide. |
| `view.native` | Actual pixels (1:1) | yes |  |  | Zoom to one slide pixel per screen pixel. |
| `view.pan-left` | Pan left | yes |  |  | Pan a quarter of the view. |
| `view.pan-right` | Pan right | yes |  |  | Pan a quarter of the view. |
| `view.pan-up` | Pan up | yes |  |  | Pan a quarter of the view. |
| `view.pan-down` | Pan down | yes |  |  | Pan a quarter of the view. |
| `view.overview` | Overview map |  |  |  | Show or hide the overview map. |
| `view.scale-bar` | Scale bar |  |  |  | Show or hide the scale bar. |
| `view.slide-panel` | Slide details |  |  |  | Show or hide the slide details panel. |
| `view.annotation-panel` | Annotation panel |  |  |  | Show or hide the layers panel: a card per layer with its legend, and the annotations drawn here. |
| `view.annotations` | Show annotations |  |  |  | Show or hide annotations on the slide. |
| `view.notes` | Show agent notes |  |  |  | Show or hide agent notes' pins and outlines and the agent's focus box on the slide. |
| `view.fill-annotations` | Fill annotations |  |  |  | Fill annotations with a translucent colour. |
| `view.annotation-names` | Show names |  |  |  | Show annotation names on the slide. |
| `view.qc-outlines` | Show slide QC outlines | yes |  |  | Show or hide what slide QC outlined: the tissue, pieces too small to measure, and areas out of focus, folded or marked with pen. Off at first in a project you can only look at. Hiding the background works either way. |
| `view.color-by` | Colour annotations by person | yes |  |  | Colour the shapes drawn on the slide by who drew them, or by class as usual. What a dataset, slide QC or Trident outlined keeps its colours. Only the view changes. |
| `view.person` | Show one person's annotations | yes |  |  | Show or hide the shapes one person drew. Stays so for the next slides. |
| `view.differences` | Show where two people differ | yes |  |  | Show two people's shapes alone, each in their own colour, with what only one of them outlined filled in. Stays on for the next slides both drew on. off: true ends it. Only the view changes. |
| `view.qc-blackout` | Hide background | yes |  |  | Cover everything outside the tissue, on a slide that slide QC has read: in white on a brightfield slide, in black on a fluorescence slide. view.qc-fill switches the colour. Tissue is every annotation of class Tissue, so one drawn by hand brings back what QC missed; pale tissue such as fat can be missed. Only the view changes: the slide file, copies and exports keep every pixel. It does not remove patient details. Stays on for the next slides that QC has read. |
| `view.qc-blackout-flagged` | Hide flagged areas too | yes |  |  | With the background hidden, also cover what slide QC outlined as out of focus, fold or pen, in grey so that it doesn't look like empty glass. Those outlines are often wrong or missing. Turning this on turns view.qc-blackout on. |
| `view.qc-fill` | Switch background between white and black | yes |  |  | What covers the hidden background: white or black. It starts as white on a brightfield slide and black on a fluorescence slide; a switch is kept for slides of that kind until the window closes. Turns view.qc-blackout on. |
| `view.set` | Set view | yes |  |  | Move the view: fit a slide region or an annotation, or set the centre and zoom. |
| `view.insets` | Set covered edges | yes |  |  | Say how much of the canvas's edges a page's own panels cover, in screen points (CSS pixels in a browser); sides left out are 0. Fitting the slide, going to an annotation, region or cell, the compare panes, the overview map and the scale bar then use the uncovered part. Kept for this window until set again. |
| `view.scroll` | Scrolling over a slide | yes |  |  | What scrolling does over a slide: zoom at the pointer, or move the slide. Pinching, and scrolling with Ctrl or Cmd held, always zoom. Kept for this window until set again. |
| `view.mode` | Viewer mode | yes |  |  | Switch what the Viewer does with the open slide, as its task tabs do: slide (Look: annotations, cells and channels), annotate (drawing tools, classes and the list of shapes), explore (Cells: types, gates, selections, populations and plots), compare (linked panes side by side, with the project's slides to drag into them), review (work through the cases handed to you) or figure (Figure mode). Leaving a mode closes its panes and panels. go.where reports the mode. |
| `view.detections` | Show detections |  |  |  | Show or hide detected nuclei and cells. |
| `view.fill-detections` | Fill detections |  |  |  | Fill detections with their class colour. |
| `view.measurements` | Measurement table |  |  |  | Show or hide the measurement table of the detections. |
| `view.lens` | Channel lens |  |  |  | Show or hide the channel lens: a magnifier under the pointer that shows other channels of the same image. |
| `view.density-maps` | Show density maps |  |  |  | Show or hide the density maps over the slide. |
| `view.predictions` | Show predictions |  |  |  | Show or hide all prediction layers (score maps and scored points) on the open slide. |
| `view.action-log` | Action log |  |  |  | Show what was done in this window since it opened, newest first: by you, by a script or by an agent, and what could not be done. |

## `work`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `work.list` | My work | yes | yes |  | My work, as the start screen shows it: the cases to review on this computer (library projects with a PHI check, with you as their reviewer) and on each signed-in server (cases assigned to you in a review workflow). Each case lists its slides' stages (check, review, second_look, signed_off), the next slide to review and the PHI findings; counts sum them up. |
| `work.open` | Open from My work | yes |  |  | Open a case's slide from My work: its project, then the slide, with the PHI decision sheet beside it. |
| `work.enter` | Review mode | yes |  |  | Enter review mode: work through the cases a workflow hands you. A case bar stays across the top with every case coloured by stage, case N of M, counts and progress; clicking a case opens it in place, even in another project. After Sign off, Send for a second look or a second check, the next slide that needs you opens (the case's next slide, then the next case) unless that is turned off. My work's Continue enters it. Returns the position as work.position does. |
| `work.position` | Review mode position | yes | yes |  | Where review mode stands: the workflow, the open case (index of total, its slides and their stages), every case with its stage, counts by stage, cases done, whether anything is left, whether moving on after sign-off is on, and what moving on last did. active is false outside the mode. |
| `work.next-case` | Next case | yes |  |  | Open the next case in review mode's bar (wrapping), at its first slide that needs you. |
| `work.previous-case` | Previous case | yes |  |  | Open the previous case in review mode's bar (wrapping), at its first slide that needs you. |
| `work.next-slide` | Next slide in case | yes |  |  | Open the open case's next slide (wrapping). |
| `work.previous-slide` | Previous slide in case | yes |  |  | Open the open case's previous slide (wrapping). |
| `work.case-view` | Case view | yes |  |  | Show every slide of review mode's open case on one screen: overviews with the boxes on them, the agent's tier, and whether each slide is signed off, ready to approve, or in the way and why. Clicking one opens it. Next and previous case keep the view. Returns what the tiles say (loading while they are read), with the channels each picture leaves out (channels_not_shown): writing can be in one channel only. |
| `work.approve-case` | Approve case | yes |  |  | Sign off every slide of the open case not signed off yet, each as deidentified, taking the suggestions on unanswered items as the person's answers, then open the next case. All or nothing: refused, naming each slide in the way, while an item is unanswered or unsure, something must be removed, a slide waits for a second look or was flagged by an agent (tier look or text), or a file changed since its check; and until every slide has been on screen, opened or in the case view, which it then shows. A person's to do. |
| `work.open-case` | Open a case in review mode | yes |  |  | Open one of review mode's cases in place, as clicking it in the case bar does: its first slide that needs you, or slide. |
| `work.stay` | Stay on the slide just finished | yes |  |  | Go back to the slide review mode moved on from after a sign-off. |
| `work.auto-advance` | Move on after sign-off | yes |  |  | Turn moving on after a sign-off on or off (on unless turned off; kept between sessions). Off, the slide stays open after Sign off and Send for a second look. |
| `work.risk-first` | Riskiest cases first | yes |  |  | Order review mode's cases by risk, from the PHI check and an agent's triage together, riskiest first (off unless turned on; kept between sessions). Off, by project and case. Changing it re-orders the case bar; the open slide stays open. |
| `work.summary` | Review summary | yes |  |  | Review mode's summary: cases and slides, how many signed off, of those how many contain PHI (still needing a de-identified copy vs copied) and how many are de-identified as they stand, second looks, slides sent back and second checks; finished when nothing is left. It shows by itself at the end. |
| `work.leave` | Back to My work | yes |  |  | Leave review mode: close the case and show My work, read again from the library and the servers. Returns My work as work.list does. |
| `work.sign-off-clean` | Sign off slides with nothing found | yes |  |  | Sign off, together, the named slides of a project whose PHI check found nothing (an empty decision sheet), each as deidentified, as signing each off would; the rest are skipped with a reason. My work's Sign off button. A person's to do. |

## `workflow`

| Command | Label | Args | Read | Notes | What it does |
| --- | --- | --- | --- | --- | --- |
| `workflow.my-work` | My work… | yes |  |  | Open the My work window: every case handed to you, on this computer and on each signed-in server, with its slides' stages and a button that opens the next slide to review. Returns My work as work.list does. |
| `workflow.templates` | Templates… | yes |  |  | Open the Templates window: the workflows Patina knows (PHI review, slide QC, H&E tumour segmentation, ImmunoProfile-style mIF, cyclic multiplex, debris clean-up), each step with who does it, what it runs and whether a published workflow states it. Only templates whose commands all exist can run; the rest are drafts. Returns the templates' summaries. |
| `workflow.template` | Show a workflow template | yes | yes |  | One workflow template in full: its steps (kind auto, human, gate or review; command or sheet; role; needs; source and citation), run order, problems and TOML text. |
| `workflow.check-template` | Check a workflow template | yes | yes |  | Check a workflow template's TOML without saving it: ok is false when it would not load (unknown steps in needs, a cycle, a bad condition, a person's step without a sheet), runnable is false while a step names a command Patina does not have yet. |
| `workflow.status` | Workflow progress | yes | yes |  | A server project's workflows with their totals; with workflow, that one in full: each case with its assignee and its slides' stages, each reviewer's share, and grid: the template's steps with each slide's state in each step. |
| `workflow.progress` | Review progress | yes |  |  | Open the progress window for a server project's workflows: the template's steps with how many slides are done in each, stage totals, each case with its reviewer, second checker and slides, and each reviewer's share. Returns the workflows in full. |
| `workflow.create` | Set up a review workflow | yes |  |  | Set up a workflow on a server project (PHI review unless template names another, such as slide-qc): its reviewers, the cases it covers (a case is the slides sharing a Case pair), guidance and a due date; distribute hands the cases out evenly by slide count. Needs the right to organise the project. |
| `workflow.run` | Run workflow steps | yes |  |  | Run a server workflow's automatic steps (slide QC, the PHI check) on the slides where they are ready, in background jobs on the server. Returns the jobs started. |
| `workflow.tasks` | Workflow tasks on a slide | yes |  |  | The person steps of a server project's workflows on a slide (the QC check, say): each with its state, its sheet's items and the answers so far. They show beside the open slide. |
| `workflow.answer` | Answer a workflow step | yes |  |  | Answers to a workflow step's sheet on one slide, as workflow.tasks lists its items. An agent or script may answer the steps a template opens to agents (sign_off = "any": drawing ROIs, setting gates, cut-offs) and its answer is recorded as an agent's; sign-offs and reviews stay a person's and are refused. |
| `workflow.assign` | Assign cases | yes |  |  | Give cases of a workflow to one reviewer, or take them back. Needs the right to organise the project. |
| `workflow.distribute` | Hand out cases | yes |  |  | Hand every unassigned case of a workflow to its reviewers, evenly by slide count. Needs the right to organise the project. |

## Renamed commands

These ids were renamed so every id reads `namespace.verb-object`. The old ids, and their MCP tool names, still run the new command; new scripts should use the new ids.

| Old id | New id |
| --- | --- |
| `select.cells` | `selection.set` |
| `select.clear` | `selection.clear` |
| `select.invert` | `selection.invert` |
| `analysis.models` | `analysis.download-models-dialog` |
| `analysis.models-available` | `analysis.list-models` |
| `analysis.detect-cells` | `analysis.detect-dialog` |
| `stats.view-open` | `stats.open-plot` |
| `stats.view-set` | `stats.set-plot` |
| `stats.view-close` | `stats.close-plot` |
| `registration.landmark-add` | `registration.add-landmark` |
| `registration.landmark-remove` | `registration.remove-landmark` |
| `image.channels-show-all` | `image.show-all-channels` |
| `image.channels-hide-all` | `image.hide-all-channels` |
