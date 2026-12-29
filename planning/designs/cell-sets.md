# Several sets of cells on one slide

Built 2026-12-28 as the step between prediction layers and [outside methods](../../docs/outside-methods.md). How it works
today is in [the manual](../../docs/analysis.md#several-sets-of-cells-on-a-slide). Left over: an outside method that returns cells.

**Why.** A slide could hold one set of cells. Running a second model over it replaced what the first had found, so two
models could not be compared, and an outside method that returns cells would have overwritten a person's work.

## Decisions

- **One set stays the current one.** Measurements, classes, gates, plots and exports all work on "the cells of the slide". Giving
  each of them a choice of set would have changed most of the app, and made it easy to read a number from the wrong set.
  Switching is one click instead.
- **The others are prediction layers of the kind `cells`.** They use the same store, trash, access rules and copying
  between projects as score maps, on a computer and on a server.
- **Another model never overwrites.** When a run would replace cells that no kept set has, all of them are kept first. A
  second run of the same model replaces its own cells, as before, or every change of a threshold would leave a set behind.
- **Comparing pairs centres, not outlines.** Models outline differently, so overlap would mostly measure how far each
  grows a cell. Centres at most 3 µm apart count as the same cell. A million cells take about a second.
- **Only the area searched for both counts,** when it is recorded. Otherwise a run on one region would look as if it missed
  the rest of the slide.
- **No set is called right.** The words are "in both" and "only in", never "missed" or "false".

## Known limits

- Undo of a run on a server or a cluster brings the cells back but leaves the kept set.
- In the browser, a kept set loads in one go, so a very large one holds the page up for a moment.
