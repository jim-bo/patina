#!/usr/bin/env python3
"""Write the slide lists behind the view-only site's catalog pages.

    python3 deploy/cloudflare/scripts/catalog.py OUT [--uris FILE]

Reads the data catalog (catalog/*.toml with its tables and locks) and writes
static files the Worker (src/catalog.js), the web shell and the warm-up
(scripts/warm-catalog.mjs) read:

    OUT/datasets.json          the datasets that may be shown, with credits,
                               and in `elsewhere` those that open only in the
                               desktop app, with the reasons
    OUT/<dataset>/<page>.json  the slides of one page, with what is known
    OUT/<dataset>/all.tsv      every slide in short, for the page's filters:
                               stain and organ as published, stains and
                               organs as shared terms with | between
    OUT/<dataset>/facets.json  the filters' values: [value, slides], most first
    OUT/<dataset>/scans.json   the scans of the slides' patients that may be
                               offered: patient -> [[series, kind, name, body
                               part, images], ...]
    OUT/outlines/sets.json     who published outlines on the catalog's scans
    OUT/outlines/<xx>.json     scan -> [[series, set, how it was made, title],
                               ...], by the first two digits of the scan's id
    OUT/images/<xx>.json       image id -> [dataset, page, address], by the
                               id's first two digits

Only slides under CC0 or CC BY that are kept in a public bucket open here
(docs/view-only.md, "The catalog"), and the Xenium and Visium HD runs in
../xenium.tsv and ../visium-hd.tsv, which scripts/prepare-xenium.mjs prepares.
A head scan can show a face, so only the scans in ../scans.tsv are offered
(scripts/make-scan-list.py at the top of the repository). An image id is missing
here exactly when the site must not serve it.

Needs Python 3.11 and nothing else.
"""

import argparse
import collections
import hashlib
import json
import re
import sys
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
from filter_terms import terms

ROOT = Path(__file__).resolve().parents[3] / "catalog"
SCANS = Path(__file__).resolve().parents[1] / "scans.tsv"
RUNS = (
    Path(__file__).resolve().parents[1] / "xenium.tsv",
    Path(__file__).resolve().parents[1] / "visium-hd.tsv",
)
# Slides per page; a page is also what the viewer's strip shows.
PAGE = 60
# Licences that let anyone show the slides with credit.
OPEN = re.compile(r"CC0-1\.0|CC-BY-\d\.\d")
# Files the apps read in parts (crates/patina-catalog/src/lib.rs, `streams`).
STREAMS = (".tif", ".tiff", ".svs", ".btf", ".tf8", ".ndpi")
# Table columns that say something about a slide, with their labels.
FIELDS = {
    "stain": "Stain",
    "organ": "Organ",
    "dataset": "Label",
    "fixative": "Fixative",
    "embedding": "Embedding",
    "objective": "Objective",
    "mpp": "Microns per pixel",
}


def read_tsv(path):
    lines = [l for l in path.read_text().splitlines() if l.strip() and not l.startswith("#")]
    names = lines[0].split("\t")
    return [dict(zip(names, l.split("\t"))) for l in lines[1:]]


def slides(entry):
    """The entry's slides, as dicts with `uri`, `case`, `slide`, FIELDS and,
    where the publisher drew on some, `marks`."""
    source = entry["source"]
    if source["adapter"] == "idc":
        default = source.get("bucket") or "idc-open-data"
        for r in read_tsv(ROOT / "tables" / source["table"]):
            if r.get("modality", "") in ("", "Slide"):
                yield r | {"uri": f"s3://{r.get('bucket') or default}/{r['series']}/"}
        return
    lock = ROOT / "locks" / f"{entry['id']}@{entry['version']}.lock.tsv"
    if not lock.exists():
        raise SystemExit(f"{entry['id']} has no lock: patina catalog resolve {entry['id']} -o {lock}")
    rows = read_tsv(lock)
    drawn = {(r["case"], r["slide"]): r["url"] for r in rows if r["role"] == "annotation"}
    for r in rows:
        # The rest are masks, outlines and files that must be downloaded.
        if r["role"] == "slide" and r["action"] == "stream":
            outlines = drawn.get((r["case"], r["slide"]))
            yield r | {"uri": r["url"], "marks": "Tumour outlines" if outlines else "", "outlines": outlines}


def runs(entry, prepared):
    """The entry's Xenium or Visium HD runs that were prepared for the site,
    in the shape of `slides`. The others open only where a run can be
    downloaded whole."""
    for r in read_tsv(ROOT / "tables" / entry["source"]["table"]):
        if r["series"] in prepared:
            yield r | {"uri": r["url"], "marks": "Cells and genes"}


def scans(entry, cases, offered):
    """The offered scans of the patients in `cases`, by patient, in the
    table's order: by study date, then as they were taken."""
    out = {}
    if entry["source"]["adapter"] == "idc" and offered:
        for r in read_tsv(ROOT / "tables" / entry["source"]["table"]):
            if r["series"] in offered and r["case"] in cases:
                # Last, where it is not in the archive's first bucket, which one.
                second = ["idc-2"] if r.get("bucket") == "idc-open-data-two" else []
                out.setdefault(r["case"], []).append([r["series"], r["modality"], r["slide"], r["organ"], int(r["images"] or 0), *second])
    return out


def outline_layer(entry):
    """What src/outlines.js needs to draw the entry's outlines as the apps
    do (crates/patina-catalog/src/layers.rs, `Layer::features`), or None. The
    site can't read those in another archive (a layer with a table) yet."""
    layer = next((l for l in entry.get("layers", []) if l["format"] == "asap-xml" and not l.get("table")), None)
    if not layer:
        return None
    tag = f"{entry['id']}/{layer['id']}"
    licence = layer.get("licence") or entry["licence"]
    dataset = f"{entry['title']} {entry['version']}"
    known = {l["id"]: l for l in tomllib.loads((ROOT / "lists/labels.toml").read_text())["labels"]}
    mapping = ROOT / "mappings" / f"{entry['id']}.toml"
    classes = {}
    for row in tomllib.loads(mapping.read_text()).get("labels", []) if mapping.exists() else []:
        if row["layer"] != layer["id"]:
            continue
        l = known[row["label"]]
        stamp = {"published": row["source"], "kind": l["kind"]}
        if l.get("term"):
            stamp |= {"system": l["system"], "term": l["term"], "code": l["code"], "fit": row["fit"]}
        classes[row["source"]] = {
            "name": l["label"],
            "color": list(bytes.fromhex(l["color"])),
            "cell": l["kind"] in ("cell", "spot"),
            "stamp": stamp,
        }
    return {
        "prefix": f"catalog-{entry['id']}-{layer['id']}",
        "classes": classes,
        "properties": {
            "objectType": "annotation",
            "isLocked": True,
            "catalogLayer": tag,
            "catalogInfo": {
                "title": layer["title"],
                "maker": layer["maker"],
                "description": layer.get("description", ""),
                "method": layer.get("method", ""),
                "licence": licence,
                "citation": layer.get("citation") or entry.get("citation", ""),
                "homepage": entry.get("homepage", ""),
                "dataset": dataset,
            },
            "patina": {"author": layer["maker"], "description": f"{layer['title']} from {dataset} ({licence})"},
        },
    }


def away(entry):
    """What the catalog says of a dataset whose slides don't open on the site.
    `needs` is "download" when a slide has to be copied to a disk first, else
    "app": the desktop app streams it (crates/patina-catalog/src/search.rs,
    `loads`). `why` says what keeps it off the site."""
    adapter = entry["source"]["adapter"]
    slide_rules = [f for f in entry.get("files", []) if f["role"] == "slide"]
    streams = any(f["action"] == "stream" if f.get("action") else f["match"].lower().endswith(STREAMS) for f in slide_rules)
    why = []
    if adapter in ("zip", "aspera", "xenium", "visium-hd"):
        why.append(adapter)
    elif adapter not in ("s3", "idc"):
        why.append("archive")
    if "-NC-" in entry["licence"]:
        why.append("non-commercial")
    elif entry["licence"] == "NOASSERTION":
        why.append("no-licence")
    elif not OPEN.fullmatch(entry["licence"]):
        why.append("licence")
    if entry.get("terms") == "login":
        why.append("account")
    return about(entry) | {"slides": entry["slides"], "bytes": entry.get("size_bytes", 0), "needs": "app" if streams else "download", "why": why}


def about(entry):
    """What a dataset is, for its card and its page."""
    return {
        "id": entry["id"],
        "title": entry["title"],
        "description": entry.get("description", ""),
        "homepage": entry.get("homepage", ""),
        "citation": entry.get("citation", ""),
        "licence": entry["licence"],
        "organs": entry.get("organs", []),
        "stains": entry.get("stains", []),
        # The same in the filter's words: methods, not each antibody.
        "methods": list(dict.fromkeys(t for s in entry.get("stains", []) for t in terms("stains", s) if ": " not in t)),
        # What the slides are, and the scans the same patients have.
        "modalities": entry.get("modalities", []),
        "contents": entry.get("contents", []),
    }


def ranked(counter):
    """Most first, then by name, as web-shell/src/lib/facets.js sorts them, so
    that the first pick moves nothing."""
    return sorted(counter.items(), key=lambda x: (-x[1], x[0]))


def https(uri):
    """A public bucket's object by its web address. The bucket's own name is
    enough: S3 answers for any region, some with a redirect."""
    bucket, key = uri.removeprefix("s3://").split("/", 1)
    return f"https://{bucket}.s3.amazonaws.com/{key}"


def image_id(uri):
    """As patina-server's image_id."""
    return hashlib.sha256(uri.encode()).hexdigest()[:20]


def write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False, separators=(",", ":")))


def scan_outlines(out):
    """The outlines published for the catalog's scans, as patina-catalog's
    outlines.rs lists them: those that may be shown with credit."""
    sets = tomllib.loads((ROOT / "lists" / "outline-sets.toml").read_text())["set"]
    sets = {s.pop("id"): s for s in sets if re.fullmatch(r"CC0 1\.0|CC BY \d\.\d", s["licence"])}
    shards = {f"{i:02x}": {} for i in range(256)}
    for r in read_tsv(ROOT / "tables" / "scan-outlines.tsv"):
        if r["set"] in sets:
            row = [r["series"], r["set"], r["made"]] + ([r["title"]] if r["title"] else [])
            shards[r["scan"][:2]].setdefault(r["scan"], []).append(row)
    write(out / "outlines" / "sets.json", sets)
    for name, shard in shards.items():
        write(out / "outlines" / f"{name}.json", shard)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out", type=Path)
    ap.add_argument("--uris", type=Path, help="also write every slide's address here, one per line, but no Xenium runs")
    args = ap.parse_args()

    datasets, elsewhere, images, uris = [], [], {}, []
    offered = collections.defaultdict(set)
    for r in read_tsv(SCANS):
        offered[r["dataset"]].add(r["series"])
    prepared = collections.defaultdict(set)
    for run_list in RUNS:
        if run_list.exists():
            for r in read_tsv(run_list):
                prepared[r["dataset"]].add(r["series"])
    for path in sorted(ROOT.glob("*.toml")):
        entry = tomllib.loads(path.read_text())
        if not entry.get("slides"):
            continue
        if not OPEN.fullmatch(entry["licence"]):
            elsewhere.append(away(entry))
            continue
        # Zenodo and other archives limit how often a file may be read, which
        # a public site would use up; and the server reads only buckets.
        # A Xenium or Visium HD run is prepared beforehand, all of it.
        ready = prepared[entry["id"]] if entry["source"]["adapter"] in ("xenium", "visium-hd") else None
        if entry["source"]["adapter"] not in ("s3", "idc") and not ready:
            elsewhere.append(away(entry))
            continue
        stain = (entry.get("stains") or [""])[0]
        rows, seen = [], set()
        for s in runs(entry, ready) if ready else slides(entry):
            image = image_id(s["uri"])
            if image in seen:
                continue
            seen.add(image)
            s["stain"] = s.get("stain") or stain
            rows.append((image, s))
        if ready and len(rows) != len(ready):
            raise SystemExit(f"prepared run list names runs that {entry['id']} does not have")
        rows.sort(key=lambda r: (r[1]["case"], r[1]["slide"], r[0]))
        base = args.out / entry["id"]
        layer = outline_layer(entry)
        if layer:
            write(base / "outlines.json", layer)
        scanned = scans(entry, {s["case"] for _, s in rows}, offered[entry["id"]])
        if scanned:
            write(base / "scans.json", scanned)
        # The kinds of scan each patient has, CT first.
        kinds = {case: sorted({x[1] for x in found}) for case, found in scanned.items()}
        short = ["image\tcase\tslide\tstain\torgan\tmarks\tscans\tstains\torgans"]
        counts = {f: collections.Counter() for f in ("stain", "organ", "marks")}
        with_scans = collections.Counter()
        for at in range(0, len(rows), PAGE):
            page = []
            for image, s in rows[at : at + PAGE]:
                # A slide shared by two datasets belongs to the first.
                images.setdefault(image, [entry["id"], at // PAGE, s["uri"]])
                has = kinds.get(s["case"], [])
                # What the filters offer (catalog/lists/filters.toml).
                found = {
                    "stain": terms("stains", s["stain"]),
                    "organ": terms("organs", s.get("organ", "")),
                    "marks": [s["marks"]] if s.get("marks") else [],
                }
                with_scans.update(has)
                page.append(({"outlines": https(s["outlines"])} if layer and s.get("outlines") else {}) | ({"scans": has} if has else {}) | {
                    "image": image,
                    "name": s["slide"] or s["case"] or image,
                    "case": s["case"],
                    "fields": {label: s[f] for f, label in FIELDS.items() if s.get(f)},
                })
                if not ready:
                    uris.append(s["uri"])
                short.append("\t".join([image, s["case"], s["slide"], s["stain"], s.get("organ", ""), s.get("marks", ""), ",".join(has), "|".join(found["stain"]), "|".join(found["organ"])]))
                for f, c in counts.items():
                    c.update(found[f])
            write(base / f"{at // PAGE}.json", page)
        write(base / "facets.json", {f: ranked(c) for f, c in (counts | {"scans": with_scans}).items()})
        (base / "all.tsv").write_text("\n".join(short) + "\n")
        datasets.append(about(entry) | {
            "description": (f"{len(rows)} of these {entry['slides']} runs open here. " if ready else "") + entry.get("description", ""),
            # Each antibody and probe on the slides, for the search box.
            "targets": sorted({t for _, r in rows for t in terms("stains", r["stain"]) if ": " in t}),
            # What its card says and no slide does: a filter by it would show none.
            "not_on_slides": [v for f, key in (("organ", "organs"), ("stain", "methods")) for v in about(entry)[key] if v not in counts[f]],
            # Of those scans, the kinds this site offers, and who for.
            "scans": sorted(with_scans),
            "scanned": len(scanned),
            "slides": len(rows),
            "pages": (len(rows) + PAGE - 1) // PAGE,
        })
        if ready:
            prepared.pop(entry["id"], None)
    unknown = sorted(k for k, v in prepared.items() if v)
    if unknown:
        raise SystemExit(f"prepared run list names unknown or non-open dataset(s): {', '.join(unknown)}")
    shards = {f"{i:02x}": {} for i in range(256)}
    for image, where in images.items():
        shards[image[:2]][image] = where
    for name, shard in shards.items():
        write(args.out / "images" / f"{name}.json", shard)
    scan_outlines(args.out)
    write(args.out / "datasets.json", {"page": PAGE, "slides": len(images), "datasets": datasets, "elsewhere": elsewhere})
    if args.uris:
        args.uris.write_text("\n".join(dict.fromkeys(uris)) + "\n")
    print(f"{len(images)} slides in {len(datasets)} datasets, and {len(elsewhere)} datasets to open in the desktop app")


if __name__ == "__main__":
    main()
