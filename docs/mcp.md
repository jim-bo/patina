# Driving Patina from an AI agent (MCP)

`patina --mcp` serves the [Model Context Protocol](https://modelcontextprotocol.io)
on stdin and stdout, so an agent such as Claude Code, Claude Desktop or any
MCP client can open slides, move the view, look at the slide and read, draw
and edit annotations. The person can watch the window and keep working in it
at the same time; both sides share one undo history and one action log.

```sh
patina --mcp                         # a normal window the agent drives
patina --mcp slide.svs               # ...with a slide already open
patina --mcp --headless              # no window: render offscreen (servers, CI)
patina --mcp --headless --size 1600x1000
```

Claude Code, for example:

```sh
claude mcp add patina-desktop -- /path/to/patina --mcp
```

Logs go to stderr; stdout carries only MCP messages. When the client closes
stdin, Patina quits.

Where only approved AI may see patient data, Patina refuses other agents
anything about slides that may hold it. An approved one gives its token in
`PATINA_AI_TOKEN`: see [Which AI may see patient data](ai-approval.md#the-desktop-app).

## Over HTTP on this computer (`--mcp-http`)

Where MCP servers on stdio are not allowed (some managed computers allow
only servers on localhost), `patina --mcp-http [ADDR]` serves the same
tools at `POST http://ADDR/mcp`, by default `127.0.0.1:7273`. It goes with
everything `--mcp` goes with: a slide or project to open, `--headless`,
`--size`, and `--mcp` itself (both feed the same window).

```sh
patina --mcp-http                    # a normal window, MCP on 127.0.0.1:7273
patina --mcp-http 7300 slide.svs     # another port on 127.0.0.1
patina --mcp-http 127.0.0.1:7300 --headless
```

Every request needs `Authorization: Bearer <token>`. The token is made on
first use and kept in `mcp-token` in Patina's settings folder (on the Mac
`~/Library/Application Support/Patina/mcp-token`, or `$PATINA_CONFIG_DIR`),
readable only by you; delete the file for a new one. On start Patina prints
the line that registers it:

```sh
claude mcp add --transport http patina-desktop http://127.0.0.1:7273/mcp \
    --header "Authorization: Bearer $(cat "$HOME/Library/Application Support/Patina/mcp-token")"
```

The shell reads the file when you run `claude mcp add`, so the registration
holds the token: it keeps working across restarts until the file is deleted.

How it differs from stdio:

- **Transport.** Stateless Streamable HTTP, the same as `patina-server`'s
  `/mcp`: a POST carries one JSON-RPC message or a batch and gets a JSON
  reply; notifications get `202 Accepted` with no body; `GET` is `405`
  because there is no event stream. A missing or wrong token is `401`, and a
  request with another site's `Origin` (a web page in a browser) is `403`.
- **Clients come and go.** Patina does not quit when a client disconnects;
  it runs until you close it, and several agents can attach one after
  another or at once. Their tool calls run one at a time on the viewer.
- **Address.** `ADDR` is `HOST:PORT` or a bare port on `127.0.0.1`. Any
  address other than loopback gets a warning, as with `patina serve`: it is
  plain HTTP, so keep it on this computer.
- If the port is taken, Patina still opens and says so in the window.

Two more ways in, described in [web.md](web.md): in the browser version the
same tools are on `window.patina` and registered with WebMCP, and a Patina
server answers MCP at `/mcp` for agents that work on its projects without a
viewer, with the signed-in user's permissions (compared below).

## Driving your open windows through patina-server

`patina-server` can drive the Patina windows you have open, so one MCP
covers data and the viewer. Each window opens a WebSocket to the server
(`/api/v1/viewers/connect`), signed in as you, and offers the same tools as
`patina-desktop`. The server keeps no list of past ones.

| Tool | What it does |
| --- | --- |
| `list_viewers` | your connected windows and tabs: id, name, kind, what is open |
| `viewer_tools` | the tools one viewer offers, with their schemas |
| `viewer_call` | run one of them (`view_set`, `objects_add`, figure commands, ...) and return its result, images included |
| `viewer_screenshot` | look at the window's canvas, a region of the slide (`[x, y, width, height]`), or with `window: true` [the whole app window](#seeing-what-the-person-sees) |
| `open_in_viewer` | open one of the server's slides in the window, at a region (`[x, y, width, height]`) if given |
| `start_viewer` | open Patina on this computer when no window is connected, and wait for it to join |

When no window is open, `viewer_call` and `open_in_viewer` (with no
`viewer` given) open Patina themselves and wait up to 30 seconds for it to
join, as `start_viewer` does. Only the desktop app's own server does this
(`patina serve` with the app's data folder, which the app starts on its
own), and only for its own account; `PATINA_NO_APP_LAUNCH=1` turns it off.
Any other server answers that you should open Patina yourself.

For PHI work and open data in separate Claude Code configurations, run two
Patina profiles (`PATINA_CONFIG_DIR`), each with its own server, port and
windows; see [server.md](server.md#two-profiles-side-by-side).

The desktop app joins this computer's server on its own (see
[server.md](server.md#started-by-the-desktop-app)); a server on another
computer only once you tick it under Settings > Agents, and there without
the tools that reach this computer's files (opening files by path,
exports) unless you also tick "with access to this computer's files".
While agents can drive a window, its bar says "Agents connected" ("Agent
working…" during a call); clicking it opens Settings, where "Let AI agents
drive this window through Patina servers" turns the relay off.

Opening a slide or project, or going to another place, waits up to 50 seconds
for the person's answer on a card in the window, unless they turned on
[Follow](notes.md). `moved: false` in the reply means nothing moved.

What can't be undone waits for the person's answer on the same card every time,
Follow on or off: writing a file, and deleting a registration or its points, a
figure's panel, a density map or a pixel classifier. So does clearing cells,
which Undo brings back only until the slide closes. These
tools carry `destructiveHint: true`. `done: false` in the reply means the
person said no or didn't answer, and nothing was done. Every other change
happens at once and shows in the corner of the window, with **Undo** where there
is one. With `--headless` or `--automation-port` nobody is at the window, so
nothing asks.

`viewer` may be left out when one window is connected. Only the user who
connected a window sees or drives it: not administrators, and guests cannot
connect one. A call waits up to 120 seconds; a window runs at most 4 at once
and each one lands in its undo history and action log as `agent`. A browser
page must come from the server itself to connect.

## patina-desktop and patina-server

Patina has two MCP servers, and they name themselves so an agent with both
connected can tell them apart:

| | `patina-desktop` | `patina-server` |
|---|---|---|
| Started by | `patina --mcp` (stdio) or `patina --mcp-http` (HTTP on localhost) | `patina serve` or `patina-server`, at `POST /mcp` (HTTP) |
| Acts on | the app on this computer: its window, open slide and open project (local or on a server) | every project the signed-in user may see on that server, with no viewer |
| Tools | every registry command ([commands.md](commands.md)), plus `screenshot` and `wait` | about 70 data tools ([web.md](web.md#remote-mcp-on-the-server)) |

Register both under these names:

```sh
claude mcp add patina-desktop -- /path/to/patina --mcp
# or, where only localhost HTTP servers are allowed, with `patina --mcp-http` running:
#   claude mcp add --transport http patina-desktop http://127.0.0.1:7273/mcp --header "Authorization: Bearer $(cat <token file>)"
claude mcp add --transport http patina-server http://127.0.0.1:7272/mcp \
    --header "Authorization: Bearer $(cat "$TOKEN_FILE")"
```

`patina serve` prints the second line with its own address and token file
(`server/mcp-token` in Patina's settings folder, which stays the same across
restarts). The desktop app starts that server when none is running, and
Settings shows the line with a Copy button; see
[server.md](server.md#started-by-the-desktop-app).

Only the desktop has the viewer and the analysis that works on what you
see: navigation and screenshots, drawing and editing annotations, channel
display, multiplex gating and phenotypes, Compare and registration, Explore
(plots, populations, UMAP), density maps, reader studies, public datasets and
local projects. It reaches a server project too, once it is open in the
app (`server.open-project`), with the same permissions.

Both can set up a study, on this computer alone or on a server, with the
same rules (`patina_core::setup`): at most 200 slides per call, each with
its case, into a dataset and under tags; the PHI check on new slides; and
a PHI status per slide that an agent may tighten but never clear.

| Setting up a study | `patina-desktop` (open project) | `patina-server` |
|---|---|---|
| New project | `project_new` | `create_project` |
| Add slides with their cases | `project_register_slides` | `register_slides` |
| Datasets | `project_create_dataset`, `project_link`, `project_unlink` | `create_dataset`, `link_slides`, `unlink_slides` |
| Check for PHI | `phi_check` (files on this computer) | `phi_check` (files on the server, as a job) |
| Public datasets | `catalog_search`, `catalog_show`, `catalog_slides`, `catalog_plan`, `catalog_add_to_project`; local copies: `catalog_keep_copy`, `catalog_copies`, `catalog_pause_copy` | `catalog_search`, `catalog_describe`, `catalog_slides`, `catalog_plan`, `catalog_load` (as a job); for administrators `catalog_keep_copy`, `catalog_copies`, `catalog_pause_copy` ([catalog.md](reference/catalog.md#on-a-server-the-catalog-over-mcp)) |
| Patient and sample data | `clinical_add_published`, `clinical_import`, `clinical_patients`, `clinical_summary` and more ([clinical.md](reference/clinical.md#with-an-ai-agent)) | `patient_data`, `add_published_patient_data`, `import_patient_data`, `count_cells`, `find_patients`, `summarise_patients`, `patient_fields` |
| PHI status | `phi_status`, `phi_set` | `phi_status`, `set_phi` |
| Review queue | the `needs-review` tag and `review_*` | the `needs-review` tag and `review_*` ([review.md](review.md#on-a-patina-server)) |
| Hand review out to people | `workflow_*` on a server project, `work_list` | `create_workflow`, `assign_cases`, `distribute_cases`, `workflow_status`, `my_work` ([workflows.md](workflows.md)) |
| Multipanel figures | `figure_*` from the viewer's views, saved in the settings folder | `create_figure`, `add_figure_panel`, `get_figure`, `preview_figure`, `export_figure` and more, kept in the project ([figures.md](figures.md#on-a-server-patina-server)) |

Only the server has: `audit_log` and `annotation_revisions` (history),
`list_server_files` (browsing the server's slide folders), `list_jobs` and
`cancel_job` across all the user's jobs, `download_models` into the server,
`get_tile`, and `get_region` and `viewed_regions` (any part of a slide as
a picture with no window open, and what was looked at;
[server.md](server.md#pictures-of-regions-and-what-was-looked-at)). It also works across projects in one session, where the
desktop works on the one open project.

## Tools

Every command in the registry is a tool, with its description and a JSON
Schema for its arguments. A command id becomes a tool name by replacing `.`
and `-` with `_` (`objects.add` is `objects_add`). Commands that only make
sense at the keyboard (file dialogs, the properties dialog, the clipboard)
are left out. New registry commands, including those from extensions, show
up as tools with no extra work. [commands.md](commands.md) lists every
built-in command; a test regenerates it from the registry, so it stays
current.

Arguments are checked against that schema before a command runs, on the
desktop and on a server alike: an argument the schema does not name, or a
value of the wrong JSON type, is an error that lists the arguments the
tool takes (with a "did you mean" for a near miss), never silently
ignored. A command that takes no arguments refuses any.

| Tool | What it does |
| --- | --- |
| `state_get` | Slide name, size, pixel size, levels, viewport centre and zoom, the visible slide region, channels, hidden layers, tool, selection, undo and redo labels |
| `file_open_path`, `file_demo` | Open a slide file or server URL, or the generated demo slide |
| `view_set` | Fit a slide `region` `[x0, y0, x1, y1]` or an `annotation` id, or set `center` and `zoom` |
| `screenshot` | The canvas as a PNG image, after every visible tile has loaded. With `region` it fits that region, captures it and puts the view back; with `window: true` it is [the whole app window](#seeing-what-the-person-sees) |
| `wait` | Return once every visible tile has loaded |
| `objects_get` | Annotations as QuPath-compatible GeoJSON, with measurements (area, perimeter, length in px and µm) under `properties.patina`. Filter with `ids`, `selected_only` or `bbox` |
| `objects_add` | Add from a GeoJSON `geometry`, a `rectangle` or an `ellipse` (`[x, y, w, h]`), with `name`, `class`, `color`, `locked`, `description`, `owner`, `visible` |
| `objects_update` | Change any of those on an existing annotation |
| `edit_delete`, `objects_translate`, `objects_select`, `objects_set_class`, `objects_lock`, `objects_unlock` | Edit by id (default: the selection) |
| `objects_move_point`, `objects_remove_point` | Move or remove one point of a set of points, by `id` and `point`, counted from 0 |
| `objects_wand` | Grow a wand region from a seed `x`, `y` within `radius` (default 100 px), from the displayed colours, and add it (or, with `add: false`, only return the geometry) |
| `objects_select_in` | Select the annotations whose centre lies inside a shape, or that a line crosses, as selection mode does |
| `objects_merge`, `objects_subtract`, `objects_fill_holes`, `objects_simplify`, `objects_full_image` | Shape operations |
| `objects_import`, `file_import_annotations`, `file_export_annotations` | GeoJSON text or files |
| `objects_classes`, `objects_add_class` | The classification list |
| `edit_undo`, `edit_redo` | Undo and redo the last change, whoever made it: annotations, gates and populations, channel and brightness settings, and the project's tags, datasets, values and names |
| `project_new`, `project_open`, `project_add_slides`, `project_list_slides`, `project_open_slide`, `project_tag`, `project_set_metadata`, `project_import_csv`, `project_import_qupath`, `project_link`, `project_move`, `project_paste_display`, ... | Projects: create and open them, add slides, filter, organise into datasets, tag, set and import metadata, copy display settings. See [projects.md](projects.md) |
| `clinical_import`, `clinical_add_published`, `clinical_map`, `clinical_tables`, `clinical_patients`, `clinical_summary`, `clinical_export`, `clinical_fields`, `clinical_remove` | Patient and sample data: import a table, say which columns can be compared between studies, find patients by them, count them, compare survival, and save them as a table. See [Patient and sample data](reference/clinical.md) |
| `review_start`, `review_status`, `review_decide`, `review_next`, `review_next_undecided`, `review_export`, `review_import_candidates`, `review_sheet`, `suggest_answers`, `suggest_triage` (`review_triage` on the desktop), ... | Review queues: step through a project's tagged slides, record a decision on each, export the decisions and Redact regions; read a slide's PHI decision sheet and suggest answers on it (a person accepts them and signs off). See [review.md](review.md) |
| `work_list`, `work_open`, `workflow_create`, `workflow_assign`, `workflow_distribute`, `workflow_status` | My work and review workflows: the cases to review on this computer and each server, opening one, and handing a server project's cases out to reviewers. See [workflows.md](workflows.md) |
| `analysis_detectors`, `analysis_detect`, `analysis_status`, `analysis_cancel` | Cell detection (StarDist and any detector an extension adds) on an annotation, a rectangle or the whole slide, in the background. `wait` returns when it has finished. See [analysis.md](analysis.md) |
| `analysis_list_models`, `analysis_download_models`, `analysis_download_status`, `settings_data_folder` | Download models into the data folder, and get or set that folder |
| `multiplex_measure`, `multiplex_set_gate`, `multiplex_set_phenotype`, `multiplex_override`, `multiplex_counts`, `multiplex_export_positivity`, `multiplex_compare`, `multiplex_set_channel_names`, ... | Multiplex: compartment measurements, marker gates, phenotypes, counts, positivity export and reader agreement. See [multiplex.md](multiplex.md) |
| `selection_set`, `stats_summary`, `stats_histogram`, `stats_open_plot`, `population_save`, `embedding_compute`, `density_create`, `explore_state`, ... | Explore: the shared cell selection, statistics for a scope (slide, view, lens, annotation, selection, population), linked plots, populations, UMAP/PCA and density maps. See [explore.md](explore.md) |
| `view_lens`, `lens_set`, `lens_state`, `lens_stats` | The channel lens |
| `detections_summary`, `detections_table`, `detections_select`, `detections_classify`, `detections_export_csv`, `detections_export_geojson`, `detections_import_geojson`, `detections_clear` | The detections and their measurement table |
| `notes_start`, `notes_post`, `notes_ask`, `notes_wait`, `notes_list`, `notes_focus`, `notes_end`, ... | Post what you see into Patina's Notes panel, with pins on the slide, and read the person's replies and reviews. On `patina-server` without a window: `post_note`, `wait_for_notes`, `list_notes` and the rest. A person can pause or stop an agent from the panel. See [notes.md](notes.md) |
| `state_action_log` | Recent commands: who ran them (`user`, `script` or `agent`), arguments, results |
| `view_*`, `image_*`, `tools_*` | Everything in the menus |

All coordinates are level-0 slide pixels, x to the right, y down, the same
as QuPath's GeoJSON. Annotations an agent adds record `agent` as their
author and owner.

## How it works

Tool calls go through the same queue as `--automation-port`
([testing.md](testing.md)) and run on the UI thread between frames, as
registry commands. That is the design rule from the plan: every action is a
registry command, never UI-only, so menus, shortcuts, canvas tools, scripts
and agents all take the same path, land in the same undo history and are
logged the same way.

`--headless` runs the real viewer inside an offscreen egui harness with the
wgpu renderer, the one the UI tests use, so screenshots look exactly like the
window. It hides the cards and the overview map so the canvas gets the
whole frame; read their contents with `state_get` instead. A `window: true`
screenshot therefore shows the headless window as it is, without them.

## Seeing what the person sees

`screenshot` (and `viewer_screenshot`) with `window: true` returns the whole
app window: the bars, side panels, open menus, dialogs and messages, at the
size the person has it, on any screen (Home, My work, a project's slides, the
slide). No slide needs to be open, and nothing is moved, opened or closed for
it. The longest edge is 1568 pixels unless `max_size` says otherwise (up to
4096), as PNG, or JPEG when the PNG would be over 1.5 MB. The text part gives:

- `scale`: image pixels per window point;
- `canvas`: the part of the slide no panel covers, `[x0, y0, x1, y1]` in the image, and
  `region`, the slide pixels it shows (both null when no slide is on screen);
- `settled`: false when tiles or a server were still loading after 5
  seconds, when the picture is taken anyway.

What differs from the person's screen:

- **PHI.** The decision sheet shows the person real metadata values, which
  agents never get ([review.md](review.md)). In the picture they are masked,
  and label and macro images are covered. The person may see that flicker for
  a moment. Names of projects, cases, slides and files do show; agents read
  those through the other tools as well. So does anything on the slide itself.
- **The system's own parts** are not in it: the Mac menu bar, the window's
  buttons, file pickers and other apps. While a file picker is open, calls
  wait until it closes.
- **In the browser**, where the panels are HTML around the canvas, a page may
  not photograph itself, so Patina draws a copy of the page. It has no hover
  or focus highlights, and a browser that refuses it gets an error saying so.

## Not yet

- WebMCP for the browser build comes with the web client (Phase 5).
- Brush strokes are drawn by people only; agents add finished shapes, or
  grow a wand region from a point with `objects_wand`.
- No streaming of progress for long operations; every tool call returns when
  the command has run. Cell detection runs in the background instead: poll
  `analysis_status` or call `wait`.
