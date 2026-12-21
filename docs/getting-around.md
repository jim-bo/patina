# Getting around

A rail down the left of the window holds Patina's places. It is there on
every screen, so you are always one click from any of them, and the slide
and project you have open stay open while you visit the others.

| Place | Shortcut | What it shows |
| --- | --- | --- |
| Home | ⌘1 | Projects in the slide library, recent slides, My work, and each server you can sign in to with what its own Home page shows: the slide to continue with, recent slides, reader studies and projects |
| Projects | ⌘2 | The open project's browser, or the slide library when no project is open |
| Viewer | ⌘3 | The open slide, with its tools and panels; greyed out until a slide is open |
| Catalog | ⌘4 | The Data catalog of public datasets (desktop app only) |
| Work | ⌘5 | My work: every case handed to you, on this computer and on each signed-in server |

At the foot of the rail, **Settings** opens the viewer preferences and
**Help** opens this manual.

Opening a slide or a project from any place takes you to it: a slide to
the Viewer, a project to Projects.

## A project's tabs

Inside a project, tabs across the top keep together everything made from
its slides:

| Tab | What it holds |
| --- | --- |
| Slides | The slides, with datasets, tags, filters and each slide's details |
| Results | The numbers analysis and checks wrote on each slide (slide QC, pixel classifier areas, scores), one row per slide. Metadata you typed stays in Slides |
| Figures | Figures with panels from the project's slides; **Open** to change or export one, **New figure** to start one |
| Studies | Reader studies on the project (server projects; shown to the study's coordinator) |
| Workflows | Each workflow's steps and how many slides are through each |
| Details | Name, where the project lives, and adding or importing slides |

The slide library has Slides, Results and Details. In Projects the
breadcrumb shows where the project lives: for a library project,
**Slide library** goes up to the whole library.

## The Viewer's modes

In the Viewer, a row of tabs at the start of the toolbar, before the drawing
tools (at the right of the title bar on a Mac), says what you are doing with
the open slide. In a narrow window the tabs show their icons only; point at
one for its name:

| Mode | What it does |
| --- | --- |
| Slide | One slide with its tools and panels |
| Compare | Slides side by side in linked panes. A **Slides** drawer lists the project's slides: drag one onto a pane, or click it to fill the next empty pane |
| Explore | Cell selection, populations, linked plots and density maps, in the Explore panel |
| Figure | Figure mode: build a multipanel figure from views of your slides (desktop app) |
| Review | Review mode: work through the cases a workflow hands you |

Leaving a mode closes what it opened (Compare's extra panes, the figure
window, review mode), and each mode keeps one panel on the right, so the
slide is never squeezed by several at once.

A slide opens with its side panels folded into slim strips at the edges of
the canvas, so the slide has the room. The left strip, **Layers**, shows how
many layers the slide has (annotations, cell detections, layers a dataset
brought); click anywhere on it to open the Layers panel. The first time a
slide with layers opens, a note beside the strip lists them, with **Show
layers** to open the panel. The right strip, **Display**, opens the display
and slide details.

## Back, forward and the breadcrumb

Next to the menus (in the title bar on a Mac) are **Back** and **Forward**
(⌘[ and ⌘]) and a breadcrumb that says where you are, such as
`Tonsil cohort › CRC-033 H&E`. Click the project in the breadcrumb to go
to its browser.

## Menus and command search

The menus are grouped by task: **File** (slides, projects, servers, the
Data catalog), **Edit**, **View** (the canvas, overlays, panels and image
display), **Go** (the places, back and forward), **Annotate** (drawing tools
and shapes), **Analyze** (detection, classification, measurement, gating,
slide QC), **Compare** (panes, linking, lenses, registration) and **Review**
(PHI checks, review queues, workflows, review mode).

Press **⌘K** (Go > Find a command…) and type what you want to do, such as
`zoom in`, `detect cells` or `export`. The list shows each command's menu
and shortcut; ↑ and ↓ move, Enter runs it, Esc closes. It also finds
commands that have no menu item.

## Help

**Help** at the foot of the rail (or F1) opens a Help panel beside
whatever is shown, with this manual's page for that place or Viewer mode:
Projects, Compare, Explore, Figure, Review mode, Work. The pages are
bundled with the app, so they work offline and match your version. Menu
items say what they do when you hover over them, and ⌘K finds any
command by what it does.

## For agents and scripts

Every place is a command in the **Go** menu, so agents and automation
scripts move around the same way: `go.home`, `go.projects`, `go.viewer`,
`go.catalog`, `go.work`, `go.back`, `go.forward`. `go.projects` takes a
`tab` (`slides`, `results`, `figures`, `studies`, `workflows`, `details`);
`view.mode` switches the Viewer's mode.
`go.where` returns the place shown (in Projects the tab, in the Viewer the mode), the places that can be gone to now, and whether back and
forward lead anywhere.
