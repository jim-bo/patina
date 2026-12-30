"""Writes the results from the tables score.py made: README.md (one page), figure.svg and details.md.

    python3 report.py            write it
    python3 report.py --check    fail if one is out of date

No packages. docs/evidence.md takes its numbers from details.md.
"""
import csv
import sys
from pathlib import Path

HERE = Path(__file__).parent / "results"
METHODS = {
    "cellpose-sam": "Cellpose-SAM",
    "stardist-he": "StarDist",
    "kongnet-he": "KongNet",
    "nuclei-threshold": "Nuclei by threshold",
}
RUNS = {
    "original": "Original program",
    "original-6": "Original, with \"all nuclei\"",
    "patina-same": "Patina, same settings",
    "patina-shipped": "Patina as shipped",
}
SETS = {
    "puma": "PUMA (melanoma)",
    "nucls": "NuCLS (breast cancer)",
    "ocelot": "OCELOT (six cancers)",
    "pannuke": "PanNuke fold 3 (19 tissues)",
    "nuinsseg": "NuInsSeg (23 organs)",
    "cellbindb": "CellBinDB (lung, ovary, pancreas)",
    "tcga": "TCGA fields (29 cancers, no labels)",
}
# Sets a method's authors trained it on, or that may have been used to choose
# Patina's settings, or whose patients may be in the training images.
SEEN = {
    ("cellpose-sam", "pannuke"), ("cellpose-sam", "nuinsseg"), ("cellpose-sam", "nucls"), ("cellpose-sam", "ocelot"), ("stardist-he", "puma"),
    ("kongnet-he", "pannuke"), ("kongnet-he", "nucls"), ("kongnet-he", "ocelot"),
}


def read(name):
    with open(HERE / f"{name}.csv", newline="") as f:
        return list(csv.DictReader(f))


def table(head, rows):
    return "\n".join("| " + " | ".join(r) + " |" for r in [head, ["---"] * len(head), *rows])


def score(r):
    return f"{float(r['f1']):.2f} ({float(r['f1_low']):.2f} to {float(r['f1_high']):.2f})"


def share(value):
    return "under 1%" if 0 < float(value) < 0.01 else f"{float(value):.0%}"


def load():
    scores = {(r["method"], r["run"], r["set"], r["part"], r["rule"]): r for r in read("scores")}
    agree = {(r["method"], r["set"], r["edge"]): r for r in read("agreement") if not r["part"]}
    speed = {(r["method"], r["run"], r["set"]): float(r["median_seconds"]) for r in read("speed")}
    # KongNet's shipped settings are the authors', so it has one run.
    for table_ in (scores, speed):
        for k in [k for k in table_ if k[:2] == ("kongnet-he", "patina-same")]:
            table_[(k[0], "patina-shipped", *k[2:])] = table_[k]
    return scores, agree, speed


# The sets that can carry a claim: many patients or images of one cancer, a
# stated pixel size, and not what the methods were trained on.
MAIN = [
    ("puma", "", "Melanoma"),
    ("nucls", "", "Breast"),
    ("ocelot", "kidney", "Kidney"),
    ("ocelot", "endometrium", "Endometrium"),
    ("ocelot", "stomach", "Stomach"),
    ("ocelot", "bladder", "Bladder"),
    ("ocelot", "head-and-neck", "Head and neck"),
    ("ocelot", "prostate", "Prostate"),
]
COLOURS = {"cellpose-sam": "#257de0", "stardist-he": "#f47230", "kongnet-he": "#00b894"}


def size(name, part):
    """How many images and patients. PUMA doesn't say which patient an image is from."""
    with open(HERE.parent / "lists" / f"{name}.csv", newline="") as f:
        rows = [r for r in csv.DictReader(f) if part in ("", r["part"])]
    return len(rows), len({r["group"] for r in rows}) if name != "puma" else None


def figure():
    """Patina and the original on each cancer in MAIN, one line for each method."""
    scores, _, _ = load()
    each = 78
    out, bottom = [], 118 + each * len(MAIN)

    def x(v):
        return round(225 + (float(v) - 0.5) * 1000, 1)

    def text(at, y, words, px=16, ink="#666666", weight=400, anchor="start"):
        out.append(f'<text x="{at}" y="{y}" font-size="{px}" fill="{ink}" font-weight="{weight}" '
                   f'text-anchor="{anchor}">{words}</text>')

    def dot(at, y, colour):
        out.append(f'<circle cx="{at}" cy="{y}" r="6" fill="{colour}"/>')

    def ring(at, y, colour):
        out.append(f'<circle cx="{at}" cy="{y}" r="10" fill="#ffffff" stroke="{colour}" stroke-width="2"/>')

    at = 34
    for m, colour in COLOURS.items():
        dot(at, 34, colour)
        text(at + 14, 40, METHODS[m], ink="#191919")
        at += len(METHODS[m]) * 9 + 42
    dot(at, 34, "#666666")
    text(at + 14, 40, "Patina")
    ring(at + 96, 34, "#666666")
    text(at + 114, 40, "Original program")
    for v in range(5, 11):
        out.append(f'<line x1="{x(v / 10)}" x2="{x(v / 10)}" y1="72" y2="{bottom - 28}" stroke="#e6e6e6"/>')
        text(x(v / 10), bottom - 4, f"{v / 10:.1f}", 15, anchor="middle")
    text(x(0.75), bottom + 24, "Nuclei found correctly (F1, 1 = perfect)", anchor="middle")
    for i, (name, part, title) in enumerate(MAIN):
        y = 90 + each * i
        images, people = size(name, part)
        if i:
            out.append(f'<line x1="24" x2="725" y1="{y - 17}" y2="{y - 17}" stroke="#e6e6e6"/>')
        text(24, y + 17, title, 18, "#191919", 650)
        text(24, y + 37, f"{images} images" + (f", {people} patients" if people else ""), 13)
        for j, (m, colour) in enumerate(COLOURS.items()):
            ours, theirs = (x(scores[(m, run, name, part, "centre")]["f1"]) for run in ("patina-shipped", "original"))
            line = y + 3 + 21 * j
            out.append(f'<line x1="{ours}" x2="{theirs}" y1="{line}" y2="{line}" stroke="{colour}" stroke-width="3"/>')
            ring(theirs, line, colour)
            dot(ours, line, colour)
    height = bottom + 40
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="750" height="{height}" viewBox="0 0 750 {height}" '
            'font-family="Inter, Helvetica, Arial, sans-serif">\n'
            f'<rect width="750" height="{height}" fill="#ffffff"/>\n' + "\n".join(out) + "\n</svg>\n")


def front():
    """The one page to read."""
    scores, _, speed = load()

    def f1(m, run, name, part):
        return float(scores[(m, run, name, part, "centre")]["f1"])

    rows, gaps = [], []
    for name, part, title in MAIN:
        pairs = [(f1(m, "patina-shipped", name, part), f1(m, "original", name, part)) for m in COLOURS]
        gaps += [round(theirs, 2) - round(ours, 2) for ours, theirs in pairs]  # as the table shows them
        rows.append([title, *(f"{ours:.2f} ({theirs:.2f})" for ours, theirs in pairs)])
    sizes = [size(name, part) for name, part, _ in MAIN]
    images = sum(n for n, _ in sizes)
    other = [f1(m, "patina-shipped", n, p) for n, p, _ in MAIN if n != "puma" for m in COLOURS]
    skin = [f1(m, "patina-shipped", "puma", "") for m in COLOURS]
    low = [f1("nuclei-threshold", "patina-shipped", n, p) for n, p, _ in MAIN]
    worst = max(gaps)
    times = ", ".join(f"{METHODS[m]} {speed[(m, 'patina-shipped', 'puma')]:.0f}" for m in COLOURS)
    return f"""# Finding nuclei on H&E: Patina against the original programs

<!-- Made by report.py from the tables in this folder. Change that, not this page. -->

**On eight cancers, Patina finds nuclei about as well as the programs its methods come from.**

![Eight cancers, three methods each. Patina's score is at most {worst:.2f} below the original program's.](figure.svg)

*{images} H&E images, scored against nuclei that people marked. Dots are Patina as you get it, rings are the
authors' own programs. Where a dot is left of its ring, the gap is {worst:.2f} at most. StarDist often scores higher in Patina
because Patina starts with other settings.*

{table(["Cancer", *(METHODS[m] for m in COLOURS)], rows)}

F1 for Patina, with the original program in brackets. 1 is perfect.

**What we can't say**

- **Which method is best.** The three are close, StarDist's settings were chosen on 10 of the melanoma images, and
  Cellpose-SAM and KongNet may have learned from some of the patients of the other seven cancers.
- **That melanoma is easier.** Scores are {min(skin):.2f} to {max(skin):.2f} there and {min(other):.2f} to {max(other):.2f} on the others, but other people marked those images, and
  some nuclei you can see have no mark. A method that finds one is counted as wrong.
- **How far to trust a count.** Check some fields of your own slides by hand.

No pathologist has checked these results.

**Don't use Nuclei by threshold on H&E.** It scored {min(low):.2f} to {max(low):.2f}.

**How long it takes.** Seconds for 0.05 mm² on four processor cores: {times}.

**How it was done.** A nucleus counts as found when its centre is within 3 µm of a marked one. F1 joins the share
of marked nuclei that were found and the share of found nuclei that were marked. The images are
[PUMA](https://zenodo.org/records/15050523) (melanoma), [NuCLS](https://sites.google.com/view/nucls/single-rater) (breast) and
[OCELOT](https://zenodo.org/records/8417503) (the other six, by Lunit), chosen by a fixed rule before any was scored.
[Settings, image lists and how to run it again](../README.md), and [all the scores](details.md), also on sets we don't lean on.
"""


def details():
    scores, agree, speed = load()

    def scored(rule, sets):
        rows = []
        for m, name in METHODS.items():
            for run, title in RUNS.items():
                found = [scores.get((m, run, s, "", rule)) for s in sets]
                if any(found) and not (m == "kongnet-he" and run == "patina-same"):
                    rows.append([name, title, *(
                        score(r) + ("\\*" if (m, s) in SEEN else "") if r else "" for r, s in zip(found, sets))])
        return table(["Method", "Run", *(SETS[s] for s in sets)], rows)

    def shares(run):
        rows = []
        for m, name in METHODS.items():
            if any(k[:2] == (m, run) for k in scores):
                rows.append([name] + [
                    f"{share(r['share_found'])} found, {share(r['share_right'])} right"
                    for s in list(SETS)[:-1]
                    for r in [scores[(m, run, s, "", "centre")]]])
        return table(["Method", *(SETS[s] for s in list(SETS)[:-1])], rows)

    def parts(run, name, rule):
        found = {}
        for (m, r, s, part, u), row in scores.items():
            if (r, s, u) == (run, name, rule) and part:
                found.setdefault(part, {})[m] = row
        return table(["Part", "Images", "Labelled nuclei", *METHODS.values()], [
            [p, d["stardist-he"]["images"], d["stardist-he"]["labelled"], *(score(d[m]) if m in d else "" for m in METHODS)]
            for p, d in sorted(found.items())])

    def counts(run):
        rows = []
        for s, part, title in [(s, "", SETS[s]) for s in list(SETS)[:5]] + [
                ("cellbindb", p, f"CellBinDB, {n}") for p, n in (("Lung", "lung"), ("Ovarian", "ovary"), ("Pancreas", "pancreas"))]:
            rows.append([title, *(f"{float(scores[(m, run, s, part, "centre")]['count_ratio']) * 100:.0f}" for m in METHODS)])
        return table(["Images", *METHODS.values()], rows)

    names = [m for m in METHODS if any(k[0] == m for k in agree)]
    pairs = [[SETS[s], *(f"{float(agree[(m, s, 'with')]['f1']):.3f}, {float(agree[(m, s, 'without')]['f1']):.3f}"
                         for m in names)] for s in SETS]
    times = [[METHODS[m], *(f"{speed[(m, r, 'puma')]:.1f}" if (m, r, "puma") in speed else ""
                            for r in ("original", "patina-same", "patina-shipped"))] for m in METHODS]
    return f"""# All the scores: nuclei on H&E

<!-- Made by report.py from the tables in this folder. Change that, not this page. -->

[The results in short](README.md) are what we stand behind. This page has everything we measured.

Run on 30 December 2026 by an AI agent working on Patina, on GitHub's machines without a graphics card.
No pathologist has checked it. [The benchmark](../README.md) says what the images, runs and rules are.

**F1** joins two shares in one number: how many labelled nuclei were found, and how many outlines were a
labelled nucleus. 1 is perfect. The brackets hold the
95% range: how far the score would move with other patients, or other images, of the same kind.

**\\*** The method had seen these images or may have: it was trained on them, a setting was
chosen on some, or the same patients may be in its training images. **Don't use a starred score to say that one method is better than another.**

## Centres within 3 µm

{scored("centre", ["puma", "nucls", "ocelot", "pannuke", "nuinsseg", "cellbindb"])}

CellBinDB's 99 images seem to come from three slides, one for each tissue, so its narrow ranges say little about other slides.
NuInsSeg states no pixel size, and its nuclei look larger than 0.25 µm per pixel would make them, so all methods may do
better there than this says.

The authors of KongNet report F1 0.84 for finding nuclei by their centres, over all folds of PanNuke. The fold here gives 0.83. What the authors of the other two report on H&E is not in this comparison yet.

## Outlines that overlap by at least half

A stricter rule. NuCLS has boxes for many nuclei and OCELOT only points, so it can't be used there.

{scored("outline", ["puma", "pannuke", "nuinsseg", "cellbindb"])}

## Found and right, for Patina as shipped

"Found" is the share of labelled nuclei that got an outline, and "right" the share of outlines that were a
labelled nucleus, by centre.

{shares("patina-shipped")}

## How far a count is off, for Patina as shipped

Outlines for every 100 labelled nuclei. 100 is the right number, though some of the outlines may be wrong ones. F1 doesn't show
this. A method can count too many in one tissue and too few in another, so **don't compare counts
between tissues, or use them as true numbers, without counting some fields of your own slides by hand.**

{counts("patina-shipped")}

We don't know that people marked every nucleus. In NuCLS all three networks are above 100, which can also mean missing labels. In OCELOT, too, some nuclei have no mark.

## Does Patina give what the original gives?

F1 of Patina against the original at the same settings: over all nuclei, then without those within 8 µm of the
image's edge.

{table(["Images", *(METHODS[m] for m in names)], pairs)}

- **Cellpose-SAM: yes.** Scores against people's labels are the same.
- **StarDist: yes, except at the edge of an image.** Patina mirrors the image there and then drops the nuclei whose
  centre falls on the edge, and StarDist doesn't mirror. Such nuclei are few on a slide and many on a small image,
  where Patina's F1 at the original's settings is up to 3 percentage points lower.
- **KongNet: yes where an image is one piece for the network** (PanNuke, CellBinDB). Larger images are cut into pieces, and the
  network's answer depends on where the cuts are, in the authors' program too. Scores against people's labels
  are close all the same, except on NuInsSeg, where Patina's outlines score higher.

The edge of the image was [issue 996](https://github.com/jim-bo/patina/issues/996), fixed in December 2026. These tables
are from before that; the scores since are in the [manual](../../../docs/analysis.md#does-it-match-stardist-in-python).

## Seconds for one PUMA image, about 0.05 mm²

{table(["Method", "Original program", "Patina, same settings", "Patina as shipped"], times)}

The middle value, on four processor cores. Machines differ, so read it as "about".

## PUMA by part, Patina as shipped

{parts("patina-shipped", "puma", "centre")}

## OCELOT by cancer, Patina as shipped

{parts("patina-shipped", "ocelot", "centre")}

The original programs on the same images:

{parts("original", "ocelot", "centre")}

## CellBinDB by tissue, Patina as shipped

{parts("patina-shipped", "cellbindb", "centre")}

The original programs on the same images:

{parts("original", "cellbindb", "centre")}

## PanNuke by tissue, Patina as shipped

20 images each, so the ranges are wide. Cellpose-SAM learned from these images, and KongNet perhaps from the same patients.

{parts("patina-shipped", "pannuke", "centre")}

## The tables

`scores.csv`, `agreement.csv` and `speed.csv` have every number, also by organ and by TCGA study, and
`images.csv` the counts of each image. [The scorer](../score.py) made them in
[this run](https://github.com/jim-bo/patina/actions/runs/52699947949), and [this one](https://github.com/jim-bo/patina/actions/runs/52744637991) for OCELOT.
"""


if __name__ == "__main__":
    for name, made in (("README.md", front()), ("figure.svg", figure()), ("details.md", details())):
        file = HERE / name
        if sys.argv[1:] == ["--check"]:
            if not file.is_file() or file.read_text(encoding="utf-8") != made:
                sys.exit(f"results/{name} is out of date. Run: python3 report.py")
        else:
            file.write_text(made, encoding="utf-8")
    print("the results match the tables")
