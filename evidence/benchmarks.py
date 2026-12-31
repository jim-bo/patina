"""Makes the file that the Benchmarks page of the browser version reads.

evidence/build.py runs this. The words are in benchmarks.toml, the scores in
the tables of the benchmarks under e2e/, and how strong the evidence is follows
from the records in methods/.
"""
import csv
import json
import re
import statistics
import tomllib

OUT = "web-shell/src/benchmarks/results.json"
IMAGES = "web-shell/src/benchmarks/img"
NUCLEI = "e2e/nuclei-benchmark/results/"
# Each word of build.WORDS as the page's marks have it.
MARK = {"Matches original": "same", "Tried": "tried", "Tested, seen before": "seen", "Tested, fresh": "tested"}
METHODS = {
    "stardist-he": ("StarDist", "patina-shipped"),
    "kongnet-he": ("KongNet", "patina-same"),  # shipped with these settings
    "cellpose-sam": ("Cellpose-SAM", "patina-shipped"),
}
# The nuclei sets: an organ leads with the first that has it. Pan-Cancer is first, because the
# same people marked all its cancers, so that they can be compared.
SETS = {"pancan": "Pan-Cancer-Nuclei-Seg", "puma": "PUMA", "nucls": "NuCLS", "ocelot": "OCELOT", "pannuke": "PanNuke", "nuinsseg": "NuInsSeg"}
CASES = {"puma": 100}  # it numbers cases, and names no patients
ENOUGH = 15  # patients of one organ in one set, for a score that isn't early
UNNAMED = 50  # images, where a set names no patients: this many or fewer are early
SCORE = 20  # images: with fewer there is no score at all
WORDS = "no one two three four five six seven eight nine ten eleven twelve".split()
TASK = {"type", "records", "sources", "name", "line", "title", "lead"}
TASK_MAY = {"chart", "axis", "gap", "gap_title", "image", "watch", "reported", "how", "rows", "pairs", "no_method", "lines"}
NUMBER = r"\d[\d,]*(?:\.\d+)?"


def table(root, name):
    with open(root / name, encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def spread(values):
    low, high = f"{min(values):.2f}", f"{max(values):.2f}"
    return low if low == high else f"{low}–{high}"


def early(patients, images):
    return patients < ENOUGH if patients else images <= UNNAMED


def counted(patients, cases, images):
    return f"{patients} patients" if patients else f"{cases} cases" if cases else f"{images} images"


def nuclei(root, organs):
    """The scores of the three methods for each organ, by cancer where a set has several, and on other sets."""
    def tables(name):
        at = {}
        for r in table(root, NUCLEI + name):
            at.setdefault((r["set"], r["organ"]), {}).setdefault(r["cancer"], {})[r["method"], r["run"]] = r
        return at

    whole, cancers = tables("by-organ.csv"), tables("by-cancer.csv")
    star = ("stardist-he", "patina-shipped")
    out = {}

    def one(o, set_):
        parts = [n for n in o["organs"] if (set_, n) in whole]
        if not parts:
            return None
        # A set with a few images of each has them counted together. They are too few for a score.
        images, patients, cases = (sum(int(whole[set_, n][""][star][c] or 0) for n in parts) for c in ("images", "patients", "cases"))
        entry = {"set": SETS[set_], "count": counted(patients, cases, images), "images": images}
        if images < SCORE:
            return entry | {"state": "few"}
        r = whole[set_, parts[0]][""]
        entry |= {"state": "early" if early(patients or cases, images) else "ok", "threshold": float(r["nuclei-threshold", "patina-shipped"]["share_found"]), "methods": {}}
        for m, (_, run) in METHODS.items():
            x = r[m, run]
            entry["methods"][m] = {
                "f1": float(x["f1"]), "low": float(x["f1_low"]), "high": float(x["f1_high"]),
                "found": float(x["share_found"]), "right": float(x["share_right"]),
                "original": float(r[m, "original"]["f1"]), "seen": x["seen_before"], "overlap": overlap(x["seen_before"]), "worst": float(x["worst_tenth_f1"]),
            }
        return entry

    def line(name, r, patients):
        r = [r[m, run] for m, (_, run) in METHODS.items()]
        n, images = int(r[0]["patients"] or 0), int(r[0]["images"])
        return {
            "name": name, "state": "early" if early(n or patients, images) else "ok",
            "text": spread([float(x["f1"]) for x in r]), "f1": {m: float(x["f1"]) for m, x in zip(METHODS, r)},
            "tuned": [METHODS[m][0] for m, x in zip(METHODS, r) if x["seen_before"].startswith("threshold")],
            "count": counted(n, patients, images),
        }

    for o in organs:
        entries = {s: e for s in SETS if (e := one(o, s))}
        if not entries:
            continue
        set_, entry = next(iter(entries.items()))
        out[o["id"]] = entry
        if entry["state"] == "few":
            continue
        entry["others"] = [
            line(SETS[s], whole[s, next(n for n in o["organs"] if (s, n) in whole)][""], CASES.get(s, 0))
            for s, e in entries.items() if s != set_ and e["state"] == "ok"
        ]
        places = [n for n in ("colon", "rectum") if "colon and rectum" in o["organs"]] or o["organs"]
        kinds = {n if len(places) == 2 and "colon" in places else c: k for n in places for c, k in cancers.get((set_, n), {}).items()}
        big = {c: k for c, k in kinds.items() if int(k[star]["images"]) >= SCORE}
        if len(big) > 1:
            entry["kinds"] = [line(c.removesuffix(" carcinoma").capitalize(), k, 0) for c, k in sorted(big.items(), key=lambda x: -int(x[1][star]["images"]))]
        elif not o.get("about") and (c := next(iter(big))):
            entry["about"] = c.capitalize() if len(kinds) == 1 else f"Mostly {c}"
    return out


def types(root, organs):
    rows = {r["organ"]: r for r in table(root, NUCLEI + "types-by-organ.csv")}
    out = {}
    for o in organs:
        r = next((rows[n] for n in o["organs"] if n in rows), None)
        if r:
            out[o["id"]] = {
                "early": early(0, int(r["images"])), "images": int(r["images"]), "of": r["organ"],
                "value": float(r["right_type"]), "low": float(r["right_type_low"]), "high": float(r["right_type_high"]),
            }
    return out


def overlap(seen):
    """What `seen_before` says of a score: "" (not trained or tuned on it), "possible" or "confirmed"."""
    return "" if seen == "no" else "confirmed" if seen.startswith("yes") else "possible"


def by_organ(organs, found, named, Bad):
    """The table by organ and tumour: one F1 for each method, under the set that it comes from."""
    groups = {}
    for o in organs:
        e = found.get(o["id"])
        if not e or e["state"] == "few":
            continue
        row = {"id": o["id"], "name": o["name"], "about": o.get("about") or e.get("about", ""), "early": e["state"] == "early",
               "n": re.match(r"\d+", e["count"])[0], "f1": {m: x["f1"] for m, x in e["methods"].items()}}
        kinds = [{"name": k["name"], "early": k["state"] == "early", "n": re.match(r"\d+", k["count"])[0], "f1": k["f1"]} for k in e.get("kinds", [])]
        if t := named.get(o["id"]):  # a score of the colon isn't one of the colon and rectum
            at = next((k for k in kinds if k["name"].lower() == t["of"]), row)
            at |= {"class": t["value"], "class_n": t["images"]}
        if kinds:
            row["kinds"] = kinds
        g = groups.setdefault(e["set"], {"set": e["set"], "unit": e["count"].split()[-1], "rows": []})
        g["rows"].append(row)
    # A sign at the head of a column or a group stands for all of it, so it has to be true of all of it.
    seen = {}
    for g in groups.values():
        for m in METHODS:
            signs = {overlap(found[r["id"]]["methods"][m]["seen"]) for r in g["rows"]}
            if len(signs) > 1:
                raise Bad(f"the table by organ: training overlap of {m} isn't the same in every row of {g['set']}")
            seen[g["set"], m] = signs.pop()
        g["confirmed"] = [m for m in METHODS if seen[g["set"], m] == "confirmed"]
    possible = {m: {bool(seen[s, m]) for s in groups} for m in METHODS}
    if any(len(x) > 1 for x in possible.values()) or not all(t["early"] for t in named.values()):
        raise Bad("the table by organ: a sign in the head of a column isn't true of every row")
    for g in groups.values():
        g["rows"].sort(key=lambda r: r["name"])
    return {"overlap": [m for m in METHODS if True in possible[m]], "groups": list(groups.values())}


def people(root):
    rows = [r for r in table(root, NUCLEI + "people.csv") if r["set"] == "nucls"]
    f1 = [float(r["f1"]) for r in rows]
    return {"set": "NuCLS", "readers": len({r[k] for r in rows for k in ("one", "other")}), "mean": round(statistics.mean(f1), 2),
            "low": round(min(f1), 2), "high": round(max(f1), 2), "images": max(int(r["fields"]) for r in rows)}


# What the page calls a setting of the alignment benchmark, in the order shown.
# A setting that isn't here shows under its own name once it has pairs.
PAIRS = {
    "real-acrobat-breast": "Serial sections, H&E and IHC",
    "real-hyreco-restained": "Same section, restained",
    "syn-turned": "Rotation", "syn-rescaled": "Different pixel size", "syn-gentle-bend": "Mild deformation",
    "syn-strong-bend": "Strong deformation", "syn-torn": "Tissue tear", "syn-other-stain": "Stain colour change",
    "syn-out-of-focus": "Out of focus", "syn-multiplex": "Multiplex",
}


def alignment(root, folder):
    """A row for each setting that the alignment benchmark hands over, and how many results Patina confirmed."""
    settings = {s["setting_id"]: s for s in table(root, f"{folder}/settings.csv")}
    done = {}
    for p in table(root, f"{folder}/pairs.csv"):
        if p["tool"] == "patina":
            done.setdefault(p["setting_id"], []).append(p)
    rows, refused, changed = [], [], []
    for i in [*PAIRS, *(i for i in settings if i not in PAIRS and i in done)]:
        s, pairs = settings[i], done.get(i, [])
        if s["relation"] == "no_match":
            refused += pairs
            continue
        real = s["real_or_synthetic"] == "real"
        row = {"name": PAIRS.get(i, s["name"]), "group": "Real pairs" if real else "Synthetic pairs"}
        if not real:
            changed += pairs
        if pairs:
            limit = float(s["usable_limit_um"])
            good = sum(p["non_rigid_p90_um"] != "" and float(p["non_rigid_p90_um"]) <= limit for p in pairs)
            patients = len({p["patient_id"] for p in pairs})
            row |= {"value": good / len(pairs), "text": f"{good} of {len(pairs)} within {limit:g} µm", "note": f"{patients} patients"}
            if patients < ENOUGH:
                row["early"] = True
        else:
            row |= {"text": "Not evaluated"}
        rows.append(row)
    if refused:
        no = sum(p["status"] == "refused" for p in refused)
        rows.append({"name": "Unrelated slides", "group": "Mismatched pairs, to be rejected", "value": no / len(refused),
                     "text": f"{no} of {len(refused)} rejected", "note": f"{len(refused)} pairs"})
    return rows, {"confirmed": str(sum(p["status"] == "verified" for p in changed)), "changed": str(len(changed))}


def pairs_mark(root, folder, kind):
    """How well lining up was tested on one kind of image. The pairs to refuse don't count."""
    settings = {s["setting_id"]: s for s in table(root, f"{folder}/settings.csv")}
    of = lambda p: "ihc" if "IHC" in p["stain_moving"] else "mx" if "ultiplex" in p["stain_moving"] else "he"
    best, patients = "gap", {}
    for p in table(root, f"{folder}/pairs.csv"):
        s = settings[p["setting_id"]]
        if p["tool"] == "patina" and s["relation"] != "no_match" and of(p) == kind:
            best = "tried"
            if s["real_or_synthetic"] == "real":
                patients.setdefault(p["setting_id"], set()).add(p["patient_id"])
    return "tested" if any(len(x) >= ENOUGH for x in patients.values()) else best


def bar(text):
    """How long a row's bar is: the share or score that its text starts with."""
    if m := re.match(r"([\d,]+) of ([\d,]+)", text):
        return round(int(m[1].replace(",", "")) / int(m[2].replace(",", "")), 4)
    if m := re.match(r"(\d+)%", text):
        return int(m[1]) / 100
    if m := re.match(r"([01]\.\d+)", text):
        return float(m[1])
    return None


def words_of(task):
    """Every sentence of a task, for the check of its numbers."""
    for k in ("name", "line", "title", "lead", "chart", "axis", "gap", "gap_title", "how"):
        yield task.get(k, "")
    yield from task.get("lines", {}).values()
    yield from task.get("watch", [])
    yield from (r["text"] for r in task.get("reported", []))
    yield from (f"{r['text']} {r.get('note', '')}" for r in task.get("rows", []))


def make(root, records, build):
    """The page's file as text. `build` is the module that calls."""
    Bad, page = build.Bad, tomllib.loads((root / "evidence/benchmarks.toml").read_text(encoding="utf-8"))
    by_id = {r["id"]: r for r in records}
    organs, tasks, kinds = page["organ"], page["task"], page["type"]
    if not {"id", "name", "organs"} >= set().union(*organs) - {"about"}:
        raise Bad("benchmarks.toml: an organ has a field that isn't known")

    def number_check(where, text, sources):
        """Each number is in one of the sources, so that a result that changes there can't stay behind here."""
        pages = [(root / s).read_text(encoding="utf-8") for s in sources]
        text = re.sub(r"\{\w+\}|https?://\S+|10\.\d{4}/\S+|CC BY \d\.\d|\d+ [A-Z][a-z]+ 20\d\d", "", text)
        for n in re.findall(NUMBER, text):
            n = n.rstrip(",")
            if n in ("0", "1", "100"):
                continue
            if not any(re.search(rf"(?<![\d.,]){re.escape(n)}(?!\d|[.,]\d)", p) for p in pages):
                raise Bad(f"{where}: {n} is in none of {', '.join(sources)}")

    def mark(task, kind=None):
        """How strong the evidence is: over all images, or for one kind of image."""
        if task.get("no_method"):
            return "none"
        if kind and "pairs" in task:
            return pairs_mark(root, task["pairs"], kind)
        group = {"he": "slides-he", "mx": "fluorescence"}.get(kind, "none") if kind and "phi-writing" in task["records"] else None
        words = [t["word"] for i in task["records"] for t in by_id[i]["test"] if group in (None, t["group"])]
        words += ["Matches original" for i in task["records"] for _ in by_id[i]["port"] if group in (None, *by_id[i]["groups"])]
        return MARK[max(words, key=build.strength)] if words else "gap"

    found, named = nuclei(root, organs), types(root, organs)
    scored = [e for e in found.values() if e["state"] == "ok"]
    shares = [m["found"] for e in scored for m in e["methods"].values()]
    lost = [e["threshold"] for e in scored]
    right = [t["value"] for t in named.values()]
    whole = lambda x: str(round(x * 100))
    fill = {
        "organs": WORDS[len(scored)] if len(scored) < len(WORDS) else str(len(scored)), "images": f"{sum(e['images'] for e in scored):,}",
        **{f"{k}_{end}": show(pick(m[k] for e in scored for m in e["methods"].values()))
           for k, show in (("f1", "{:.2f}".format), ("right", whole)) for end, pick in (("low", min), ("high", max))},
        "found_low": whole(min(shares)), "found_high": whole(max(shares)),
        "threshold_low": whole(min(lost)), "threshold_high": whole(max(lost)),
        "types_low": whole(min(right)), "types_high": whole(max(right)),
    }

    def filled(value):
        if isinstance(value, str):
            return re.sub(r"\{(\w+)\}", lambda m: fill[m[1]], value)
        if isinstance(value, list):
            return [filled(v) for v in value]
        return {k: filled(v) for k, v in value.items()} if isinstance(value, dict) else value

    def picture(where, name):
        if not (root / IMAGES / name).is_file():
            raise Bad(f"{where}: no picture {name}")

    out = {}
    for i, t in tasks.items():
        where = f"benchmarks.toml {i}"
        build.keys(where, t, TASK, TASK_MAY)
        for r in t["records"]:
            if r not in by_id:
                raise Bad(f"{where}: no record {r}")
        for s in t["sources"]:
            build.check_source(where, s)
        for text in words_of(t):
            number_check(where, text, t["sources"])
        if "image" in t:
            picture(where, t["image"]["file"])
        if "pairs" in t:
            rows, counts = alignment(root, t["pairs"])
            fill |= counts
        else:
            rows = [r | {"value": bar(r["text"])} for r in t.get("rows", [])]
        o = {k: filled(v) for k, v in t.items() if k not in ("records", "rows", "pairs", "sources", "no_method")}
        o |= {"state": mark(t), "rows": rows, "sources": [build.REPO + s for s in t["sources"]]}
        out[i] = o

    for k in kinds:
        build.keys(f"benchmarks.toml type {k['id']}", k, {"id", "name", "image", "tasks"}, {"picture"})
        picture(k["id"], k["image"])
        for i in k["tasks"]:
            if i not in out:
                raise Bad(f"benchmarks.toml type {k['id']}: no task {i}")

    kinds = [k | {"marks": {i: mark(tasks[i], k["id"]) for i in k["tasks"]}} for k in kinds]
    glance = []
    for g in page["glance"]:
        cells = {}
        for kind, i in g["cells"].items():
            cells[kind] = {"task": i, "state": mark(tasks[i], kind)}
        glance.append({"name": g["name"], "cells": cells})

    for x in page["single"]:
        build.keys("benchmarks.toml single", x, {"task", "organ", "text", "note"}, set())
        number_check(f"benchmarks.toml single {x['task']}", f"{x['text']} {x['note']}", tasks[x["task"]]["sources"])

    data = {
        "note": "Made by evidence/build.py. Change evidence/benchmarks.toml or the scores, not this file.",
        "types": kinds, "tasks": out, "glance": glance, "singles": page["single"],
        "organs": [{"id": o["id"], "name": o["name"], "about": o.get("about") or found.get(o["id"], {}).get("about", "")} for o in organs],
        "table": by_organ(organs, found, named, Bad), "classes": named,
        "nuclei": found, "people": people(root),
    }
    return json.dumps(data, ensure_ascii=False, indent=1) + "\n"
