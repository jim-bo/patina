# Guided demos

A guided demo walks you through a workflow in the real app, on public
slides that come with Patina. A card over the window says what is going on
and what to do, a yellow ring shows where, and once you have done it the
card says what you should now see.

![A guided demo: two images of one tissue section are lined up](img/guide-alignment.gif)

## Start one

Any of these leads to the same demos:

- **Home**, under **Learn Patina**
- **Show me how** in the Compare panel
- **Help**, or **Go > Guided demos…**
- Find a command (⌘K), then "guided demos"

A demo opens a project of its own and starts fresh each time. Your own
project is saved and closed first, and your slide library is left alone.
Demos are part of the desktop app; the browser does not have them yet.

| Demo | What it shows |
|---|---|
| Line up an H&E with its multiplex image | A good alignment: how close it is, and how to check it by eye |
| The wrong slide | Patina refuses a slide from another person, then lines up the right one |
| A stretched section | What Align cannot fix, and what Align finely does about it |

## During a demo

- Do the step yourself. However you do it, from a button, a menu or a
  shortcut, the guide notices.
- **Do it for me** does the step while you watch the pointer. **Watch it**,
  in the list of demos, does all of them.
- **Fold away** (⇧⌘G) shrinks the card to one line, to see what is behind
  it.
- **This looks wrong** saves your note, the step, the app's state and a
  picture of the window in `guides/reports` in Patina's settings folder.
  Nothing is sent anywhere.
- If the app does something else than the demo expects, the card says so.

## Write one

**A new workflow comes with guided demos.** At least one shows it going
well, and one shows it going wrong or being refused, since that is what
people need to recognise. A test fails for a template in `workflows/` that
has none.

A demo is one TOML file in `guides/`, listed in
`crates/patina-app/src/guide.rs`:

```toml
workflow = "slide-qc"          # the template it shows, if it has one

[[steps]]
title = "Align them"
say = "What is going on, and why."
do = "Press **Align** and wait a few seconds."
click = ["Align"]
done = { "compare.last_run.state" = "done" }
expect = { "compare.last_run.status" = "verified" }
expect_say = "Patina should call this pair verified."
see = "What should be on screen now."
```

- `click` names the controls in order, as a screen reader would read them.
  `drag` moves a control onto a pane, and `on_slide` zooms or points at a
  place on the slide, given as fractions of its size.
- `done` and `expect` look at the state that the `state` command returns.
  A condition is a value, or `any`, `changed`, `min`, `max` or `count`. A
  step without `done` waits for **Next**.
- `command` does the step for **Do it for me** where the control is in the
  Mac's menu bar, which cannot be ringed.
- Slides go in `guides/slides`. Keep them to a few MB, with a licence that
  allows reposting, and say where they come from in the README there.

`cargo test -p patina-app --test guides` plays every demo with real pointer
input and fails if a control is gone, a step does nothing, or the result is
not what the demo promises. Set `PATINA_GUIDE_SHOTS=dir` for a picture of
each step.

## Record one

```sh
patina --record-guide alignment alignment.gif --size 1280x800
```

plays the demo offscreen and saves an animated GIF, with the waiting cut
out. `gifsicle -O3 --lossy=80 --colors 256` makes it about half the size.
The ones on this page are kept in `docs/img`.

![A demo in which Patina refuses the wrong person's slide](img/guide-alignment-refused.gif)

![A demo in which a stretched section is bent to fit](img/guide-alignment-bent.gif)
