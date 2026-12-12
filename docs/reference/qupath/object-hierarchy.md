# QuPath: objects and the object hierarchy

QuPath's data model is the main idea to copy. Everything in an image is an
object with a shape, a class and measurements, and objects sit in a tree.
Analysis is then mostly a matter of summarising that tree. This page
describes the model; Patina's `patina-core` types should cover it by P2
(annotations) and P4 (detections and cells).

Sources: [Objects](https://qupath.readthedocs.io/en/stable/docs/concepts/objects.html),
[Object hierarchy](https://qupath.readthedocs.io/en/stable/docs/concepts/object_hierarchy.html),
[Processing and analysis](https://qupath.readthedocs.io/en/stable/docs/concepts/processing_and_analysis.html),
Bankhead et al. 2017, [*QuPath: Open source software for digital pathology image analysis*](https://doi.org/10.1038/s41598-017-17204-5), Sci Rep 7:16878.

## Object types

![A yellow rectangle annotation containing several hundred red and blue cell detections](../images/qupath/object_types.jpg)

*One annotation containing hundreds of detections. Source: [QuPath docs, Objects](https://qupath.readthedocs.io/en/stable/docs/concepts/objects.html), CC BY 4.0.*

| Type | What it is | Typical count per slide | Patina |
| --- | --- | --- | --- |
| Annotation | Flexible, editable region, usually drawn or generated from a classifier. | Tens to thousands | **MVP (P2)** |
| Detection | Small, efficient object from a command (nucleus, spot). Can be deleted but not edited. | 10⁴ to 10⁶+ | **MVP (P4)** |
| Cell | A detection with two shapes: cell boundary and optional nucleus. | 10⁴ to 10⁶+ | **MVP (P4)** |
| Tile | A detection with no biological meaning (grid square or superpixel), used for region classification. | 10³ to 10⁵ | **Later** |
| TMA core | Annotation-like object for tissue microarrays, with a "missing" flag and a grid position. | 10s to 100s | **Later** (see below) |
| Root | One per image, no shape, parent of everything. | 1 | **MVP (P2)** |

How users use it: they rarely think about types. Drawing makes annotations;
running cell detection makes cells as children of the selected annotation.
Toolbar buttons and shortcuts hide each type separately.

**Patina design note:** keep QuPath's split. Annotations are a small,
editable, versioned collection. Detections are a bulk, mostly immutable
collection stored in columnar form with an R-tree (`rstar`) for viewport
queries and rendering at 10⁶ scale.

## Anatomy of an object

Every object has:

- **ID**: a UUID (added in QuPath v0.4). Commands exist to refresh duplicate
  IDs after copy and paste.
- **Name**: optional short label.
- **ROI**: the shape. Rectangle, ellipse, line, polyline, polygon, points or a
  general "geometry" (multi-polygon with holes). Each ROI also records its
  z-slice and time point. Cells have a second ROI for the nucleus.
- **Classification**: a class name, possibly derived (see
  [classifiers.md](classifiers.md)).
- **Measurement list**: a flat map of measurement name to number.
- **Locked flag** (annotations), **colour** override, **description**, and
  arbitrary metadata key-value pairs (used by extensions).

**Patina:** **MVP (P2)** for all of these, plus the plan's `author` and
`revision` fields. Measurement lists matter most at P4.

## The hierarchy

![The Hierarchy tab showing a tree of annotations and detections next to the viewer](../images/qupath/hierarchy_view.jpg)

*The Hierarchy tab. Source: [QuPath docs, Object hierarchy](https://qupath.readthedocs.io/en/stable/docs/concepts/object_hierarchy.html), CC BY 4.0.*

### Parent and child relationships

- **What it is:** Each object has one parent and any number of children,
  rooted at the image. A tissue annotation can contain region annotations,
  which contain cells.
- **How users use it:** Mostly implicitly: detect cells inside an annotation
  and they become its children; the annotation's measurements then summarise
  them (for example "Num Positive", "Positive %").
- **Patina:** **MVP (P2)** for the tree on annotations, **MVP (P4)** for
  detections under annotations.

### Resolve hierarchy and insert into hierarchy

- **What it is:** Rebuilds parent links from geometry. An annotation becomes a
  child of another if it is fully inside it; a detection becomes a child if its
  centroid is inside. "Insert into hierarchy" applies the same rules to just
  the selected objects.
- **How users use it:** Run it after importing or drawing annotations out of
  order, so that summaries are correct.
- **Patina:** **MVP (P2).** Use the same rules; they are simple and users know
  them. Consider doing it automatically on insert, with a setting to keep a flat
  list for speed.

### Hierarchy tab

- **What it is:** A tree view of all objects; can hide detections because
  millions of rows are slow.
- **Patina:** **MVP (P2)**, with detections hidden by default.

### Deleting with children

- **What it is:** Deleting a parent can optionally delete its children.
- **Patina:** **MVP (P2).**

## TMA (tissue microarray) support

- **What it is:** A TMA dearrayer finds cores and arranges them in a labelled
  grid; you can add and remove rows and columns, mark cores missing, import a
  map of case IDs, export per-core results and browse them in a TMA data
  viewer.
- **How users use it:** Run the dearrayer on a TMA slide, fix the grid, run
  detection per core, export a table keyed by core and case ID.
- **Patina:** **Later.** Valuable for some labs, but a self-contained feature
  set. The object model should allow a "core" annotation subtype and grid
  labels without schema changes.
