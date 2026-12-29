# Quality checks for multiplex slides

A multiplex immunofluorescence slide can be spoiled in one marker and fine in the rest. This check cuts the tissue into areas of 333 µm and flags those that can't be trusted. Then it says, marker by marker, how much of the tissue is left. **It is a starting point, not a certified method**: each lab picks its settings, tests them on its own slides and signs its own version.

There are two [workflows](workflows.md):

| Template | What it is for | Where |
| --- | --- | --- |
| `mxif-qc-check` | Your lab's own test: people judge a sample of areas, a report says what was caught and missed, and a person signs the version | A project on a server |
| `mxif-qc` | Everyday use: the same checks on each new slide, then a person accepts it, asks for it to be repeated or excludes it | A project on a server, or in the Mac app's library |

To see it first, start the [guided demo](guided-demos.md) **Multiplex slide QC: accept or repeat** in the Mac app: two public cut-outs, one with a fibre on it.

## What it needs

- A fluorescence slide with a nuclear stain and at least one marker, in pixels of 0.75 µm or less, whose file states the pixel size. OME-TIFF, OME-Zarr, DICOM and the QPTIFF files of Akoya's scanners have been read this way or are read by the same code; only QPTIFF was tried on whole slides.
- **An autofluorescence channel**, for three of the eight faults. Without one, folds, lost tissue and a weak stain are not looked for, and the slide's QC says so.

A whole slide of eight channels took under a minute on a computer with 4 processor cores.

## What it looks for

| Fault | An area is flagged for |
| --- | --- |
| Out of focus | Less fine detail than elsewhere in the area or on the slide |
| Fold | Nuclear stain and autofluorescence both brighter than around them |
| Debris | A place bright in every channel at once |
| Glow | Nuclear stain very bright over tens of µm, wider than a nucleus |
| Antibody specks | Many small bright spots in one marker and no other |
| Dim patch | All channels but one darker than around it, away from the tissue's edge |
| Lost tissue | Autofluorescence down to the level of empty glass |
| Weak stain | One marker's background gone while autofluorescence stays |

Specks and a weak stain spoil an area for that marker only. The others spoil it for all.

## Test it on your own slides

1. On the project's page on the server, choose **Test the settings on our slides…**. Say what the slides will be used for and who judges. Pick the faults and markers that matter and how strict to be. **Decide now what the check must reach**, before anyone has seen a result.
2. Press **Check slides**. Patina picks up to 40 areas on each slide, half of them flagged if there are enough, and asks for as many as you set.
3. Each person opens the slides from **Work**, on a computer or a phone, and says of each area: can be used, not for some markers, leave it out, or can't tell. The panel shows one channel at a time and makes it dimmer or brighter, since a blurred stain can't be seen while it fills the range. They are not told what was flagged: outlines and other checks of the slide are hidden. Saving a slide is final, because Patina then shows what it had flagged.
4. The report on the project's page says what share of the bad areas was caught and what share of the good ones was flagged by mistake. Both are worked out for all the tissue on the slides, not only for the areas that were judged. The range beside each comes from resampling the slides. The report also says what the first share would fall to if one more missed area had been bad: with few bad areas, one answer can move it by a third. Download the answers to see each area, what people said and what was flagged.
5. When every slide is judged, there are 5 slides or more, and your limits are met, **Sign this version…** keeps the settings, the version of the rules, the report, the use and your name together.

**Check slides…** then sets up the everyday QC from the signed version, and each run says **Checked by your lab**. Change a setting, or update Patina to other rules, and it says **Changed since your lab's check** until someone tests and signs again.

Choose slides like the ones you will meet, and make sure that some have faults. If nobody leaves an area out, there is no telling what the checks catch, and the version can't be signed.

**What signing means.** A person of your lab says that this version is good enough for the use they wrote down. Patina checks that the limits set beforehand were met, and nothing more. For a clinical test your lab's own rules and regulator say what else is needed, such as how many slides, how many readers and how the record is kept.

## Settings

| Setting | First value | What it does |
| --- | --- | --- |
| `faults` | All eight | The faults that matter. `fold: strict` sets one apart from the rest |
| `strictness` | `standard` | `lenient`, `standard` or `strict`: flags about 2, 5 or 10% of ordinary areas |
| `markers` | All | The markers that matter, by channel name |
| `nuclear`, `autofluorescence` | By name | The channel, if Patina doesn't recognise its name |
| `max_flagged`, `min_usable`, `min_tissue_mm2` (everyday QC) | 20%, 80%, 1 mm² | A slide outside these goes to the top of the list |
| `areas_per_slide`, `min_slides`, `min_caught`, `max_false_alarms` (your test) | 20, 10, 80%, 10% | What your test must reach |

## Agents and many slides

One run covers every slide of a project or the cases you choose. An agent can set up and run either workflow over MCP (`create_workflow` with `checked_by`, `run_workflow_steps`, `workflow_status`), and `slide_qc` or `qc.check` checks slides without one. Judging, deciding and signing are left to people. On a server, `POST /api/v1/projects/{p}/workflows/{w}/lock` signs a version.

## How well it works

The first settings were chosen on five [public whole slides](https://zenodo.org/records/12699335) and scored on five others, with faults drawn on ordinary tissue. **No specialist has judged them.** Of 200 ordinary areas and 40 with each fault:

| | Lenient | Standard | Strict |
| --- | --- | --- | --- |
| **Ordinary areas flagged** (less is better) | 2 of 200 | 11 of 200 | 15 of 200 |
| Out of focus in part of the area | 22 | 22 | 23 |
| Fibre | 39 | 40 | 40 |
| Glowing debris | 24 | 29 | 31 |
| Tissue lost | 10 | 31 | 37 |
| Fold | 0 | 3 | 5 |
| Dim patch | 1 | 1 | 3 |
| Specks in one marker | 0 | 3 | 3 |
| One stain fails | 0 | 1 | 1 |

An area that is out of focus all over is compared with the rest of its slide. That found all 200 of the areas it was tried on, at each strictness, and flagged none of 200 ordinary ones. That blur was 1.5 to 4 µm wide (the sigma of a Gaussian), so a slighter one can be missed.

Tissue further out of focus loses the fine texture by which tissue is found, so its coarse pattern counts too. With a fifth of the tissue on ten slides blurred by 6 µm, 85 to 99% of it is still found (5 to 67% without this). Areas blurred by 4 to 10 µm were nearly all flagged, 599 of 600, and none of 400 ordinary ones.

**So look for these yourself:**

- **Folds, dim patches, antibody specks and a failed stain are mostly missed.**
- **Tissue extremely out of focus can still be taken for empty glass**, and is then not checked. With a blur of 10 µm, 6 to 50% of the tissue was left out; with 15 µm, 16 to 76%. Compare the outline with the tissue you see.
- **A fault over the whole slide is never found**, because each area is compared with its own slide. A marker that failed everywhere looks even, and so does a slide that is out of focus throughout.
- **A dim patch or a weak stain much wider than an area is found at its edge at best**, for the same reason.
- Areas with less than half tissue are not looked at, so the rim of the tissue and small biopsies can be left out.
- All ten slides came from one project and one kind of scanner.

The [benchmark](https://github.com/jim-bo/patina/blob/main/e2e/mxif-qc-benchmark/README.md) has the numbers, a comparison with QUALIFAI (a published method that found more of the blur and debris, not yet in Patina) and how to repeat both.
