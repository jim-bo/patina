"""Chose the images in lists/. Kept to show how; the lists are what counts.

    python choose.py [SET...]

Every choice is by a hash of the name, so it looks at no score and no result.
"""
import csv
import re
import sys
import zipfile
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor

import numpy as np
from sets import FIELD, HERE, NUCLS, archive, drive_folder, open_slide, order

EACH = {"puma": 50, "nucls": 3, "ocelot": 3, "pancan": 3, "nuinsseg": 5, "pannuke": 20, "tcga": 10}
# Studies whose slides are not one kind of solid tumour, or that repeat others.
NOT_TCGA = {"tcga-rad-path"}
# Patients of OCELOT, NuCLS and Pan-Cancer-Nuclei-Seg who are also in MoNuSeg or MoNuSAC,
# which Cellpose-SAM was trained on, and StarDist on part of MoNuSeg.
SEEN = {"TCGA-G2-A2EK", "TCGA-X4-A8KQ", "TCGA-X4-A8KS", "TCGA-AO-A0J2", "TCGA-EW-A6SB",
        "TCGA-38-6178", "TCGA-49-4488", "TCGA-69-A59K", "TCGA-CH-5767", "TCGA-EJ-5505", "TCGA-G9-6336", "TCGA-G9-6363",
        "TCGA-V1-A8WL", "TCGA-VP-A87H"}
CLOSE_TO = 0.25  # µm per pixel, give or take 0.01


def first(names, n, *key):
    return sorted(sorted(names, key=lambda x: order(*key, x))[:n])


def puma():
    names = {n[:-4].rsplit("/", 1)[-1] for n in zipfile.ZipFile(archive("puma")[0]).namelist() if n.endswith(".tif")}
    for kind in ("primary", "metastatic"):
        for n in first([n for n in names if f"_{kind}_" in n], EACH["puma"], "puma", kind):
            yield {"id": n, "group": n, "part": kind, "setting": "melanoma"}


def nuinsseg():
    organs = defaultdict(list)
    for n in zipfile.ZipFile(archive("nuinsseg")[0]).namelist():
        if m := re.fullmatch(r"(human [^/]+)/tissue images/([^/]+)\.png", n):
            organs[m[1]].append(m[2])
    for organ, names in sorted(organs.items()):
        for n in first(names, EACH["nuinsseg"], "nuinsseg", organ):
            i = f"{organ} {n}".replace(" ", "_")
            yield {"id": i, "group": i, "part": organ.removeprefix("human "), "setting": "organs", "file": f"{organ}/{n}"}


def cellbindb():
    settings = {"Lung": "lung", "Ovarian": "ovary", "Pancreas": "organs"}
    for n in sorted(zipfile.ZipFile(archive("cellbindb")[0]).namelist()):
        if m := re.search(r"_HE/(Xenium_V1_[Hh]uman_([A-Za-z]+)_[^/]*)/$", n):
            yield {"id": m[1], "group": m[1], "part": m[2], "setting": settings[m[2]]}


def pannuke():
    import json

    import pyarrow.parquet as pq

    f = pq.ParquetFile(archive("pannuke")[0])
    names = json.loads(f.schema_arrow.metadata[b"huggingface"])["info"]["features"]["tissue"]["names"]
    rows = defaultdict(list)
    for i, t in enumerate(f.read(columns=["tissue"]).column(0).to_pylist()):
        rows[names[t]].append(i)
    for tissue, there in sorted(rows.items()):
        for i in sorted(first(there, EACH["pannuke"], "pannuke", tissue)):
            yield {"id": f"fold3_{i:04}", "group": f"fold3_{i:04}", "part": tissue, "setting": "mixed", "row": i}


def nucls():
    images, labels = drive_folder(NUCLS["images"]), drive_folder(NUCLS["labels"])
    people = defaultdict(list)
    for n in images:
        if n[:12] not in SEEN:
            people[n[:12]].append(n[:-4])
    for person, names in sorted(people.items()):
        for n in first(names, EACH["nucls"], "nucls", person):
            yield {"id": n, "group": person, "part": "", "setting": "breast",
                   "image_id": images[n + ".png"], "label_id": labels[n + ".csv"]}


def ocelot():
    import json

    files = zipfile.ZipFile(archive("ocelot")[0])
    people = defaultdict(list)
    for n, r in json.loads(files.read("ocelot2023_v1.0.1/metadata.json"))["sample_pairs"].items():
        if (person := r["slide_name"][:12]) not in SEEN:
            people[r["organ"], person].append((n, f"{r['subset']}/cell/{n}"))
    for (organ, person), there in sorted(people.items()):
        for n, file in first(there, EACH["ocelot"], "ocelot", person):
            yield {"id": n, "group": person, "part": organ, "setting": organ, "file": file}


def pancan():
    import pyarrow.parquet as pq

    people = defaultdict(list)
    table = pq.read_table(archive("pancan")[0], columns=["patch_id", "cancer_type", "wsi_id", "size_original"])
    for i, r in enumerate(table.to_pylist()):
        if (person := r["wsi_id"][:12]) not in SEEN:
            # A square of 100 µm is 200 pixels of a slide scanned at 0.5 µm, and 400 of one at 0.25.
            people[r["cancer_type"], person].append((str(r["patch_id"]), i, 0.5 if r["size_original"] < 300 else 0.25))
    for (study, person), there in sorted(people.items()):
        for n, i, um in first(there, EACH["pancan"], "pancan", person):
            yield {"id": n, "group": person, "part": study.upper(), "setting": study, "row": i, "scanned_um": um}


def field(slide, series):
    """The first of 200 places, in a fixed order, that is mostly stained tissue in one piece."""
    w, h = slide.size.width, slide.size.height
    small = np.asarray(slide.read_thumbnail((1024, 1024)).convert("RGB"), float)
    scale = w / small.shape[1]
    stained = (small.max(2) - small.min(2) > 25) & (small.mean(2) < 225) & (small.mean(2) > 60)
    for k in range(200):
        n = int(order("tcga", series, k)[:16], 16)
        x, y = (n >> 32) % (w - FIELD), (n & 0xFFFFFFFF) % (h - FIELD)
        # The field and as much again around it.
        a, b = (slice(int(max(v - FIELD, 0) / scale), int((v + 2 * FIELD) / scale) + 1) for v in (y, x))
        if stained[a, b].mean() > 0.9:
            return x, y


def tcga():
    tables = HERE.parent.parent / "catalog/tables"

    def study(path):
        people = defaultdict(list)
        with open(path, newline="") as f:
            next(f)
            for r in csv.DictReader(f, delimiter="\t"):
                if r["modality"] == "Slide" and r["dataset"] == "Diagnostic" and r["mpp"]:
                    if abs(float(r["mpp"]) - CLOSE_TO) <= 0.01:
                        people[r["case"]].append(r["series"])
        out = []
        for person in sorted(people, key=lambda p: order("tcga", path.stem, p)):
            series = first(people[person], 1, "tcga", person)[0]
            with open_slide(series) as slide:
                at = field(slide, series)
            if at:
                out.append({"id": f"{path.stem}_{person}", "group": person, "part": path.stem.removeprefix("tcga-").upper(),
                            "setting": path.stem, "series": series, "x": at[0], "y": at[1]})
            if len(out) == EACH["tcga"]:
                break
        print(path.stem, len(people), "people,", len(out), "fields", file=sys.stderr, flush=True)
        return sorted(out, key=lambda r: r["id"])

    studies = [p for p in sorted(tables.glob("tcga-*.tsv")) if not p.stem.endswith("-nuclei") and p.stem not in NOT_TCGA]
    with ThreadPoolExecutor(29) as pool:
        for rows in pool.map(study, studies):
            yield from rows


if __name__ == "__main__":
    for name in sys.argv[1:] or ["puma", "nucls", "ocelot", "pancan", "nuinsseg", "pannuke", "cellbindb", "tcga"]:
        rows = list(globals()[name]())
        with open(HERE / "lists" / f"{name}.csv", "w", newline="") as f:
            w = csv.DictWriter(f, rows[0], lineterminator="\n")
            w.writeheader()
            w.writerows(rows)
        print(name, len(rows))
