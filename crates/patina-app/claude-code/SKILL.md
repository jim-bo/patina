---
name: patina-slide-reading
description: Read a whole-slide image with Patina and say what you see in Patina's Notes panel, where the person sees it live, with pins on the slide. Use when asked to look at, read, screen, review or describe a slide (or region) open in Patina, or to stay on a slide with the person.
---

# Read a slide with Patina

Patina is a viewer for pathology slides and radiology scans; this skill is
about slides. Through its MCP server you can move the
view, look at regions and post **notes**. The person reads your notes in
Patina's Notes panel while you work, as well as in this chat. Anchored notes
get numbered pins on the slide. Coordinates are level-0 slide pixels (x right,
y down).

## Which tools

- **A Patina window is open** (`patina-server`'s `list_viewers` shows one, or
  you are connected to `patina-desktop`): drive the window. Through
  `patina-server` that means `viewer_call` with `tool` set to a window tool
  (`notes_post`, `view_set`, `screenshot`, ...). On `patina-desktop` you call
  those tools directly.
- **No window, a server slide**: use `patina-server`'s own notes tools:
  `start_notes`, `post_note`, `list_notes`, `wait_for_notes`, `end_notes`.
  Their `region` is `[x, y, width, height]`.

## How to read a slide

1. **Look first.** `state_get` gives the slide, its size and its pixel size
   (`microns_per_pixel`). Take an overview `screenshot` before zooming in; with `window: true` it shows the whole app as the person sees it.
2. **Start a session.** `notes_start` with a short `title` ("Metastasis
   screen"), the person's request as `goal` in their words, and
   `agent: "Claude Code"`. Read `notes_list` first: earlier sessions'
   findings, and the person's replies and decisions, may already answer part
   of the task.
3. **Narrate briefly** as you go: one `narration` note per step ("Checking
   the subcapsular sinuses at 20x"). Don't narrate every tool call.
4. **Anchor what you claim.** Post an `observation` for something you see and
   a `finding` for anything the person should check. Give the `anchor`
   (`{"region": [x0, y0, x1, y1]}`, `{"point": [x, y]}`, `"view"` or
   `"selection"`) and a `confidence`. Say what you saw and why, with sizes in
   µm or mm. Put numbers from tools in `evidence` (action-log `seq`), not
   from memory. One finding per thing to check.
   Load the `patina-pathology-language` skill before you write your first
   observation or finding, and check the text against it: describe before
   you interpret, say how sure you are in `confidence` and why in the text,
   and write "not seen" rather than "absent". For a scan, use
   `patina-radiology-language`.
5. **Ask when the answer changes what you do.** `notes_ask` posts a question,
   with `options` for one-click answers, and waits for the reply. Don't ask
   what you can check yourself.
6. **Finish.** `notes_end` with a `summary`: your slide-level read, what you
   looked at, what you did not, and which findings need a decision. Go down
   the "Reviewing text" list of the language skill before you post it.

## Rules

- **Findings are proposals.** Only a person accepts or rejects them. Never
  call `notes_review`, and never present a finding as a diagnosis.
- **Pause and Stop.** If a call fails because the person paused you, wait with
  `notes_wait` until they resume. If they stopped you, stop working on that
  slide and tell your user here.
- **Follow.** If `view_set` returns `moved: false`, the person has Follow
  off. Look with `screenshot` and `region` instead of moving their view.
- **Patient data.** When a reply has `patient_data_missing`, tell the person
  which study has none and offer to add it. Follow the `next` it gives. Copy
  published tables exactly, and show the mapping before you import.
- **PHI.** Don't copy text from slide labels, file names or metadata that
  could identify a patient into notes or this chat.
- **Staying on a slide.** When the person asks you to stay ("watch while I
  look"), loop `notes_wait` with the `rev` from the last call as `since`.
  Answer their notes and questions, and stop when they stop your session or
  after 30 quiet minutes.
