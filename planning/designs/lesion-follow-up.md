# Finding a lesion on the next CT

**Partly built.** Designed and first built 2027-01-01 in the browser; the desktop
app followed 2027-01-02. How it works today:
[the manual](../../docs/follow-up.md).

## Why

Following a lesion over several CTs starts with finding it again. Response
assessment ([#720](https://github.com/jim-bo/patina/issues/720)) needs that step
before it can sum anything, and it is the step where a wrong match spoils every
number after it.

## Decided

- **A place, not an outline.** A carried outline keeps its old size, so a person
  who only confirms it would record "unchanged". The circle has no size. A size
  comes only from an outline a person draws on the new scan.
- **On the finding at once, in dashes, unchecked.** The alternative was to keep it
  aside until someone confirms it. On the finding it survives a closed page, and
  a colleague can check it.
- **Alignment in Rust, no model.** An affine map of the whole body, then a shift of
  the lesion's surroundings. The same 49 lesions were first tried with the elastix
  program: its affine map found all 49, and matching the scans' centres only 38. A
  free-form bend (B-spline) came nearer but found no more lesions.
- **Refuse rather than guess**, when the other scan doesn't reach the place or the
  two don't fit. Different surroundings are only a warning: they happened on good
  pairs.
- **Scans are named by the days between them.** The date itself stays off the
  screen, as everywhere in the viewer.
- **Same-name scans count from the oldest.** An agent playing a radiographer took
  the newest of three CTs, then called the 1st, for the baseline.
- **Sizes on scans in whole millimetres, always.** They were in cm from 10 mm and mm
  below, so one list mixed units. It says what each size is: longest diameter,
  length or width × height.
- **The desktop app talks to the same server.** It shows and changes the
  server's findings and keeps no copy, so both places show one list.
- **A person settles it.** Agents can ask for a place. They have no tool to confirm
  one.

## Left

- Outlining the lesion on the new scan by a model, from a box a person draws.
  A try on the same set was good enough for a first draft of an outline and not
  for a diameter: from a loosely drawn box, half of the diameters were within 20% or
  3 mm of the radiologist's.
- Target lesions, two diameters and their sum over time: #720.
- Two scans side by side that scroll together:
  [#709](https://github.com/jim-bo/patina/issues/709).
- All findings of a scan in one go, as a workflow step.
- CTs in a folder on the Mac: findings are kept by a server project.
- Changing a line or an outline after it is drawn, and an export of the sizes:
  [#713](https://github.com/jim-bo/patina/issues/713).
- Scans read from the Imaging Data Commons without a copy in the archive.
- Lesions that vanished and new ones: no test yet. Flagging new lesions was left
  out on purpose.
