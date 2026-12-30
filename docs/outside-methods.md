# Outside methods

An outside method is a program of your own, in Python or anything else, that Patina runs on a slide. It stays outside Patina: it has its own folder, its own packages and its own licence. **Only the desktop app runs them.** They are off until you switch them on.

## Run one

1. Open a slide that is in a project, is a file on your computer, and is public or signed off as de-identified ([which slides](#what-may-run-and-on-which-slides)). For a slide of the Data catalog, [keep a local copy](reference/catalog.md#keep-a-local-copy) first.
2. Choose **Analyze > Run method…** and tick **Allow outside methods in this Patina**. This is needed once.
3. Choose **Add method folder…** and pick the method's folder, or a folder that holds several.
4. Read the command it will run, and choose **Allow this method** if you trust who wrote it.
5. Fill in the form and choose **Run**. You can go on working, and cancel at the bottom of the window. The first run can take minutes, because the method may install its packages.

What it found appears under **Predictions**, on the left, marked **Unreviewed model output**, and is kept with the slide. Each layer repeats what the method says it can't tell you. **Numbers and settings** lists the numbers it gave and what it was run with, and a layer's name says which settings were changed. One Undo takes the whole run back; **Remove** takes away one layer or the whole run. If you open another slide meanwhile, the results still go to the slide the run was started on.

Numbers from a method that makes no layer are only shown in the window.

## Run one on many slides

In a project with several slides, the form asks what to run on: the open slide, the slides you selected in the project, or all of them. No slide has to be open. A method that works on an outlined area runs on one slide at a time.

- **Slides that can't be used are listed before you start**, with the reason: [the same rules](#what-may-run-and-on-which-slides) hold for each slide as for one, and are checked again just before the slide's turn.
- **One slide runs after another.** What a slide got is saved as soon as it is there. You can go on working, open other slides and close the window. If you close Patina, the run ends.
- **One slide that fails doesn't stop the others.** Its error is listed at the end. If the first three all fail with the same error, the run ends, because then the method is broken and not the slides.
- **Stop** keeps the slides that are done. Run it again to go on: a slide that has results from the same method, files, settings, pixel size and outlines is not run again, but its numbers count.
- One Undo takes the whole run back. A layer that someone changed since then stays.

**The numbers** of all slides are in the window at the end, a row for each slide, and stay in two places:

- **Project > Results**, a column for each number. **Copy table** copies it for a spreadsheet.
- [Beside the patient data](reference/clinical.md), for slides with a case, in a table of their own for each version of the method and its settings. There you can chart them, compare groups and save them as a CSV file. They are marked as not checked by a person.

What a number is out of ("3690 patches of tissue") and the area that was looked at have columns of their own. **A list of numbers makes it easy to forget what they can't tell**, so read what the method says of its limits before you compare slides.

## With an AI agent

**AI agents** can list the methods, run one that a person has allowed, on one slide or many, and read the results (`method.list`, `method.run`, `method.status`, `method.cancel`). No command switches outside methods on, adds a folder or allows a method. This binds what agents do through Patina: an agent that you let run commands on your computer can run the method by itself.

## Two to try

| Method | What it does |
| --- | --- |
| [`methods/dark-tiles`](https://github.com/jim-bo/patina/tree/main/methods/dark-tiles) | How dark each tile is. Small, to copy |
| [`methods/lymph-node-metastasis`](https://github.com/jim-bo/patina/tree/main/methods/lymph-node-metastasis) | How much each patch of an H&E lymph node section looks like breast cancer metastasis. [How well it does](#how-well-the-lymph-node-method-does) |

Both need [`uv`](https://docs.astral.sh/uv/), which installs the rest.

## What may run, and on which slides

A method runs as you, with your rights. **Patina can't stop it from reading your other files or using the network.** So:

- Outside methods are **off** until a person switches them on, separately for each Patina setup. Leave them off in a setup you use for patient data.
- A person has to allow each method. When its `method.toml` changes, or a file its command names, they have to allow it again. A change in a module that such a file imports is not noticed.
- A method only gets slides from a public dataset and slides signed off as de-identified. A slide that nobody has checked is refused, and so is one where the [PHI check](phi.md) found nothing but nobody signed.
- It is not told the slide's name, the case or anything else about the patient. It does see the file's path.
- Environment variables, which often hold passwords and tokens, are kept back, except the usual ones for paths, language, proxies and graphics cards, and those the method names in `env`.

It reads the slide's file, so the slide has to be on your computer.

## The folder

A method is a folder with a `method.toml`:

```toml
schema = 1
id = "lab.mitosis-finder"            # small letters, digits, - _ and .
name = "Mitosis finder"
version = "0.4.1"
licence = "Apache-2.0"
description = "Finds candidate mitotic figures on H&E slides."
limits = "It can't give a mitotic count: nobody has checked the candidates."   # shown with every result
modalities = ["brightfield"]         # brightfield, multiplex, xenium, ct, mri, pet
scope = "slide"                      # slide, or roi for an outlined area

[runtime]
kind = "command"
argv = ["uv", "run", "--script", "run.py"]   # runs in this folder
gpu = "optional"                     # none, optional, required: shown, not checked
env = ["HF_TOKEN"]                   # variables to pass on, if it needs any

[inputs]
slide = "file_ro"                    # the path of the slide's file
annotations = ["Tumor"]              # classes of outlines it wants, if any

[outputs]                            # what it promises to write
scored_points = true
prediction_map = true
summary_table = true

[params_schema]                      # JSON Schema; becomes the form
type = "object"
[params_schema.properties.threshold]
type = "number"                      # number, integer, string, boolean
default = 0.5
minimum = 0.0
maximum = 1.0
description = "Lowest score to return."

[resources]
max_wall_minutes = 30                # stopped after this; no limit without it
```

A setting Patina doesn't know or can't do yet is an error, not ignored. Containers, tiles instead of files, cells, regions and masks come later.

## The job

Patina starts the command with `PATINA_JOB_DIR` set to a new folder that only you can read. It is removed when the run ends.

`request.json` in it says what to do:

| Key | What it holds |
| --- | --- |
| `slide` | `path`, `width` and `height` in full-size pixels, `um_per_px` (or null), `channels`, `modality` |
| `params` | The parameters, checked, with the defaults filled in |
| `roi` | The outlined area as `[x, y]` points in full-size pixels, or null |
| `annotations` | The path of a GeoJSON file with the outlines asked for, or null |
| `inputs` | `um_per_px`, `tile_px` and `overlap_px` from `method.toml` |
| `out` | The folder to write the results to |

**Progress** is one line of JSON on standard output, as often as you like:

```json
{"done": 12, "total": 40, "message": "Scoring tiles"}
```

**Cancel** sends the command, and everything it started, a request to stop (`SIGTERM`), and ends them after five seconds.

**An error** is a line such as `{"error": "No tissue found"}` and an exit code other than 0. Without that line, people see the end of what the method printed.

## The results

Positions are in **full-size pixels**. One outside the slide is refused.

| File in `out` | What it holds |
| --- | --- |
| `prediction_map.json` | `channels` (names), `tiles` as `[x, y, width, height]`, and `values`: for each tile, one number per channel |
| `scored_points.json` | `points`, each with `x`, `y` and `score`, and if you like `class` and `radius` |
| `summary.json` | `values`, each with `name` and `value`, and if you like `unit`, `denominator` and `area_mm2` |
| `provenance.json` | Optional: whatever the method wants to say of its weights, versions and device |

Write a missing value as `null`. Python's `NaN` is not JSON.

Patina marks every result as unreviewed model output, with the method, its version, the parameters and a fingerprint of the files. A method can't change that. Running it again on a slide with the same files, parameters and area replaces its layer; anything else gives a new one beside it.

At most 1,000 numbers, and 64 kB in `provenance.json`.

## How well the lymph node method does

It uses [TIAToolbox's ResNet-18 trained on PatchCamelyon](https://huggingface.co/1aurent/resnet18.tiatoolbox-pcam) (CC0). We ran it on two slides of the CAMELYON16 test set, at its default settings, and compared it with the published outlines. Two slides show that it runs and roughly what it does. They don't measure how good it is.

| Slide | Published diagnosis | Patches of tissue | Scored 0.9 or more |
| --- | --- | --- | --- |
| `test_065` | Micrometastasis | 3,690 | 48: 7 of the 11 whose centre is in an outlined metastasis, and 41 others |
| `test_062` | No metastasis | 5,049 | 39 |

- **It can't tell whether a slide has a metastasis.** The slide without one has 39 high scores, all of them wrong.
- **It can say where to look first.** On `test_065`, a patch inside an outline scored higher than one outside it in 98.6% of pairs. Still, only one of its 19 points was in an outline: the second.
- **Its counts move with very little.** The table is for slide files added from a folder. Add `test_065` from the Data catalog instead, with or without a local copy, and Patina takes a pixel size 0.002% smaller, as the catalog's stream states it. That moves the patches by a pixel or two, and gives 44 high scores in place of 48. Don't read anything into a difference of a few patches.
- It took 15 to 18 seconds a slide on four processor cores, with the packages already installed.

## Checking it

```sh
cargo test -p patina-methods
```

The example on a real slide needs `uv`, and the network the first time:

```sh
PATINA_METHOD_SLIDE="$PWD/guides/slides/demo-slide-1.svs" \
PATINA_METHOD_WIDTH=9461 PATINA_METHOD_HEIGHT=5232 \
  cargo test -p patina-methods -- --ignored --nocapture
```
