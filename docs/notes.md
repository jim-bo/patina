# Agent notes

An AI agent that reads a slide through Patina's MCP tools can post what it sees **into Patina**,
not only into its own chat. The person watching the window sees the notes arrive live in the
**Notes** panel, with numbered pins on the slide where each finding, question or observation
was made, and a fading box showing where the agent is looking.

Notes are deliberate statements the agent chooses to post, such as "I'm checking the sinuses",
"Two foci of atypical cells here" or "Is this reactive or tumour?". They are not the agent's
hidden reasoning.

Notes are kept with the slide in a local project and on a Patina server, where everyone with
the slide open sees them live. Questions that wait for an answer, Pause/Stop/Follow, and the
built-in assistant come in later steps.

## What the person sees

- **Notes panel** (View > Notes panel, or `notes_panel`). It opens by itself when an
  agent posts its first note on a slide. Notes are grouped by session: the agent's name, its
  title and goal, and whether it is still working.
- **Narration** lines show what the agent is doing now.
- **Cards** for observations, findings, questions and summaries, each with its confidence and
  the place it refers to. **Show** moves the view there.
- **Findings** stay *proposed* until a person clicks **Accept** or **Reject** (and **Undo** puts
  them back). Once reviewed, the agent can no longer change them.
- **Questions** show the agent's suggested answers as buttons, and a reply box. A reply is saved
  as a note the agent reads back with `notes.list`.
- **Pins** on the slide, numbered like the cards, with a dashed outline of the region; hover a
  pin for the note. View > Show agent notes hides them.
- **Focus box**: a labelled box where the agent is looking, from `notes.focus` or when the agent
  moves the view or captures a region. It fades after 10 seconds.

## Where notes are kept

In a project, a slide's notes are saved in the project with the slide and come back when the
slide is opened again. With no project open, notes are kept until the slide closes, and the
panel says so. Notes are not yet copied into `.patina` transfer files.

### On a Patina server

On a server project, notes are stored on the server and changed one at a time, so two windows
(or a person and an agent) posting at once both land:

- **Who wrote it.** The server records the signed-in account. A note from an agent driving a
  window carries the agent's name and the account it acts for; a person's carries their name.
  The server applies the same rules as the app: only a person reviews findings, an agent
  changes only its own notes, and not once they are reviewed.
- **Who may.** Anyone who can see the project can read its notes; posting, replying and
  reviewing need the right to annotate.
- **Live.** After each change the server tells the open desktop windows of everyone who can see
  the project (over the viewer relay), and they take the new notes in. Other windows, and the
  browser build, check every 10 seconds. The Notes panel opens by itself the first time an
  agent's note arrives.

The API is `GET` and `POST /api/v1/projects/{p}/slides/{s}/notes` and
`GET .../notes/rev` (see [the API reference](api.md)).

## Tools

Every tool acts on the open slide. Coordinates are level-0 slide pixels.

| Tool | What it does |
| --- | --- |
| `notes_start` | Start a session with a `title`, and optionally the person's `goal`, your `agent` name and `model`. Optional: `notes_post` starts one for you |
| `notes_post` | Post a note: `text`, `kind` (`narration`, `observation`, `finding`, `summary`, `question`, `reply`), `anchor`, `confidence`, `class`, `options` (for a question), `evidence` (action-log `seq` numbers), `reply_to`. Returns the note id and its pin number |
| `notes_update` | Change one of your notes, until a person has reviewed it |
| `notes_list` | The slide's sessions and notes, filtered by `kind`, `session`, review `status`, or `after` a note id to see what is new, such as the person's replies |
| `notes_focus` | Show where you are looking (`region`, `point`, `label`), without moving the person's view |
| `notes_end` | End the session, with an optional closing `summary` |
| `notes_review` | Accept, reject or clear a finding. A person only; an agent's call is refused |
| `notes_panel` | Show or hide the Notes panel |

An `anchor` is `"view"` (the current view), `"selection"` (the selected annotations),
`{"region": [x0, y0, x1, y1]}`, `{"point": [x, y]}`, `{"polygon": [[x, y], ...]}` or
`{"annotations": [id, ...]}`.

Through `patina-server`, the same tools are reached with `viewer_call`, for example
`viewer_call {"viewer": "v1", "tool": "notes_post", "arguments": {...}}`.

### With no window: patina-server's own notes tools

An agent can also post to a server slide directly, without a window. Every tool takes `project`
and `slide`, and `agent`, the name people see:

| Tool | What it does |
| --- | --- |
| `list_notes` | The slide's sessions and notes, with people's replies and review decisions |
| `start_notes` | Start a session (`title`, `goal`, `model`) |
| `post_note` | Post a note (`text`, `kind`, `confidence`, `class`, `options`, `reply_to`, `session`), placed with `region` `[x, y, width, height]`, `point` `[x, y]` or `polygon` |
| `update_note` | Change your note until a person reviews it |
| `end_notes` | End your session, with a `summary` |

```json
{"kind": "finding",
 "text": "Cluster of large atypical cells in the subcapsular sinus, about 0.4 mm across.",
 "anchor": {"region": [41200, 18800, 42900, 20100]},
 "confidence": "medium",
 "class": "Tumor"}
```

## Limits

A note's text is up to 4 KB, a question has up to 8 options, a session holds up to 2,000 notes
and a slide up to 10,000.
