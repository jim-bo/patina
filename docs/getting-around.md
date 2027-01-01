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

The browser has the same rail, with Home, Projects, Viewer and Work, and
Catalog on a site that has one. Each goes back to where you left it. On a
phone these places are a bar along the bottom, and over a slide they are in
the menu under the slide's name.

At the foot of the rail, **Settings** opens the viewer preferences and
**Help** opens this manual, and the way into the
[guided demos](guided-demos.md).

Opening a slide or a project from any place takes you to it: a slide to
the Viewer, a project to Projects. What you can rely on everywhere is in
[How Patina should behave](design.md).

## A project's tabs

Inside a project, tabs across the top keep together everything made from
its slides:

| Tab | What it holds |
| --- | --- |
| Slides | The slides, with datasets, tags, filters and each slide's details |
| Summary | How many patients have each age, stage or other value, and how long they lived. It needs [a table about them](reference/clinical.md#on-screen) |
| Patients | The project's patients, with a page for each: values, scans and slides |
| Results | The numbers analysis and checks wrote on each slide (slide QC, pixel classifier areas, scores), one row per slide. Metadata you typed stays in Slides |
| Figures | Figures with panels from the project's slides; **Open** to change or export one, **New figure** to start one |
| Studies | Reader studies on the project (server projects; shown to the study's coordinator) |
| Workflows | Each workflow's steps and how many slides are through each |
| Details | Name, where the project lives, and adding or importing slides |

The slide library has Slides, Summary, Patients, Results and Details. Its
patients are [those of all its projects](reference/clinical.md#across-projects). In Projects the
breadcrumb shows where the project lives: for a library project,
**Slide library** goes up to the whole library.

## The Viewer's tasks

The slide fills the window. Tabs over it say what you are doing with it,
and one card on the left holds what that task needs:

| Task | What its card holds |
| --- | --- |
| Look | Everything on the slide: annotations, cells and catalog layers, each with its count, colours and an eye to hide it; the channels (or brightness and colour); the slide's details |
| Annotate | The class new shapes get, how annotations are drawn, and the list of them. The drawing tools and undo sit under the tabs |
| Cells | Detected cells by type, **Detect cells…**, the measurement table, markers and gates, and selections, populations and plots |
| Compare | The layout, how the panes move together, registration and the lens, and the project's slides: drag one onto the pane it should go in, or click it to fill an empty pane or to make the pane it is in the active one; then channels, brightness and contrast for each slide on the canvas |
| Review | Review mode: work through the cases a workflow hands you |

The arrows at the top of the card fold it to a button that says what is on
the slide; the slide moves over to use the room. In a narrow window the
card starts folded. Where it doesn't fit beside the decision sheet or the
notes, such as in a small window with Help open, it folds to its button by
itself: press the button to put the card in their place, and fold it to get
them back. Notes opened where there is no room for the decision sheet too take
its place until you close them.

Around the slide:

- **Right**: the selected annotation, with its size, class, lock and delete;
  or agents' notes, or the review's decision sheet when one is open.
- **Bottom right**: zoom, the magnification (hover for the details), the
  whole slide, and the overview map.
- **Bottom left**: the scale bar, and above it what is going on: saving,
  progress with **Cancel**, and the pixel under the pointer.
- **Bottom middle**: the project's slides, one click to open the next.

In the channels, only those that are on have a slider. The rest are chips
under **Add a channel**; click one to turn it on, and a channel's name to
turn it off.

Leaving a task closes what it opened (Compare's extra panes, review mode)
and puts the drawing tool down. **Esc** steps back once each time you press
it: it drops the shape you are drawing, then puts the tool down, then clears
the selection. Figure mode (`view.mode`, or **Find
anything**) builds a multipanel figure from views of your slides in the
desktop app.

## Back, forward and the breadcrumb

Next to the menus (in the title bar on a Mac) are **Back** and **Forward**
(⌘[ and ⌘]) and a breadcrumb that says where you are, such as
`Tonsil cohort › CRC-033 H&E`. Back returns to the place or the Viewer's
task you were in before, with the slide or project that was open there, and
changes nothing you did there. A slide that has to be opened again comes back
at the same place and zoom, with the second slide if you were comparing two. A slide or project that is gone is passed over. Click the project in the breadcrumb to go
to its browser. A slide opened from the Data catalog is by itself, in no
project, and reads `Catalog › its name`; **Add to** your open project is
beside it.

## Menus and command search

The menus are grouped by task: **File** (slides, projects, servers, the
Data catalog), **Edit**, **View** (the canvas, overlays, panels and image
display), **Go** (the places, back and forward), **Annotate** (drawing tools
and shapes), **Analyze** (detection, classification, measurement, gating,
slide QC), **Compare** (panes, linking, lenses, registration) and **Review**
(PHI checks, review queues, workflows, review mode).

Press **⌘K**, or click **Find anything** at the top right, and type what you want to do, such as
`zoom in`, `detect cells` or `export`. The list shows each command's menu
and shortcut; ↑ and ↓ move, Enter runs it, Esc closes. It also finds
commands that have no menu item. When nothing on screen shows what a command
did, a message says that it ran.

**View > Action log** lists what was done since the window opened, newest first:
by you, by a script or by an agent, and what could not be done.

## Help

**Help** at the foot of the rail (or F1) opens a Help panel beside
whatever is shown, with this manual's page for that place or task:
Projects, Compare, Cells, Figure, Review mode, Work. The pages are
bundled with the app, so they work offline and match your version. Menu
items say what they do when you hover over them, and a grey one says why, and ⌘K finds any
command by what it does.

## For agents and scripts

Every place is a command in the **Go** menu, so agents and automation
scripts move around the same way: `go.home`, `go.projects`, `go.viewer`,
`go.catalog`, `go.work`, `go.back`, `go.forward`. `go.projects` takes a
`tab` (`slides`, `results`, `figures`, `studies`, `workflows`, `details`);
`view.mode` switches the Viewer's task (`look`, `annotate`, `cells`,
`compare`, `figure`, `review`; `slide` and `explore` still work).
`go.where` returns the place shown (in Projects the tab, in the Viewer the mode), the places that can be gone to now, and whether back and
forward lead anywhere.
