#!/usr/bin/env python3
"""Write the slide lists behind the view-only site's catalog pages.

    python3 deploy/cloudflare/scripts/catalog.py OUT [--uris FILE]

Reads the data catalog (catalog/*.toml with its tables and locks) and writes
static files the Worker (src/catalog.js), the web shell and the warm-up
(scripts/warm-catalog.mjs) read:

    OUT/datasets.json          the datasets that may be shown, with credits
    OUT/<dataset>/<page>.json  the slides of one page, with what is known
    OUT/<dataset>/all.tsv      every slide in short, for the page's filter
    OUT/images/<xx>.json       image id -> [dataset, page, address], by the
                               id's first two digits

Only slides under CC0 or CC BY are listed (docs/view-only.md, "The
catalog"). Scans are not: a head scan can show a face. An image id is
missing here exactly when the site must not serve it.

Needs Python 3.11 and nothing else.
"""

import argparse
import hashlib
import json
import re
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3] / "catalog"
# Slides per page; a page is also what the viewer's strip shows.
PAGE = 60
# Licences that let anyone show the slides with credit.
OPEN = re.compile(r"CC0-1\.0|CC-BY-\d\.\d")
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
    """The entry's slides, as dicts with `uri`, `case`, `slide` and FIELDS."""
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
    for r in read_tsv(lock):
        # The rest are masks, outlines and files that must be downloaded.
        if r["role"] == "slide" and r["action"] == "stream":
            yield r | {"uri": r["url"]}


def image_id(uri):
    """As patina-server's image_id."""
    return hashlib.sha256(uri.encode()).hexdigest()[:20]


def write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False, separators=(",", ":")))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out", type=Path)
    ap.add_argument("--uris", type=Path, help="also write every slide's address here, one per line")
    args = ap.parse_args()

    datasets, images, uris = [], {}, []
    for path in sorted(ROOT.glob("*.toml")):
        entry = tomllib.loads(path.read_text())
        if not entry.get("slides") or not OPEN.fullmatch(entry["licence"]):
            continue
        stain = (entry.get("stains") or [""])[0]
        rows, seen = [], set()
        for s in slides(entry):
            image = image_id(s["uri"])
            if image in seen:
                continue
            seen.add(image)
            s["stain"] = s.get("stain") or stain
            rows.append((image, s))
        rows.sort(key=lambda r: (r[1]["case"], r[1]["slide"], r[0]))
        base = args.out / entry["id"]
        short = ["image\tcase\tslide\tstain\torgan"]
        for at in range(0, len(rows), PAGE):
            page = []
            for image, s in rows[at : at + PAGE]:
                # A slide shared by two datasets belongs to the first.
                images.setdefault(image, [entry["id"], at // PAGE, s["uri"]])
                page.append({
                    "image": image,
                    "name": s["slide"] or s["case"] or image,
                    "case": s["case"],
                    "fields": {label: s[f] for f, label in FIELDS.items() if s.get(f)},
                })
                uris.append(s["uri"])
                short.append("\t".join([image, s["case"], s["slide"], s["stain"], s.get("organ", "")]))
            write(base / f"{at // PAGE}.json", page)
        (base / "all.tsv").write_text("\n".join(short) + "\n")
        datasets.append({
            "id": entry["id"],
            "title": entry["title"],
            "description": entry.get("description", ""),
            "homepage": entry.get("homepage", ""),
            "citation": entry.get("citation", ""),
            "licence": entry["licence"],
            "organs": entry.get("organs", []),
            "stains": entry.get("stains", []),
            "slides": len(rows),
            "pages": (len(rows) + PAGE - 1) // PAGE,
        })
    shards = {f"{i:02x}": {} for i in range(256)}
    for image, where in images.items():
        shards[image[:2]][image] = where
    for name, shard in shards.items():
        write(args.out / "images" / f"{name}.json", shard)
    write(args.out / "datasets.json", {"page": PAGE, "slides": len(images), "datasets": datasets})
    if args.uris:
        args.uris.write_text("\n".join(dict.fromkeys(uris)) + "\n")
    print(f"{len(images)} slides in {len(datasets)} datasets")


if __name__ == "__main__":
    main()
