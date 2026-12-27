#!/usr/bin/env python3
"""Write which scans the public site may offer: deploy/cloudflare/scans.tsv.

    pip install duckdb idc-index-data==26.0.0
    python3 scripts/make-scan-list.py

A head scan can show a face, so the site offers only scans of the body below
the neck (docs/view-only.md, "Scans of the catalog's patients"). A stated body
part is not enough: whole-body PET is often filed under one organ. A CT or MR
series is listed when all of this holds:

- it is in the catalog's table of a dataset the site shows, and its patient has
  a slide there;
- its body part is one of BELOW;
- nothing in its study is a PET or a nuclear medicine scan, is of the head or
  neck, or has a name that hints at one (HEAD);
- the browser can read how its pixels are stored (PLAIN);
- a CT is axial, and no longer than MOST_MM, which a trunk fits in.

PET, and the CT that comes with it, is listed only if someone looked at the
series and wrote it in scripts/pet-seen.tsv: of 102 public visits looked at,
the CT of 65 showed a whole face.

To check the result, look at the topmost slice of a sample. A chest CT may
start at the chin; none should show more of a face than that.
"""

import re
import sys
import tomllib
import urllib.request
from pathlib import Path

import duckdb
import idc_index_data

VERSION = idc_index_data.__version__
ARTIFACTS = f"https://storage.googleapis.com/idc-index-data-artifacts/{VERSION}/release_artifacts"
ROOT = Path(__file__).resolve().parent.parent
CACHE = Path("/tmp/idc-tables")
SEEN = ROOT / "scripts/pet-seen.tsv"
OUT = ROOT / "deploy/cloudflare/scans.tsv"

OPEN = re.compile(r"CC0-1\.0|CC-BY-\d\.\d")
# BodyPartExamined as the scanners write it.
BELOW = set(
    "abdomen abdomenpelvis adrenal bladder breast cervix chest chestabdomen chestabdpelvis colon esophagus "
    "extremity foot hip kidney leg liver lowerlimb lspine lsspine lung ovary pancreas pelvis prostate rectum "
    "shoulder stomach thorax tlspine tspine uterus".split()
)
ABOVE = set("brain cspine head headneck neck neckchest neckchestabdomen neckchestabdpelv skull wholebody".split())
HEAD = re.compile(
    r"head|brain|neck|skull|crani|\bfac(e|ial)|orbit|sinus|\biac|pituit|jaw|dental|mandib|maxil|cerv(?!ix)|c-?spine"
    r"|thyroid|larynx|carotid|\bcow\b|stroke|neuro|\bent\b|h ?& ?n|\bhn\b|whole|\bw\.?b\b|total body|\bpet|ct ?ac\b"
    r"|ctac|fdg|eyes|vertex|\bgbm",
    re.I,
)
# Positioning images and projections: not worth adding.
NOT_A_STACK = re.compile(r"scout|topo|local|survey|\bmip", re.I)
PLAIN = {"Explicit VR Little Endian", "Implicit VR Little Endian", "Explicit VR Big Endian"}
MOST_MM = 780


def index(name):
    p = CACHE / f"{VERSION}-{name}.parquet"
    if not p.exists():
        CACHE.mkdir(exist_ok=True)
        urllib.request.urlretrieve(f"{ARTIFACTS}/{name}.parquet", p)
    return p


def table(path):
    lines = [l for l in path.read_text().splitlines() if not l.startswith("#")]
    names = lines[0].split("\t")
    return [dict(zip(names, l.split("\t"))) for l in lines[1:]]


def number(v):
    try:
        return float(v)
    except (TypeError, ValueError):
        return 0.0


def trunk_at_most(r):
    """Whether a CT is a stack of axial slices no longer than a trunk."""
    way, step = r["way"], number(r["spacing"]) or number(r["thickness"])
    return bool(way and step) and abs(way[2]) < 0.5 and abs(way[5]) < 0.5 and r["images"] * step <= MOST_MM


def main():
    offered = {}  # collection -> (dataset, its series that may be offered)
    for path in sorted((ROOT / "catalog").glob("*.toml")):
        e = tomllib.loads(path.read_text())
        source = e["source"]
        if source["adapter"] != "idc" or not (e.get("slides") and e.get("scans")) or not OPEN.fullmatch(e["licence"]):
            continue
        rows = table(ROOT / "catalog/tables" / source["table"])
        cases = {r["case"] for r in rows if r["modality"] == "Slide"}
        home = source.get("bucket") or "idc-open-data"
        offered[source["collection"]] = (e["id"], {
            r["series"] for r in rows
            if r["modality"] in ("CT", "MR", "PET") and r["case"] in cases and (r.get("bucket") or home) == "idc-open-data"
        })
    q = duckdb.connect().execute(
        f"""select i.collection_id collection, i.crdc_series_uuid series, i.StudyInstanceUID study, i.Modality modality,
                   lower(coalesce(i.BodyPartExamined, '')) part, coalesce(i.SeriesDescription, '') name,
                   coalesce(i.StudyDescription, '') of_study, i.instanceCount images, i.transfer_syntax_name stored,
                   g.ImageOrientationPatient way, g.slice_spacing_mm spacing, c.SliceThickness thickness
            from '{idc_index_data.IDC_INDEX_PARQUET_FILEPATH}' i
            left join '{index("volume_geometry_index")}' g using (SeriesInstanceUID)
            left join '{index("ct_index")}' c using (SeriesInstanceUID)
            where i.collection_id in ({",".join("?" * len(offered))})""", list(offered))
    names = [d[0] for d in q.description]
    rows = [dict(zip(names, r)) for r in q.fetchall()]
    faces = {
        r["study"] for r in rows
        if r["modality"] in ("PT", "NM") or r["part"] in ABOVE or HEAD.search(f"{r['name']} {r['of_study']}")
    }
    seen = {r["series"] for r in table(SEEN)}
    kept = sorted(
        (offered[r["collection"]][0], r["series"]) for r in rows
        if r["series"] in offered[r["collection"]][1]
        and not NOT_A_STACK.search(r["name"])
        and r["stored"] in PLAIN
        and (r["series"] in seen or (
            r["modality"] != "PT"
            and r["part"] in BELOW
            and r["study"] not in faces
            and (r["modality"] == "MR" or trunk_at_most(r))
        ))
    )
    OUT.write_text(
        f"# Scans the site may offer, by scripts/make-scan-list.py from idc-index-data {VERSION}: do not edit.\n"
        "dataset\tseries\n" + "".join(f"{d}\t{s}\n" for d, s in kept)
    )
    print(f"{len(kept)} series of {len({d for d, _ in kept})} datasets")


if __name__ == "__main__":
    sys.exit(main())
