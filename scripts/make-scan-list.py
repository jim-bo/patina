#!/usr/bin/env python3
"""Write which scans the public site may offer: deploy/cloudflare/scans.tsv.

    pip install duckdb idc-index-data==26.0.0
    python3 scripts/make-scan-list.py

The site offers a scan if anyone can get it without an approval step
(docs/view-only.md, "Scans of the catalog's patients"). A CT, MR or PET series
is listed when all of this holds:

- it is in the catalog's table of a dataset the site shows, and its patient has
  a slide there;
- its own licence is an open one (OPEN), and its files are in one of the
  archive's buckets for those (BUCKETS), which need no account;
- it is a stack of images, not a positioning image, a projection or a PET
  without attenuation correction (NOT_A_STACK, UNCORRECTED), and a CT is axial;
- the browser can read how its pixels are stored (PLAIN).

Data that needs an approval, such as dbGaP's, is never in that archive. The
list does include scans in which a face can be seen.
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
OUT = ROOT / "deploy/cloudflare/scans.tsv"

OPEN = re.compile(r"CC0-1\.0|CC-BY-\d\.\d")
BUCKETS = ("idc-open-data", "idc-open-data-two")
# Positioning images and projections: not worth adding.
NOT_A_STACK = re.compile(r"scout|topo|local|survey|\bmip|(?<!back)projection", re.I)
# PET without attenuation correction, beside the corrected one.
UNCORRECTED = re.compile(r"uncorrect|transmission|(?<![a-z])no?_?ac(?![a-z])|^nc$", re.I)
PLAIN = {"Explicit VR Little Endian", "Implicit VR Little Endian", "Explicit VR Big Endian"}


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


def axial(way):
    return bool(way) and abs(way[2]) < 0.5 and abs(way[5]) < 0.5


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
            if r["modality"] in ("CT", "MR", "PET") and r["case"] in cases and (r.get("bucket") or home) in BUCKETS
        })
    q = duckdb.connect().execute(
        f"""select i.collection_id collection, i.crdc_series_uuid series, i.Modality modality,
                   coalesce(i.SeriesDescription, '') name, i.transfer_syntax_name stored,
                   i.license_short_name licence, i.aws_bucket bucket, g.ImageOrientationPatient way
            from '{idc_index_data.IDC_INDEX_PARQUET_FILEPATH}' i
            left join '{index("volume_geometry_index")}' g using (SeriesInstanceUID)
            where i.collection_id in ({",".join("?" * len(offered))})""", list(offered))
    names = [d[0] for d in q.description]
    kept = sorted(
        (offered[r["collection"]][0], r["series"]) for r in (dict(zip(names, r)) for r in q.fetchall())
        if r["series"] in offered[r["collection"]][1]
        and OPEN.fullmatch(r["licence"].replace(" ", "-"))
        and r["bucket"] in BUCKETS
        and not NOT_A_STACK.search(r["name"])
        and not (r["modality"] == "PT" and UNCORRECTED.search(r["name"]))
        and r["stored"] in PLAIN
        and (r["modality"] != "CT" or axial(r["way"]))
    )
    OUT.write_text(
        f"# Scans the site may offer, by scripts/make-scan-list.py from idc-index-data {VERSION}: do not edit.\n"
        "dataset\tseries\n" + "".join(f"{d}\t{s}\n" for d, s in kept)
    )
    print(f"{len(kept)} series of {len({d for d, _ in kept})} datasets")


if __name__ == "__main__":
    sys.exit(main())
