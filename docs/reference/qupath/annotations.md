# QuPath: annotations and drawing tools

Annotations are the user-drawn (or generated) regions that most work starts
from: a tumour outline, a region for cell detection, a training region for a
classifier. QuPath's tools are well liked, especially the zoom-adaptive brush
and the wand. Patina's P2 is built around this page.

![Rectangle, ellipse, line, polygon, brush and wand annotations on a slide](../images/qupath/drawings.jpg)

*Annotation shapes. Source: [QuPath docs, Annotating images](https://qupath.readthedocs.io/en/stable/docs/starting/annotating.html), CC BY 4.0.*

Sources: [Annotating images](https://qupath.readthedocs.io/en/stable/docs/starting/annotating.html),
[Objects](https://qupath.readthedocs.io/en/stable/docs/concepts/objects.html),
[Commands: Tools and Objects menus](https://qupath.readthedocs.io/en/stable/docs/reference/commands.html).

## Drawing tools

| Tool | What it does | Patina |
| --- | --- | --- |
| Move | Pan the view; drag a selected, unlocked annotation to translate it. | **MVP (P1/P2)** |
| Rectangle | Drag a box; Shift makes a square. | **MVP (P2)** |
| Ellipse | Drag an ellipse; Shift makes a circle. | **MVP (P2)** |
| Line | Drag a straight line (gives a length); optional arrowheads. | **MVP (P2)**; arrowheads **Later** |
| Polygon | Click vertices and double-click to close, or drag freehand and release. | **MVP (P2)** |
| Polyline | As polygon but open. | **MVP (P2)** |
| Brush | Paint a region with a circular brush whose size scales with zoom. Alt subtracts. Shift keeps adding to the selected annotation; painting over it can also cut holes. | **MVP (P2)**. The core annotation tool for pathologists. Needs fast polygon union and difference (`geo` crate). |
| Wand | Like the brush, but grows into nearby pixels of similar colour, so it snaps to tissue edges. Scales with zoom and respects the current colour transform. Alt erases. | **Done (P2)**. CPU flood fill on the displayed colours at the viewed level, tolerance = sensitivity × local colour spread (toolbar slider, default 2); also `objects.wand` for agents. |
| Points | Click to add points; each class gets its own point set. Used for manual cell counting. | **MVP (P2)** |
| Selection mode | Turns any drawing tool into a lasso that selects objects inside the shape. | **Done (P2)**. S toggles it; areas select annotations whose centre is inside, lines select what they cross; `objects.select-in` for agents. |

![Toolbar icons for the drawing tools in selection mode](../images/qupath/annotating_selection_tools.png)

*Selection-mode versions of the tools. Source: [QuPath docs, Annotating images](https://qupath.readthedocs.io/en/stable/docs/starting/annotating.html), CC BY 4.0.*

How users use them: pick a tool from the toolbar or by shortcut (M move, R rectangle,
O ellipse, L line, P polygon, V polyline, B brush, W wand, period for points;
Spacebar for a temporary Move tool), draw, then press Enter to name the object or use
the annotation list to set its class. Undo and redo (Ctrl/Cmd+Z) work for
recent changes; QuPath turns undo off when there are very many objects.

## Editing and properties

### Name, class, colour and description

- **What it is:** Each annotation has an optional name, a classification (see
  [classifiers.md](classifiers.md)), a display colour that defaults to the
  class colour, and a free-text or Markdown description.
- **How users use it:** Select the object, press Enter or right-click > Set
  properties; or select a class in the class list and click "Set selected".
  Names show in the viewer with N.
- **Patina:** **MVP (P2).** Add `author`, `created`, `revision` and a stable
  ID too, as the plan requires for the server later.

### Locking

- **What it is:** Locked annotations cannot be moved or edited by accident.
  Detection commands lock the parent annotation automatically.
- **Patina:** **MVP (P2).**

### Vertex editing and transform

- **What it is:** Drag vertices of a selected polygon; "Transform annotations"
  translates and rotates a selection interactively.
- **Patina:** **MVP (P2)** for move and vertex drag; **Later** for
  rotate/transform.

### Shape operations

- **What it is:** Commands under Objects > Annotations: merge selected
  (union), make inverse (everything else inside the parent), expand or
  contract by a distance (optionally keeping only the ring), split
  multi-part shapes, split by lines, remove small fragments and holes, fill
  holes, simplify (reduce vertices), duplicate, create a full-image
  annotation, specify an annotation by exact coordinates.
- **How users use it:** Select annotations, run the command, fill in a small
  dialog (for example expansion distance in µm).
- **Patina:** **MVP (P2)** for merge, subtract, fill holes, simplify,
  full-image annotation. **MVP (P4)** for expand/contract (needed for "tumour
  margin" analysis). **Later** for split by lines and the rest.

### Copy, paste and transfer between images

- **What it is:** Copy selected objects to the clipboard as GeoJSON; paste
  into another image or another z/t plane; "Transfer last annotation" brings
  the last drawn shape to the current image.
- **How users use it:** Ctrl/Cmd+C and V; Shift+E for transfer.
- **Patina:** **MVP (P2)** for GeoJSON copy and paste (shares the GeoJSON
  code). **Later** for transfer-last.

### Selecting and deleting

- **What it is:** Click to select, Ctrl/Cmd+click to add; select all
  annotations, all detections, by class; delete selected, delete all of a
  type.
- **Patina:** **MVP (P2).**

## Lists and panels

### Annotations tab

- **What it is:** A list of annotations in the current image beside the class
  list. Selecting in the list centres the viewer on the object. The class list
  has buttons to set the class of selected objects and to add, remove and
  recolour classes.
- **Patina:** **MVP (P2).**

### Object descriptions

- **What it is:** A panel showing an object's description, rendered as
  Markdown or HTML.
- **Patina:** **Later.**

## Performance limits worth noting

QuPath documents that annotations favour flexibility over speed: hundreds
are normal, tens of thousands are possible but slow. Detections are cheaper.
Patina should keep the same split (editable annotations, read-mostly
detections in a spatial index) and measure both from P2 on.
