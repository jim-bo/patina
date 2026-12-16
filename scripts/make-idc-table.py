#!/usr/bin/env python3
"""Write a catalog slide table for one IDC slide-microscopy collection.

    pip install duckdb idc-index-data
    python3 scripts/make-idc-table.py cptac_ov catalog/tables/cptac-ov.tsv

One row per DICOM series (one slide): its folder in s3://idc-open-data, the
patient (case), the slide's container id, its exact size (the folder is
listed, so the lock's size check holds), and what IDC's sm_index says about
the specimen. The table is the source of the entry's lock and of the slide
filters on its dataset page.
"""

import concurrent.futures
import re
import sys
import urllib.request
from pathlib import Path

import duckdb
import idc_index_data

VERSION = idc_index_data.__version__
SM_URL = (
    "https://storage.googleapis.com/idc-index-data-artifacts/"
    f"{VERSION}/release_artifacts/sm_index.parquet"
)
COLUMNS = [
    "series", "case", "slide", "size", "dataset", "stain", "organ",
    "fixative", "embedding", "objective", "mpp", "width", "height", "series_uid",
]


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


def clean(v):
    if v is None:
        return ""
    if isinstance(v, list):
        v = ", ".join(x for x in v if x and x != "None used")
    return str(v).replace("\t", " ").replace("\n", " ")


def main():
    collection, out = sys.argv[1], Path(sys.argv[2])
    sm = Path("/tmp/sm_index.parquet")
    if not sm.exists():
        urllib.request.urlretrieve(SM_URL, sm)
    idx = Path(idc_index_data.IDC_INDEX_PARQUET_FILEPATH)
    rows = duckdb.connect().sql(f"""
        select i.crdc_series_uuid, i.PatientID, s.ContainerIdentifier,
               s.staining_usingSubstance_CodeMeaning, s.primaryAnatomicStructure_CodeMeaning,
               s.tissueFixative_CodeMeaning, s.embeddingMedium_CodeMeaning,
               s.ObjectiveLensPower, s.min_PixelSpacing_2sf,
               s.max_TotalPixelMatrixColumns, s.max_TotalPixelMatrixRows, i.SeriesInstanceUID
        from '{idx}' i join '{sm}' s using (SeriesInstanceUID)
        where i.collection_id = '{collection}' and i.Modality = 'SM'
        order by i.PatientID, s.ContainerIdentifier, i.crdc_series_uuid
    """).fetchall()
    with concurrent.futures.ThreadPoolExecutor(16) as ex:
        sizes = list(ex.map(folder_size, [r[0] for r in rows]))
    with out.open("w") as f:
        f.write(f"# IDC collection {collection}, idc-index-data {VERSION}\n")
        f.write("\t".join(COLUMNS) + "\n")
        for r, size in zip(rows, sizes):
            stain = clean(r[3])
            if "hematoxylin" in stain and "eosin" in stain:
                stain = "H&E"
            mpp = f"{r[8] * 1000:.4g}" if r[8] else ""
            vals = [r[0], r[1], r[2] or r[0], str(size), "", stain, clean(r[4]).lower(),
                    clean(r[5]), clean(r[6]), clean(r[7]), mpp, clean(r[9]), clean(r[10]), r[11]]
            f.write("\t".join(vals) + "\n")
    print(f"{out}: {len(rows)} slides, {sum(sizes) / 1e9:.1f} GB")


if __name__ == "__main__":
    import urllib.parse  # noqa: F401
    main()
