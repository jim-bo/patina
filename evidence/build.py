#!/usr/bin/env python3
"""Makes docs/evidence.md, and what the Benchmarks page of the browser version
shows, from the records in evidence/methods and the scores of the benchmarks.

    python3 evidence/build.py            write both
    python3 evidence/build.py --check    fail if one is out of date

A record that names a missing file or section, or a number its source doesn't
have, stops it. Python 3.11 or later, no packages. evidence/README.md says
what a record holds.
"""
import json
import re
import sys
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import benchmarks

ROOT = Path(__file__).resolve().parent.parent
PAGE = "docs/evidence.md"
REPO = "https://github.com/jim-bo/patina/blob/main/"

GROUPS = {
    "cells-he": ("Nuclei and cells on H&E", "slides"),
    "slides-he": ("Tissue, quality and other results on H&E slides", "slides"),
    "fluorescence": ("Fluorescence and multiplex slides", "slides"),
    "ct": ("CT", "scans"),
}
# What to know before reading a grid.
NOTES = {
    "cells-he": "The score is F1, and \"original\" is the authors' own program on the same images. "
    f"[The benchmark in one page]({REPO}e2e/nuclei-benchmark/results/README.md) says what these numbers can and can't tell you. "
    "Compare two methods only on a row where both say \"Tested, fresh\".",
}
WIDEST = 4  # methods side by side in a grid
ORIGINS = {
    "port": "Rewritten in Patina from",
    "standard": "Written in Patina from a published standard:",
    "own": "Patina's own",
    "as is": "The original program, run as it is",
}
ANSWERS = {
    "people": "people marked or checked the answer",
    "lab": "a laboratory test gave the answer",
    "made": "we made the images, so the answer is known",
    "original": "compared with the original program only",
}
FRESH = ("yes", "no", "unknown")
WORDS = {
    "Not tested": "We have not run it there with a known answer",
    "Matches original": "Patina finds the same as the original program there. "
    "Nobody has checked whether that is right",
    "Tried": "A few images, or faults, writing or changes we made ourselves",
    "Tested, seen before": "The answer comes from people or a laboratory test, but the method "
    "learned from these images, we chose settings on them, or we can't rule that out",
    "Tested, fresh": "The answer comes from people or a laboratory test, on images that neither "
    "the method nor our settings had seen",
}
RECORD = {"name", "task", "groups", "origin", "manual", "intended"}
RECORD_MAY = {"model", "licence", "paper", "paper_url", "source", "note", "port", "test", "fails"}
TEST = {"set", "setting", "answer", "short", "score", "fresh", "why", "date", "source"}
TEST_MAY = {"url", "group", "few", "by"}
PORT = {"against", "on", "score", "date", "source"}
FAILS = {"what", "source"}


class Bad(Exception):
    """A record that can't be used."""


def keys(where, table, must, may=frozenset()):
    missing, extra = must - table.keys(), table.keys() - must - may
    if missing or extra:
        raise Bad(f"{where}: missing {sorted(missing)}, unknown {sorted(extra)}")


def one_of(where, value, allowed):
    if value not in allowed:
        raise Bad(f"{where}: {value!r} is not one of {', '.join(allowed)}")


def anchors(text):
    """The names GitHub and mdBook give a page's headings."""
    found, fenced = set(), False
    for line in text.splitlines():
        if line.startswith("```"):
            fenced = not fenced
        elif not fenced and (m := re.match(r"#{1,6}\s+(.*)", line)):
            name = re.sub(r"[^\w\- ]", "", m[1].strip().lower()).replace(" ", "-")
            found.add(name)
    return found


def check_source(where, link, numbers=""):
    path, _, anchor = link.partition("#")
    file = ROOT / path
    if not file.is_file():
        raise Bad(f"{where}: {path} does not exist")
    text = file.read_text(encoding="utf-8")
    if anchor and anchor not in anchors(text):
        raise Bad(f"{where}: {path} has no section #{anchor}")
    for n in re.findall(r"\d[\d,]*(?:\.\d+)?", numbers):
        if not re.search(rf"(?<![\d.,]){re.escape(n.rstrip(','))}(?![\d]|[.,]\d)", text):
            raise Bad(f"{where}: {n} is not in {path}")


def word(test):
    """What a test shows, in one of WORDS."""
    if test["answer"] == "original":
        return "Matches original"
    if test["answer"] == "made" or test.get("few"):
        return "Tried"
    return "Tested, fresh" if test["fresh"] == "yes" else "Tested, seen before"


def strength(w):
    return list(WORDS).index(w)


def load(folder, catalogue, settings):
    models = {m["name"]: m for m in catalogue["models"]}
    records = []
    for file in sorted(folder.glob("*.toml")):
        r = tomllib.loads(file.read_text(encoding="utf-8"))
        at = file.name
        keys(at, r, RECORD, RECORD_MAY)
        r["id"] = file.stem
        one_of(f"{at} origin", r["origin"], ORIGINS)
        for g in r["groups"]:
            one_of(f"{at} groups", g, GROUPS)
        check_source(f"{at} manual", r["manual"])
        keys(f"{at} intended", r["intended"], {"text"}, {"url"})
        if "model" in r:
            if r["model"] not in models:
                raise Bad(f"{at}: no model {r['model']} in the catalogue")
            if "licence" in r:
                raise Bad(f"{at}: the licence of {r['model']} comes from the catalogue")
            card = models[r["model"]]["card"]
            r |= {k: card[k] for k in ("licence", "training_data", "citation")}
            r["source"] = card["source"]
        elif "licence" not in r:
            raise Bad(f"{at}: needs a model or a licence")
        for i, p in enumerate(r.setdefault("port", []), 1):
            keys(f"{at} port {i}", p, PORT)
            check_source(f"{at} port {i}", p["source"], p["score"])
        for i, t in enumerate(r.setdefault("test", []), 1):
            here = f"{at} test {i}"
            keys(here, t, TEST, TEST_MAY)
            one_of(f"{here} answer", t["answer"], ANSWERS)
            one_of(f"{here} fresh", t["fresh"], FRESH)
            if "group" not in t:
                if len(r["groups"]) != 1:
                    raise Bad(f"{here}: say which group it belongs to")
                t["group"] = r["groups"][0]
            one_of(f"{here} group", t["group"], r["groups"])
            one_of(f"{here} setting", t["setting"], settings[GROUPS[t["group"]][1]])
            check_source(here, t["source"], f"{t['score']} {t['short']}")
            t["word"] = word(t)
        for i, f in enumerate(r.setdefault("fails", []), 1):
            keys(f"{at} fails {i}", f, FAILS)
            check_source(f"{at} fails {i}", f["source"])
        records.append(r)
    return records


def link(text, target):
    """A link that works in the manual and on GitHub."""
    if target.startswith("docs/"):
        target = target.removeprefix("docs/")
    elif not target.startswith("http"):
        target = REPO + target
    return f"[{text}]({target})"


def table(head, rows):
    lines = [head, ["---"] * len(head), *rows]
    return "\n".join("| " + " | ".join(c.replace("|", "\\|") for c in r) + " |" for r in lines)


def anchor(record):
    return next(iter(anchors(f"### {record['name']}")))


def arithmetic_only(record):
    """Whether the method only works out numbers, so that nothing can be right or wrong but the sums."""
    return not record["groups"] or record["origin"] == "standard"


def overview(records, settings):
    rows = []
    for r in records:
        if r["port"]:
            port = "; ".join(f"{p['against']}: {p['score'][0].lower() + p['score'][1:]}" for p in r["port"])
        elif r["origin"] == "port":
            port = "**Never compared**"
        elif r["origin"] == "as is":
            port = "It is the original"
        else:
            port = "No original"
        if r["test"]:
            best = max(r["test"], key=lambda t: strength(t["word"]))
            tissue = settings[GROUPS[best["group"]][1]][best["setting"]]
            right = f"**{best['word']}:** {best['short']}. {tissue}"
        else:
            right = "Arithmetic only" if arithmetic_only(r) else "Not tested"
        rows.append([f"[{r['name']}](#{anchor(r)})", r["task"], port, right])
    return table(["Method", "What it does", "Same as the original?", "Best evidence that it is right"], rows)


def grid(group, records, settings):
    title, kind = GROUPS[group]
    methods = [r for r in records if group in r["groups"]]
    rows, empty = [], []
    for key, name in settings[kind].items():
        cells = []
        for r in methods:
            tests = [t for t in r["test"] if t["setting"] == key and t["group"] == group]
            tests.sort(key=lambda t: -strength(t["word"]))
            cells.append("<br>".join(f"**{t['word']}:** {t['short']}" for t in tests) or "Not tested")
        if all(c == "Not tested" for c in cells):
            empty.append(name[0].lower() + name[1:])
        else:
            rows.append([name, *cells])
    names = [f"[{r['name']}](#{anchor(r)})" for r in methods]
    head = ["", *names]
    if len(methods) > WIDEST:
        # As a grid it would run off the page, even on a wide screen.
        head = ["", "Tested", "Not tested"]
        rows = [[row[0],
                 "<br>".join(f"{n}. {c}" for n, c in zip(names, row[1:]) if c != "Not tested"),
                 ", ".join(n for n, c in zip(names, row[1:]) if c == "Not tested")] for row in rows]
    out = [f"### {title}", ""]
    if group in NOTES:
        out += [NOTES[group], ""]
    if rows:
        out += [table(head, rows), ""]
    if empty:
        out += [f"**None of these methods has a test of its own on:** {', '.join(empty)}.", ""]
    return out


def details(r):
    out = [f"### {r['name']}", ""]
    came = ORIGINS[r["origin"]]
    if r["origin"] in ("port", "standard"):
        cite = r.get("citation") or r.get("paper") or "the authors' code"
        at = r.get("paper_url") or r.get("source")
        came = f"{came} {link(cite.rstrip('.'), at) if at else cite.rstrip('.')}"
    elif r.get("source"):
        came = f"{came} ({link('source', r['source'])})"
    out.append(f"- **Where it comes from:** {came}. {r['note'] + '. ' if r.get('note') else ''}".rstrip())
    made = r["intended"]
    out.append(f"- **Made for:** {made['text']}" + (f" ({link('source', made['url'])})" if "url" in made else "") + ".")
    if "training_data" in r:
        out.append(f"- **Learned from:** {r['training_data']}.")
    out.append(f"- **Licence:** {r['licence']}.")
    for p in r["port"]:
        out.append(f"- **Against {p['against']}:** {p['score']} ({link(p['date'], p['source'])}). On: {p['on'][0].lower() + p['on'][1:]}.")
    for f in r["fails"]:
        out.append(f"- **Watch out for:** {link(f['what'], f['source'])}.")
    out.append(f"- **How to use it:** {link('manual', r['manual'])}.")
    out.append("")
    if r["test"]:
        rows = []
        for t in r["test"]:
            by = f" Run by {t['by']}." if "by" in t else ""
            rows.append([
                link(t["set"], t["url"]) if "url" in t else t["set"],
                link(t["score"], t["source"]),
                f"**{t['word']}.** {t['why']}. Here {ANSWERS[t['answer']]}.{by}",
                t["date"],
            ])
        out += [table(["Tested on", "Result", "How much that says", "Date"], rows), ""]
    else:
        out += ["Only the arithmetic is checked. Nothing here says what the numbers mean for a patient."
                if arithmetic_only(r) else "**We have not measured how often it is right.**", ""]
    return out


def page(records, settings):
    out = [
        "# How well each method works",
        "",
        "<!-- Made by evidence/build.py from the records in evidence/. Change those, not this page. -->",
        "",
        "For every method in Patina: where it comes from, what its authors made it for, where it was tested and how it did. "
        "Use it to see what is known before you choose a method. **It is for research. It doesn't say which method "
        "to use for a patient, and good results on one cancer promise nothing for another.**",
        "",
        "Unless a row says otherwise, Patina's own developers ran the tests, mostly an AI agent. No pathologist or radiologist "
        "has checked this page. The results that authors report for their own methods are not here yet.",
        "",
        "These words say how strong the evidence is, not how good the method is:",
        "",
        table(["Word", "Meaning"], [[f"**{w}**", m] for w, m in WORDS.items()]),
        "",
        "\"Arithmetic only\" means that a method only works out numbers from what it is given, so there is nothing else to test.",
        "",
        "**F1** joins two shares in one number: how much of what is there was found, and how much of what was found is right. "
        "1 is perfect. **Dice** does the same for areas.",
        "",
        "## All methods",
        "",
        "\"Same as the original\" and \"right\" are two questions. A faithful copy of a method can still do badly on your slides. "
        "And a faithful copy can score differently from the original, because Patina may start with other settings.",
        "",
        overview(records, settings),
        "",
        "## By cancer or tissue",
        "",
    ]
    for g in GROUPS:
        out += grid(g, records, settings)
    out += ["## Each method", ""]
    for r in records:
        out += details(r)
    out += [
        "## Correcting or adding to this page",
        "",
        f"Each method has a record in {link('evidence/', 'evidence/README.md')}, and this page is made from them. "
        "To correct a number or add a test, change the record in a pull request, or "
        "[open an issue](https://github.com/jim-bo/patina/issues).",
    ]
    return "\n".join(out) + "\n"


def main(args):
    if args not in ([], ["--check"]):
        sys.exit(__doc__)
    settings = tomllib.loads((ROOT / "evidence/settings.toml").read_text(encoding="utf-8"))
    catalogue = json.loads((ROOT / "crates/patina-analysis/src/catalogue.json").read_text(encoding="utf-8"))
    order = {g: i for i, g in enumerate(GROUPS)}
    try:
        records = load(ROOT / "evidence/methods", catalogue, settings)
        records.sort(key=lambda r: min((order[g] for g in r["groups"]), default=len(order)))
        made = {PAGE: page(records, settings), benchmarks.OUT: benchmarks.make(ROOT, records, sys.modules[__name__])}
    except Bad as e:
        sys.exit(str(e))
    for name, want in made.items():
        file = ROOT / name
        if not args:
            file.write_text(want, encoding="utf-8")
            print(f"wrote {name}")
        elif not file.is_file() or file.read_text(encoding="utf-8") != want:
            sys.exit(f"{name} is out of date. Run: python3 evidence/build.py")
        else:
            print(f"{name} matches the {len(records)} records")


if __name__ == "__main__":
    main(sys.argv[1:])
