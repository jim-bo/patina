# Records of how well each method works

One small file per method, in [`methods/`](methods/). The manual's page
[How well each method works](../docs/evidence.md) is made from them, so a fact is
written once. Why it is done this way is in
[the design](../planning/designs/method-evidence.md).

```sh
python3 evidence/build.py            # write docs/evidence.md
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
