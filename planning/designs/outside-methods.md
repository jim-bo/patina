# Outside methods: running someone else's program on a slide

**Partly built.** The proposal with all phases is [pull request 761](https://github.com/jim-bo/patina/pull/761).
This page says what is built and what was decided while building it. How it works today:
[Outside methods](../../docs/outside-methods.md).

| Part | Status |
| --- | --- |
| Prediction layers: score maps and scored points | Built |
| [Several sets of cells on one slide](cell-sets.md) | Built |
| A local runner: `method.toml`, the job folder, progress, cancel | Built |
| In the desktop app: the window, consent, results with Undo, agent commands | Built |
| A real open model: metastasis in lymph nodes | Built, tried on two slides |
| Many slides at once, and the numbers in the project's tables | Built, in the desktop app |
| Cells, regions and masks as results | Open |
| Containers, tiles instead of files, servers and clusters | Open |

## Decided

- **Off by default, and only for cleared slides** (2026-12-28). A program started from
  the command line can read any file and use the network, and Patina can't prevent it.
  So it gets only slides that are public or signed off as de-identified, and each
  Patina setup has its own switch.
- **Only a person gives consent.** They switch outside methods on, add a folder and allow
  each method after reading its command. No agent command does any of these. A method
  whose files changed has to be allowed again.
- **The state the project keeps decides** whether a slide is cleared, not what the
  slide's own fields say.
- **Results are prediction layers**, marked as unreviewed by Patina and not by the
  method. A run is one step of Undo.
- **A method says what its results can't tell** (`limits`), and Patina repeats it beside
  every result. In a try-out, a slide without metastasis got 39 high scores, and the
  warning was only in the manual.
- **Many slides are one run** (2026-12-30). They go one after another, because a method
  may need all the memory or the only graphics card. Each slide is cleared again just
  before its turn. A failure stays with its slide, unless the first three fail alike.
- **Finished slides are never thrown away.** Stop keeps them, and the same run goes on
  from there: the layers say which method, files, settings and outlines made them.
- **A method gets the pixel size the project has.** A streamed slide and its local copy can
  state sizes a hair apart (0.002% on CAMELYON16), and the lymph node model's counts moved by
  up to five patches with it. So it doesn't matter how the slide was opened.
- **The numbers of a run on many slides go to the project.** Those of slides with a case
  also go to a patient-data table, one for each version of the method and its settings,
  so that numbers made in different ways are never in one column. What a number is out of
  has its own column, because it differs from slide to slide.
