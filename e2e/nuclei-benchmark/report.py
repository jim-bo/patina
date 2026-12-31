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
    "pancan": "Pan-Cancer-Nuclei-Seg (14 TCGA studies)",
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
    ("cellpose-sam", "pancan"), ("kongnet-he", "pancan"),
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


def people(r):
    """How many people a line of by-cancer.csv is about."""
    return f"{r['patients']} patients" if r["patients"] else f"{r['cases']} cases"


def load():
    scores = {(r["method"], r["run"], r["set"], r["part"], r["rule"]): r for r in read("scores")}
    agree = {(r["method"], r["set"], r["edge"]): r for r in read("agreement") if not r["part"]}
    speed = {(r["method"], r["run"], r["set"]): float(r["median_seconds"]) for r in read("speed")}
    cancers = {(r["method"], r["run"], r["set"], r["organ"], r["cancer"]): r for r in read("by-cancer")}
    # KongNet's shipped settings are the authors', so it has one run.
    for table_ in (scores, speed, cancers):
        for k in [k for k in table_ if k[:2] == ("kongnet-he", "patina-same")]:
            table_[(k[0], "patina-shipped", *k[2:])] = table_[k]
    return scores, agree, speed, cancers


# The cancers that get a score on the front page: at least 15 patients of one cancer in
# one set (by_cancer.py), which the methods weren't trained on. The figure has those of
# Pan-Cancer-Nuclei-Seg, because the same people marked them all.
MAIN = [
    ("pancan", "pancreas", "adenocarcinoma", "Pancreas"),
    ("pancan", "prostate", "adenocarcinoma", "Prostate"),
    ("pancan", "lung", "adenocarcinoma", "Lung, adenocarcinoma"),
    ("pancan", "lung", "squamous cell carcinoma", "Lung, squamous cell"),
    ("pancan", "breast", "carcinoma", "Breast"),
    ("pancan", "cervix", "squamous cell carcinoma", "Cervix, squamous cell"),
    ("pancan", "endometrium", "endometrioid carcinoma", "Endometrium, endometrioid"),
    ("pancan", "endometrium", "serous carcinoma", "Endometrium, serous"),
    ("pancan", "bladder", "urothelial carcinoma", "Bladder"),
    ("pancan", "brain", "glioblastoma", "Brain, glioblastoma"),
    ("pancan", "stomach", "adenocarcinoma", "Stomach"),
    ("pancan", "colon", "adenocarcinoma", "Colon"),
    ("pancan", "rectum", "adenocarcinoma", "Rectum"),
    ("pancan", "skin", "melanoma", "Skin, melanoma"),
    ("pancan", "eye", "melanoma", "Eye, melanoma"),
]
OTHERS = [
    ("ocelot", "kidney", "clear cell carcinoma", "Kidney, clear cell"),
    ("ocelot", "kidney", "chromophobe carcinoma", "Kidney, chromophobe"),
    ("ocelot", "head and neck", "squamous cell carcinoma", "Head and neck"),
    ("ocelot", "bladder", "urothelial carcinoma", "Bladder"),
    ("ocelot", "endometrium", "endometrioid carcinoma", "Endometrium, endometrioid"),
    ("ocelot", "prostate", "adenocarcinoma", "Prostate"),
    ("ocelot", "stomach", "adenocarcinoma", "Stomach"),
    ("nucls", "breast", "carcinoma", "Breast"),
    ("puma", "skin", "melanoma", "Melanoma"),
]
NAMES = {"pancan": "Pan-Cancer", "puma": "PUMA", "nucls": "NuCLS", "ocelot": "OCELOT"}
COLOURS = {"cellpose-sam": "#257de0", "stardist-he": "#f47230", "kongnet-he": "#00b894"}


def best_first(cancers):
    """MAIN by the mean F1 of the three methods in Patina."""
    return sorted(MAIN, key=lambda p: -sum(float(cancers[(m, "patina-shipped", *p[:3])]["f1"]) for m in COLOURS))


def agreed(name):
    """F1 between each two people who marked the same fields of a set, lowest first."""
    return sorted(float(r["f1"]) for r in read("people") if r["set"] == name)


def figure():
    """Patina and the original on each cancer in MAIN, one line for each method."""
    _, _, _, cancers = load()
    each = 66
    out, bottom = [], 134 + each * len(MAIN)

    def x(v):
        return round(262 + (float(v) - 0.5) * 925, 1)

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
        out.append(f'<line x1="{x(v / 10)}" x2="{x(v / 10)}" y1="88" y2="{bottom - 28}" stroke="#e6e6e6"/>')
        text(x(v / 10), bottom - 4, f"{v / 10:.1f}", 15, anchor="middle")
    text(x(0.75), bottom + 24, "Nuclei found correctly (F1, 1 = perfect)", anchor="middle")
    known = agreed("pancan")
    middle = x(known[len(known) // 2])
    out.append(f'<line x1="{middle}" x2="{middle}" y1="84" y2="{bottom - 28}" stroke="#191919" stroke-dasharray="5 4"/>')
    text(middle, 76, "People agree with each other", 13, "#191919", anchor="middle")
    for i, (name, organ, cancer, title) in enumerate(best_first(cancers)):
        y = 106 + each * i
        size = cancers[("stardist-he", "original", name, organ, cancer)]
        if i:
            out.append(f'<line x1="24" x2="725" y1="{y - 13}" y2="{y - 13}" stroke="#e6e6e6"/>')
        text(24, y + 17, title, 16, "#191919", 650)
        text(24, y + 37, people(size), 13)
        for j, (m, colour) in enumerate(COLOURS.items()):
            ours, theirs = (x(cancers[(m, run, name, organ, cancer)]["f1"]) for run in ("patina-shipped", "original"))
            line = y + 2 + 18 * j
            out.append(f'<line x1="{ours}" x2="{theirs}" y1="{line}" y2="{line}" stroke="{colour}" stroke-width="3"/>')
            ring(theirs, line, colour)
            dot(ours, line, colour)
    height = bottom + 40
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="750" height="{height}" viewBox="0 0 750 {height}" '
            'font-family="Inter, Helvetica, Arial, sans-serif">\n'
            f'<rect width="750" height="{height}" fill="#ffffff"/>\n' + "\n".join(out) + "\n</svg>\n")


def front():
    """The one page to read."""
    _, _, speed, cancers = load()

    def f1(m, run, place):
        return float(cancers[(m, run, *place[:3])]["f1"])

    def rows(places, named):
        for p in places:
            size = cancers[("stardist-he", "original", *p[:3])]
            yield [p[3], *([NAMES[p[0]]] if named else []), people(size),
                   *(f"{f1(m, 'patina-shipped', p):.2f} ({f1(m, 'original', p):.2f})" for m in COLOURS)]

    first = best_first(cancers)
    assert {p[1] for p in first[-2:]} == {"colon", "rectum"}, "the headline names other cancers"
    images = sum(int(cancers[("stardist-he", "original", *p[:3])]["images"]) for p in MAIN)
    ours = {(p, m): f1(m, "patina-shipped", p) for p in MAIN for m in COLOURS}
    # As the tables show them.
    worst = max(round(f1(m, "original", p), 2) - round(f1(m, "patina-shipped", p), 2) for p in MAIN for m in COLOURS)
    low = [f1("nuclei-threshold", "patina-shipped", p) for p in MAIN + OTHERS]
    students, pathologists = agreed("pancan"), agreed("nucls")
    times = ", ".join(f"{METHODS[m]} {speed[(m, 'patina-shipped', 'puma')]:.0f}" for m in COLOURS)
    return f"""# How well Patina finds nuclei on H&E

<!-- Made by report.py from the tables in this folder. Change that, not this page. -->

**On {len(MAIN)} cancers marked by the same people, Patina's three methods score F1 {min(ours.values()):.2f} to {max(ours.values()):.2f}. Colon and rectum are the hardest.**

![{len(MAIN)} cancers, three methods each, highest scores at the top. {first[0][3]} is first, {first[-1][3].lower()} last.](figure.svg)

*{images:,} H&E images. Dots are Patina as you get it, rings are the authors' own programs. Where a dot is left of its ring, the gap
is {worst:.2f} at most. StarDist scores higher in Patina because Patina keeps nuclei the original is less sure of.*

{table(["Cancer", "People", *(METHODS[m] for m in COLOURS)], list(rows(first, False)))}

F1 for Patina, with the original program in brackets. F1 joins the share of marked nuclei that were found and the share of found
nuclei that were marked. 1 is perfect.

**People don't score 1 either.** Three students who marked 27 of the images without help agreed with each other at {students[len(students) // 2]:.2f}. A method can
score higher than that, because the marks used here began as a network's outlines, which the students corrected.

## The same methods on other images

Other people marked these, in other ways, so **don't compare a score here with one above, or between two sets.**

{table(["Cancer", "Images from", "People", *(METHODS[m] for m in COLOURS)], list(rows(OTHERS, True)))}

On the breast cancer images, six pathologists agreed with each other at {pathologists[len(pathologists) // 2]:.2f}.

## What we can't say

- **Which method is best.** The three are close, and Cellpose-SAM and KongNet may have learned from some of these patients.
- **How a method does on ovarian, liver or thyroid cancer, or lymphoma.** We found no images with named patients. A cancer gets a
  score from 15 patients on.
- **How far to trust a count.** Check some fields of your own slides by hand.

No pathologist has checked these results.

**Don't use Nuclei by threshold on H&E.** It scored {min(low):.2f} to {max(low):.2f}.

**How long it takes.** Seconds for 0.05 mm² on four processor cores: {times}.

**How it was done.** A nucleus counts as found when its centre is within 3 µm of a marked one. The images are from
[Pan-Cancer-Nuclei-Seg](https://doi.org/10.7937/TCIA.2019.4A4DKP9U), where students corrected a network's outlines and two pathologists
reviewed them, [PUMA](https://zenodo.org/records/15050523), [NuCLS](https://sites.google.com/view/nucls/single-rater) and
[OCELOT](https://zenodo.org/records/8417503) (by Lunit). A fixed rule chose them. The cancers are those the Genomic Data Commons records
for each patient. PUMA doesn't name patients, but its 100 cases are 50 primary and 50 metastatic tumours, so at least 50 people.
[Settings, image lists and how to run it again](../README.md), and [all the scores](details.md), also on sets we don't lean on.
"""


def details():
    scores, agree, speed, cancers = load()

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
        for s, part, title in [(s, "", SETS[s]) for s in list(SETS)[:6]] + [
                ("cellbindb", p, f"CellBinDB, {n}") for p, n in (("Lung", "lung"), ("Ovarian", "ovary"), ("Pancreas", "pancreas"))]:
            rows.append([title, *(f"{float(scores[(m, run, s, part, "centre")]['count_ratio']) * 100:.0f}" for m in METHODS)])
        return table(["Images", *METHODS.values()], rows)

    def by_cancer(run):
        rows = []
        for name in NAMES:
            for (organ, cancer) in sorted({k[3:] for k in cancers if k[2] == name}):
                found = {m: cancers.get((m, run, name, organ, cancer)) for m in METHODS}
                size = found["stardist-he"]
                rows.append([f"{organ[0].upper()}{organ[1:]}, {cancer}" + ("" if size["scored"] == "yes" else " (too few so far)"),
                             NAMES[name], people(size), size["images"],
                             *(score(r) + f", {share(r['share_found'])}" if r else "" for r in found.values())])
        return table(["Cancer", "Set", "People", "Images", *METHODS.values()], rows)

    names = [m for m in METHODS if any(k[0] == m for k in agree)]
    pairs = [[SETS[s], *(f"{float(agree[(m, s, 'with')]['f1']):.3f}, {float(agree[(m, s, 'without')]['f1']):.3f}"
                         for m in names)] for s in SETS]
    times = [[METHODS[m], *(f"{speed[(m, r, 'puma')]:.1f}" if (m, r, "puma") in speed else ""
                            for r in ("original", "patina-same", "patina-shipped"))] for m in METHODS]
    return f"""# All the scores: nuclei on H&E

<!-- Made by report.py from the tables in this folder. Change that, not this page. -->

[The results in short](README.md) are what we stand behind. This page has everything we measured.

Run on 30 and 31 December 2026 by an AI agent working on Patina, on GitHub's machines without a graphics card.
No pathologist has checked it. [The benchmark](../README.md) says what the images, runs and rules are.

**F1** joins two shares in one number: how many labelled nuclei were found, and how many outlines were a
labelled nucleus. 1 is perfect. The brackets hold the
95% range: how far the score would move with other patients, or other images, of the same kind.

**\\*** The method had seen these images or may have: it was trained on them, a setting was
chosen on some, or the same patients may be in its training images. **Don't use a starred score to say that one method is better than another.**

## Centres within 3 µm

{scored("centre", ["pancan", "puma", "nucls", "ocelot", "pannuke", "nuinsseg", "cellbindb"])}

CellBinDB's 99 images seem to come from three slides, one for each tissue, so its narrow ranges say little about other slides.
NuInsSeg states no pixel size, and its nuclei look larger than 0.25 µm per pixel would make them, so all methods may do
better there than this says.

The authors of KongNet report F1 0.84 for finding nuclei by their centres, over all folds of PanNuke. The fold here gives 0.83. What the authors of the other two report on H&E is not in this comparison yet.

## Outlines that overlap by at least half

A stricter rule. NuCLS has boxes for many nuclei and OCELOT only points, so it can't be used there.

{scored("outline", ["pancan", "puma", "pannuke", "nuinsseg", "cellbindb"])}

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
- **KongNet: yes where an image is one piece for the network** (PanNuke, CellBinDB, Pan-Cancer-Nuclei-Seg). Larger images are cut into pieces, and the
  network's answer depends on where the cuts are, in the authors' program too. Scores against people's labels
  are close all the same, except on NuInsSeg, where Patina's outlines score higher.

The edge of the image was [issue 996](https://github.com/jim-bo/patina/issues/996), fixed on 30 December 2026. These tables
are from before that, except Pan-Cancer-Nuclei-Seg, where StarDist is now the same to 0.9999; the scores since are in the [manual](../../../docs/analysis.md#does-it-match-stardist-in-python).

## Seconds for one PUMA image, about 0.05 mm²

{table(["Method", "Original program", "Patina, same settings", "Patina as shipped"], times)}

The middle value, on four processor cores. Machines differ, so read it as "about".

## PUMA by part, Patina as shipped

{parts("patina-shipped", "puma", "centre")}

## By cancer, Patina as shipped

F1 with its range, then the share of marked nuclei that were found. That share doesn't suffer from nuclei people left
unmarked. A cancer with fewer than 15 patients in a set has too few so far.

{by_cancer("patina-shipped")}

The original programs on the same images:

{by_cancer("original")}

**OCELOT's marks are not complete.** In 17 of its 497 images each of the three networks found more than 2.5 times as many nuclei as
are marked. We looked at six of these: many nuclei that are plain to see, in muscle, stroma and vessels, have no mark. Without the 17 no cancer's
F1 moves by more than 0.02, so they stay in. It is also why images with few marked nuclei score so low: the number of marks explains 47% of the
difference in F1 between images, but 1% of the difference in the share found.

## CellBinDB by tissue, Patina as shipped

{parts("patina-shipped", "cellbindb", "centre")}

The original programs on the same images:

{parts("original", "cellbindb", "centre")}

## PanNuke by tissue, Patina as shipped

20 images each, so the ranges are wide. Cellpose-SAM learned from these images, and KongNet perhaps from the same patients.

{parts("patina-shipped", "pannuke", "centre")}

## KongNet's types of nuclei by organ

How many of the nuclei it found got the type people gave them, of five types, and F1 for finding them. PanNuke fold 3, 50 images for each organ or
all there are. Patients aren't named and may be among those it learned from, so no organ has a score to lean on.

{table(["Organ", "Images", "Right type", "F1, any type"], [[r["organ"][0].upper() + r["organ"][1:], r["images"],
       f"{float(r['right_type']):.0%} ({float(r['right_type_low']):.0%} to {float(r['right_type_high']):.0%})", score(r)] for r in read("types-by-organ")])}

## The tables

`scores.csv`, `agreement.csv` and `speed.csv` have every number, also by organ and by TCGA study, `by-cancer.csv` has
every organ and cancer of every set, `types-by-organ.csv` KongNet's types, `people.csv` how people agree with each other, and `images.csv` the counts of each image. [The scorer](../score.py) made them in
[this run](https://github.com/jim-bo/patina/actions/runs/52699947949), and [this one](https://github.com/jim-bo/patina/actions/runs/52744637991) for OCELOT
and [this one](https://github.com/jim-bo/patina/actions/runs/52981785600) for Pan-Cancer-Nuclei-Seg.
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
