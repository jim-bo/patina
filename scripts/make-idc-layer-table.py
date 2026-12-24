#!/usr/bin/env python3
"""Write a catalog layer table: IDC annotation series for one collection,
matched to the slides of a catalog entry by slide barcode.

    pip install duckdb idc-index-data
    python3 scripts/make-idc-layer-table.py tcga_uvm pan_cancer_nuclei_seg_dicom \
        catalog/tables/tcga-uvm-nuclei.tsv

Annotations a collection came with belong to no analysis result: give "-" for
it, and the series description when the collection has several kinds:

    python3 scripts/make-idc-layer-table.py bonemarrowwsi_pediatricleukemia - \
        catalog/tables/bonemarrowwsi-pediatricleukemia-regions.tsv \
        "Monolayer regions of interest for cell classification"

One row per DICOM annotation (ANN) series: its folder in s3://idc-open-data
(`series`), the patient (`case`), the slide's container id (`slide`, which is
the GDC slide barcode, so it matches the TCGA entries' slide names), the
folder's exact size, how many annotations it holds, and the IDC copy of the
slide the annotations were drawn on (`image_series`, `width`, `height`). IDC
converted the GDC SVS files to DICOM without resampling, so the annotations'
pixel coordinates are the SVS level-0 pixels; `width` and `height` let
Patina check that before it adds them.

`check` is what the makers of the Pan-Cancer nuclei found when they looked at
each slide's outlines, from the list they publish with them: `passed`,
`failed`, or `unchecked` for the four cancers they did not check slide by slide
(COAD, READ, STAD, UVM). Empty for another analysis result.
"""

import concurrent.futures
import re
import sys
import urllib.parse
import urllib.request
from pathlib import Path

import duckdb
import idc_index_data

VERSION = idc_index_data.__version__
BASE = (
    "https://storage.googleapis.com/idc-index-data-artifacts/"
    f"{VERSION}/release_artifacts/"
)
COLUMNS = [
    "series", "case", "slide", "size", "annotations", "graphic",
    "image_series", "width", "height", "check",
]
# The makers' own check of each slide, by GDC file name (Hou et al., Scientific
# Data 2020, "List of histopathology slides").
CHECKS = (
    "https://www.cancerimagingarchive.net/wp-content/uploads/"
    "list_of_verified_wsis.txt"
)


def folder_size(uuid):
    total, token = 0, None
    while True:
        url = f"https://idc-open-data.s3.amazonaws.com/?list-type=2&prefix={uuid}/"
        if token:
            url += "&continuation-token=" + urllib.parse.quote(token, safe="")
        body = urllib.request.urlopen(url, timeout=60).read().decode()
        total += sum(int(s) for s in re.findall(r"<Size>(\d+)</Size>", body))
        m = re.search(r"<NextContinuationToken>([^<]+)</NextContinuationToken>", body)
        if not m:
            return total
        token = m.group(1)


def artifact(name):
    path = Path("/tmp") / f"{VERSION}-{name}"
    if not path.exists():
        urllib.request.urlretrieve(BASE + name, path)
    return path


def checks(result):
    """Slide barcode: `passed` or `failed`."""
    if result != "pan_cancer_nuclei_seg_dicom":
        return None
    path = Path("/tmp") / "pan-cancer-nuclei-checks.txt"
    if not path.exists():
        # The site turns away Python's own user agent.
        ask = urllib.request.Request(CHECKS, headers={"User-Agent": "Mozilla/5.0"})
        path.write_bytes(urllib.request.urlopen(ask, timeout=60).read())
    out = {}
    for line in path.read_text().splitlines()[1:]:
        _, name, found = line.split(",")
        out[name.split(".")[0]] = "failed" if "failed" in found else "passed"
    return out


def main():
    collection, result, out = sys.argv[1], sys.argv[2], Path(sys.argv[3])
    kind = sys.argv[4] if len(sys.argv) > 4 else None
    sm, ann, groups = (
        artifact("sm_index.parquet"),
        artifact("ann_index.parquet"),
        artifact("ann_group_index.parquet"),
    )
    idx = Path(idc_index_data.IDC_INDEX_PARQUET_FILEPATH)
    rows = duckdb.connect().sql(f"""
        select i.crdc_series_uuid, i.PatientID, s.ContainerIdentifier,
               sum(g.NumberOfAnnotations), string_agg(distinct g.GraphicType, ','),
               im.crdc_series_uuid,
               s.max_TotalPixelMatrixColumns, s.max_TotalPixelMatrixRows
        from '{idx}' i
        join '{ann}' a on a.SeriesInstanceUID = i.SeriesInstanceUID
        join '{groups}' g on g.SeriesInstanceUID = i.SeriesInstanceUID
        join '{sm}' s on s.SeriesInstanceUID = a.referenced_SeriesInstanceUID
        join '{idx}' im on im.SeriesInstanceUID = a.referenced_SeriesInstanceUID
        where i.collection_id = '{collection}' and i.Modality = 'ANN'
          and i.analysis_result_id is not distinct from $result
          and ($kind is null or i.SeriesDescription = $kind)
        group by all
        order by i.PatientID, s.ContainerIdentifier, i.crdc_series_uuid
    """, params={"result": None if result == "-" else result, "kind": kind}).fetchall()
    with concurrent.futures.ThreadPoolExecutor(16) as ex:
        sizes = list(ex.map(folder_size, [r[0] for r in rows]))
    checked = checks(result)
    with out.open("w") as f:
        f.write(
            f"# IDC collection {collection}, "
            + (f"analysis result {result}, " if result != "-" else f"{kind}, ")
            + f"idc-index-data {VERSION}\n"
        )
        f.write("\t".join(COLUMNS) + "\n")
        for r, size in zip(rows, sizes):
            f.write("\t".join(str(v) for v in [
                r[0], r[1], r[2], size, r[3], r[4], r[5], r[6], r[7],
                "" if checked is None else checked.get(r[2], "unchecked"),
            ]) + "\n")
    print(f"{len(rows)} series, {sum(sizes):,} bytes -> {out}")


if __name__ == "__main__":
    main()
