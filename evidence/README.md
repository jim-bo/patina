# Records of how well each method works

One small file per method, in [`methods/`](methods/). The manual's page
[How well each method works](../docs/evidence.md) is made from them, so a fact is
written once. Why it is done this way is in
[the design](../planning/designs/method-evidence.md).

```sh
python3 evidence/build.py            # write docs/evidence.md and the Benchmarks page's file
python3 evidence/build.py --check    # what CI runs
python3 -m unittest evidence/test_build.py
```

It needs Python 3.11 or later and no packages.

## What a record holds

Copy the record of a method like yours. The script stops at a field it doesn't
know, a section that doesn't exist, or a number in a score that its source
doesn't have.

| Field | What to put there |
| --- | --- |
| `name`, `task`, `manual` | What people call it, what it does, and its page in the manual |
| `groups` | The grids it appears in: `cells-he`, `slides-he`, `fluorescence`, `ct`. None for a method that only calculates |
| `origin` | `port` (rewritten from someone's program), `standard`, `own`, or `as is` (their program, run beside Patina) |
| `model` | Its name in the [model catalogue](../crates/patina-analysis/src/catalogue.json). The licence, training data and citation come from there. Without a model, give `licence`, and `paper`, `paper_url` or `source` |
| `[intended]` | What the authors say they made it for, and where they say it. If they name no cancer or tissue, write that |
| `[[port]]` | One comparison with the original program |
| `[[test]]` | One set of images with a known answer |
| `[[fails]]` | One thing it does badly, and where that is shown |

A test says where the answer comes from and whether the method had seen the images:

| Field | Values |
| --- | --- |
| `setting` | One row of the grid, from [`settings.toml`](settings.toml) |
| `answer` | `people` (someone marked or checked it), `lab` (a laboratory test), `made` (we made the images), `original` (only compared with the original program) |
| `fresh` | `yes` only if neither the method nor our settings had seen the images. `no` if they had. `unknown` if it can't be ruled out. `why` gives the reason |
| `few` | `true` for a handful of images, or fewer than 15 patients of the cancer: a try-out, not a measurement |
| `short`, `score` | The result in a few words for the grid, and in full |
| `by` | Who ran it, if it wasn't Patina's developers |

The word in the grid ("Tried", "Tested, fresh") follows from these. Nobody chooses it.

**Report bad results too**, and don't leave out a test because a later one went better.

## The Benchmarks page

[Benchmarks](../docs/benchmarks.md) in the browser version reads
`web-shell/src/benchmarks/results.json`, which the same script makes from:

| Source | What it gives |
| --- | --- |
| [`benchmarks.toml`](benchmarks.toml) | The words, the kinds of image, the tasks and the organs |
| `methods/` | How strong the evidence for a task is: its mark follows from its records |
| [The nuclei benchmark](../e2e/nuclei-benchmark/results/README.md) | Scores by organ and cancer, KongNet's classification by organ, and interobserver agreement |
| [The alignment benchmark](../e2e/registration-benchmark/README.md) | `settings.csv` and `pairs.csv`: a setting shows its result once it has pairs |

- **After new scores**, run the script and commit what it writes. CI fails until you do.
- **A number in `benchmarks.toml`** has to be in one of the pages that its task names as `sources`. That catches a number that
  went out of date, not a wrong sentence about a right number: read what you write.
- **Text in braces**, such as `{found_low}`, is filled in from the scores.
- **The pictures** are in `web-shell/src/benchmarks/img`, only from sets that allow it (CC0, CC BY). Their credits are beside
  them on the page. `pictures.json` has the outlines that Patina drew on them on 31 December 2026, and which nuclei people had marked.
