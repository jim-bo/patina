# Notes

People write notes on a slide, and so can agents. This page starts with people; the rest is about
agents.

## Talking about a slide

On a Patina server, the notes are under **Review** in the browser and in the **Notes** panel of the
Mac app:

- **Add note** keeps what you write with the selected annotations or the part of the slide in view.
  In the browser that is what was selected or in view when you began to write. On a phone, where the tray covers half the slide, a note is about what you saw before you opened it, unless you have moved the slide since. If you look elsewhere
  meanwhile, the note says so and offers to move. Your words stay until you send them, reload the
  page or sign out.
  Everyone who can open the project can read it.
- A note or reply you have not sent yet waits on its slide: open another slide
  and come back, and it is still in the box, until you close Patina.
- **Reply** answers a note, one from an agent too. Replies stay under the note they answer.
- **@** and a name mentions someone who can open the project. The note waits under **Mentions** in
  their **Work**, which opens the slide at the note. It goes from there when they reply or someone
  resolves it. No e-mail is sent. An agent can't mention people.
- **Resolve** closes a note: it folds away, and its pin on the slide fades and goes behind the others. Anyone who can annotate can resolve it and **Reopen** it,
  and a person's reply opens it again.
- **New** marks what other people wrote or drew since you last had the slide open. The project's card
  and the slide say whose it is: "New from Ann Archer". Until you have opened a slide of a project,
  nothing in it is marked.

The Mac app does not show yet what is new, or the notes that mention you: those are under **Work** in
the browser.

## Agent notes

An AI agent that reads a slide through Patina's MCP tools can post what it sees **into Patina**,
not only into its own chat. The person watching the window sees the notes arrive live in the
**Notes** panel, with numbered pins on the slide where each finding, question or observation
was made, and a fading box showing where the agent is looking.

Notes are deliberate statements the agent chooses to post, such as "I'm checking the sinuses",
"Two foci of atypical cells here" or "Is this reactive or tumour?". They are not the agent's
hidden reasoning.

Notes are kept with the slide in a local project and on a Patina server, where everyone with
the slide open sees them live. It goes both ways: the agent can ask you something and wait for
the answer, wait for you while you look, and you can pause or stop it. The built-in assistant
comes later.

## What the person sees

- **Notes panel** (View > Notes panel, or `notes_panel`). It opens by itself when an
  agent posts its first note on a slide. Notes are grouped by session: the agent's name, its
  title and goal, and whether it is still working.
- **Narration** lines show what the agent is doing now.
- **Cards** for observations, findings, questions and summaries, each with its confidence and
  the place it refers to. **Show** moves the view there.
- **Findings** stay *proposed* until a person acts on them: **Accept**, **Reject**, **Edit** (accept
  it in your own words; the card keeps "The agent wrote: ..." and the report quotes it) or **Make
  annotation** (accept it and draw it as an annotation where it is anchored, named "Finding N",
  with its class when the project has that class and its text as the description). **Undo** puts
  a finding back to proposed and brings back the agent's words; an annotation made from it stays.
  **⌘Z** takes back the decision too, whichever it was, with the annotation made from it.
  Once reviewed, the agent can no longer change a finding.
- **Questions** show the agent's suggested answers as buttons, and a reply box. A reply is saved
  as a note the agent reads back with `notes.list`.
- **Pins** on the slide, numbered like the cards, with a dashed outline of the region; hover a
  pin for the note, or press it to open the note in the panel (in the browser, under **Review**).
  View > Show agent notes hides them.
- **Focus box**: a labelled box where the agent is looking, from `notes.focus` or when the agent
  moves the view or captures a region. It fades after 10 seconds.
- **Pause, Resume and Stop** under each agent session. Paused, the agent's next calls to this
  window wait (up to 100 seconds each) until you resume it, and its notes are refused. Stopped,
  its calls are refused at once with a message telling it to stop and tell its user; it can't
  start another session on the slide until you resume it. Reading notes and `notes_wait` still
  work, so it can wait for you. Only a person can pause, resume or stop.
- **Follow** (off when Patina starts). Off, an agent can't move your view, switch or close your
  slide or project, or go to another place or task unless you say so. Where it looks shows as its
  focus box. When it wants to open something, a card at the top says what: **Go there** lets it
  (and the steps that belong to it, for 5 seconds after it arrives), **Keep following** turns
  Follow on, **Stay here** refuses. The card goes after 50 seconds without an answer. The agent
  is told what you chose. It can still read, annotate and measure the slide you have open.
  `patina --follow` starts with Follow on; `--headless` and `--automation-port`, with nobody at
  the window, do too.
- **What can't be undone** asks on the same card, Follow on or off: writing a file,
  deleting a registration, a figure's panel or a classifier. So does clearing cells, which
  Undo brings back only until the slide closes. The card names the thing, or
  the file and its folder and whether it replaces one. Anything else an agent changes happens at
  once and shows in the corner, with **Undo**.
- **Trail**: where the agent has looked on this slide while taking notes, as faint outlines. On a server it also shades every part agents have looked at (from `GET .../slides/{s}/views`), stronger the finer the zoom; the PHI decision sheet has the same switch, **Show where agents looked**.
  Kept until the slide closes.

## Reviewing a project's notes

- The project's slide list shows each slide's notes: an **AI** chip with the number of findings
  to review and questions to answer on the slide's card, and an **Agent notes** column in the
  list view ("2 findings to review, 1 question"). The slide's details show the counts too.
- **Agent notes to review** in the filter bar keeps only slides with findings to review or
  questions to answer (`project.list-slides` with `filter.notes_to_review`).
- **My work** lists slides whose agent findings wait for review or whose questions wait for an
  answer, under **From agents**, with **Open** (the slide, with its Notes panel). On a server it
  lists the slides whose agents worked for you, in every project you can see
  (`GET /api/v1/my-work`, `notes`).
- **Review mode**: the case bar shows **AI: n findings to review** for the open slide; its menu
  lists them with **Show**, **Accept** and **Reject**, so you can decide them while stepping
  through cases.
- **File > Export agent notes…** writes the open slide's notes as a markdown report (`.md`:
  each session's summary, findings with who reviewed them, questions with their answers and
  observations; narration is left out) or as GeoJSON (`.geojson`: one feature per note, anchored
  notes with their place as the geometry and the note under `patina.note`, which QuPath
  ignores). `notes_report` returns the same report as text.
- **File > Import agent notes…** reads such a GeoJSON file into the open slide's notes, with new
  ids, as finished sessions; notes already there are skipped. A person only.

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
- **Mentions and resolving.** `mentions` in a post (`[{"login": ...}]`) must be people who can open
  the project; `{"op": "resolve", "id": ..., "resolved": true}` closes a thread. Both are a person's
  to do.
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
| `notes_ask` | Post a question (`text`, `options`, `anchor`) and wait up to `timeout` seconds (default 50, at most 100) for the person's answer. Returns `answer` (`null` if none yet) and `rev` |
| `notes_wait` | Wait up to `timeout` seconds for the person to reply or ask, review one of your findings, or pause, resume or stop you. Returns what changed and `rev`, to pass as `since` next time; `timed_out` when nothing did |
| `notes_review` | Accept, `amend` (with `text`, `class`, `anchor`), reject, `promote` (make an annotation) or `clear` a finding. A person only; an agent's call is refused |
| `notes_resolve` | Close the thread a note starts, or open it again (`resolved: false`). A person only |
| `notes_report` | The slide's notes as a markdown report |
| `notes_control` | Pause, resume or stop an agent session. A person only |
| `notes_follow`, `notes_trail` | Follow on or off (a person only); show the trail |
| `notes_let_move` | Answer the card an agent's call put up: `answer` is `go`, `stay` or, when it asks to move the screen, `follow`. A person only |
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
| `wait_for_notes` | Wait up to `timeout` seconds for people to reply, review your findings, or pause, resume or stop your session (`since`, the `rev` a notes tool returned) |

A person can pause or stop a server agent's session from the Notes panel too: its notes are
refused until they resume it, and `wait_for_notes` reports it.

## Staying on a slide

When you ask an agent to stay on a slide with you ("watch while I look at this"), it loops
`notes_wait`: each call returns as soon as you reply, ask it something in the panel, review one
of its findings, or pause or stop it, and otherwise after the timeout. It stops when you stop
its session, or after 30 idle minutes. This only happens while the agent is running a turn: an
agent that has finished its turn does not see new notes until it is asked to look again.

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

## Claude Code

`patina claude-code install` adds a skill that tells Claude Code how to read a slide with these
tools and guides to the wording of pathology and radiology, and `--mirror` adds an optional hook that copies Claude's chat text into its session as
narration (refused for the PHI profile). See [Claude Code](claude-code.md).
