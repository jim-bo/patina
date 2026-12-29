# Outside methods

**In progress. You can't start one from the app yet.** The part that reads a method's file, runs it and checks its results is built (`crates/patina-methods`). The menu, the form and the layers on the slide come next.

An outside method is a program of your own, in Python or anything else, that Patina runs on a slide. It stays outside Patina: it has its own folder, its own packages and its own licence. [`methods/dark-tiles`](https://github.com/jim-bo/patina/tree/main/methods/dark-tiles) is a small one to copy.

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

Patina marks every result as unreviewed model output, with the method, its version, the parameters and a fingerprint of the files. A method can't change that. Running it again with the same files, parameters and area gives the same layer; anything else gives a new one beside it.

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
