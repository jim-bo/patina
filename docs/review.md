# Review queues

A review queue takes the slides of a project that carry one tag and puts
them in front of a person one at a time, with a decision to record on each.
It was built for de-identification: a pipeline flags slides that may have
writing on them, and a person decides whether the marks are text to redact
or a pathologist's marker circling tissue. Nothing in it is specific to that
use; the queue is a tag and the answers are four fixed choices plus a note.

Everything is kept in the project file, so a review can stop and resume, be
shared by copying the `.patina` file, and be read by scripts.

## Working through a queue

1. Put the slides in a project and tag the ones to check `needs-review`
   (File > Add slides… with that tag, a CSV import, or `project.tag`).
   Patina's own PHI check ([phi.md](phi.md)) does this for you: every new
   slide file it flags is tagged `needs-review`.
2. Tools > Start review. The queue order is fixed, the review panel opens
   on the right and the first slide without a decision opens.
3. The panel shows progress, the slide's position in the queue, its label
   and macro images as wide as the panel, what the PHI check found (masked),
   a note field and the decisions.
4. Choose a decision. It is saved with your name and the time, and the next
   undecided slide opens.
5. To redact writing on the slide itself, draw regions of class `Redact`
   over it (any drawing tool) before choosing **Text: redact**. Every slide
   the queue opens gets the `Redact` and `Candidate` classes if it lacks
   them.
6. **Export decisions…** writes the decisions as CSV and every `Redact`
   region as one GeoJSON file next to it.

Tools > Stop review hides the panel; Start review picks up where you left
off.

| Decision | Meaning | Shortcut |
| --- | --- | --- |
| Pen mark only | Marker ink (circling, dots, arrows); nothing to redact | Alt+1 |
| Text: redact | Writing that must go; `Redact` regions drawn over it | Alt+2 |
| Clear | Nothing written on the slide | Alt+3 |
| Unsure | Needs a second look | Alt+4 |

Alt+Right and Alt+Left move to the next and previous slide in the queue
(wrapping), Alt+N to the next undecided one. On a Mac, Alt is Option.
Shortcuts record a decision without the note field; the panel's buttons
save the note with it.

### Blind review

`review.start` with `"blind": true` hides slide names in the review panel,
the slide details and the menu bar, and queues new slides in a shuffled
order (give `seed` to repeat one). The order is kept when the review
resumes, so stopping and starting does not reshuffle; `"reshuffle": true`
does. Agents and scripts still see names through `project.*` commands and
`state`; blinding is for the person at the screen.

## What is stored

Decisions are slide key-value pairs from the source `review`, so they show
in the project browser, filter like any metadata (`review.decision = text`)
and never mix with pairs a person types (source `user`):

| Key | Value |
| --- | --- |
| `review.decision` | `pen-mark`, `text`, `clear` or `unsure` |
| `review.note` | The note, if one was given |
| `review.by` | Who decided: the user name, `agent` or `script` |
| `review.at` | When, RFC 3339 |
| `review.order` | The slide's place in the queue, `000001` on |

`Redact` and `Candidate` regions are ordinary annotations, saved with the
slide.

## Candidate regions

The PHI check adds a `Candidate` box wherever it finds writing or marker
ink on the slide itself; checking again replaces its own boxes and leaves
the ones a reviewer reclassified.

A detector run outside Patina (for text or ink on the label, macro or slide)
can hand its findings to the reviewer. Write one GeoJSON file per slide,
named after the slide (for a slide `Slide 12.ome.tiff`: `Slide 12.ome.tiff.geojson`,
`Slide 12.ome.geojson` or `Slide 12.geojson`), into one folder, then run
`review.import-candidates` with that folder. Features are added to each
queue slide's annotations (the open slide's go straight onto the screen);
those without a class get `Candidate`, drawn in the review colours unless the
file gives one. Importing again replaces earlier `Candidate` boxes, so a
detector can be re-run; boxes the reviewer reclassified (to `Redact`, say)
stay. Slides with no file are listed in the result.

## Exports

`review.export` with `path` writes one CSV row per queue slide, in queue
order:

```
order,slide_id,slide,uri,decision,note,decided_by,decided_at
1,7,Slide 12.svs,/data/slides/Slide 12.svs,text,label in corner,alex,2026-12-12T15:04:05Z
```

With `redactions` it also writes a GeoJSON `FeatureCollection` of every
`Redact` annotation on queue slides, each feature naming its slide in
`properties.slide` and `properties.slide_id`. Coordinates are level-0
pixels, as in any Patina or QuPath GeoJSON. The open slide's latest edits
are included even before they are saved.

## Commands

Every button and shortcut runs one of these, so `--automation` scripts and
agents (`patina --mcp`, where `review.start` is the tool `review_start`) can
run a review or read one:

| Command | What it does |
| --- | --- |
| `review.start` | `tag` (default `needs-review`), `blind`, `seed`, `reshuffle`; opens the first undecided slide |
| `review.stop` | Hide the panel; decisions stay |
| `review.status` | Total, decided, remaining, counts per decision, the open slide's position, decision and note |
| `review.decide` | `decision`, optional `note`, `slide` (default the open one) and `advance` (default true) |
| `review.mark-pen`, `review.mark-text`, `review.mark-clear`, `review.mark-unsure` | The four decisions on the open slide, as the shortcuts run them |
| `review.next`, `review.previous`, `review.next-undecided` | Move through the queue |
| `review.export` | `path` for the CSV, optional `redactions` for the GeoJSON |
| `review.import-candidates` | `dir` of `<slide name>.geojson` files |
