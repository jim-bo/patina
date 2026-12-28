# The layers and classes panel

**Built.** Designed 2026-12-18.
How it looks today: [Getting around](../../docs/getting-around.md).
Work: [#153](https://github.com/jim-bo/patina/pull/153); the browser and phone
versions came with the [web shell](web-shell.md).

## Why

One multiplex slide showed three overlapping lists. Half of the panel was
classes that were not on the slide, and 443,514 cells without a type sat in a
red class that reads as tumour. Nothing said who had made them.

## Decided

- **One list of layer cards.** Each has a plain name and a line with its source.
- **The legend sits inside its card** and lists only the classes in use.
- **Cells without a type are grey and say "Not typed yet".** Annotations without
  a class keep QuPath's red, so that files look the same in both.
- **The classes for drawing moved to the toolbar.** Shift+1 to 9 picks one,
  because plain digits switch channels.
- **Every layer has the same record:** what it is, who made it, how, its
  licence, its citation and its counts. A missing field says "not stated".
  Agents read the same record.
- **On a phone the list is a sheet from the bottom.**

The legend under each layer and the record come from QGIS, and the plain
descriptions from Minerva. Class names and colours stay QuPath's, so that files
still round-trip.
