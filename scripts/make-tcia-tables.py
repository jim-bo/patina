#!/usr/bin/env python3
"""Make the slide tables of the Cancer Imaging Archive's Aspera datasets.

    scripts/tcia-files.py sln-breast ... > files.tsv
    scripts/make-tcia-tables.py files.tsv

Reads what scripts/tcia-files.py listed and the archive's own spreadsheets,
which say what patient a slide is from, and writes catalog/tables/<entry>.tsv
for each set in `SETS`. Puts the number of slides and their size in the
entry, catalog/<entry>.toml, too. Needs openpyxl.
"""

import csv
import io
import re
import sys
import urllib.request
from pathlib import Path

CATALOG = Path(__file__).resolve().parent.parent / "catalog"
UPLOADS = "https://www.cancerimagingarchive.net/wp-content/uploads/"


def sheet(name, title=None):
    """A spreadsheet of the archive's, as rows by column name."""
    req = urllib.request.Request(UPLOADS + name, headers={"User-Agent": "patina-catalog"})
    data = urllib.request.urlopen(req, timeout=60).read()
    if name.endswith(".csv"):
        return list(csv.DictReader(io.StringIO(data.decode("utf-8-sig"))))
    import openpyxl

    book = openpyxl.load_workbook(io.BytesIO(data), read_only=True, data_only=True)
    rows = (book[title] if title else book.worksheets[0]).iter_rows(values_only=True)
    head = [str(c or "").strip() for c in next(rows)]
    return [{h: str(c if c is not None else "").strip() for h, c in zip(head, r)} for r in rows]


def stem(path):
    return path.rsplit("/", 1)[1].rsplit(".", 1)[0]


# Each takes a path and gives (case, slide, dataset, stain), or None to leave
# the file out. `case` is the patient, and empty where the archive doesn't say
# who that is: a slide's own name there would pass for a patient's.


def sln_breast():
    target = {r["slide"]: r["target"] for r in sheet("target.csv")}
    group = {"1": "metastasis", "0": "no metastasis"}
    return lambda p: ("", stem(p), group[target[stem(p) + ".svs"]], "H&E")


def ptrc_hgsoc():
    by = {r["File Name"]: r for r in sheet("PTRC-HGSOC_List_clincal_data.xlsx")}

    def row(p):
        r = by[stem(p)]
        return "patient " + r["Patient ID"], stem(p).removesuffix("_ImageActual"), r["Tumor response"].lower(), "H&E"

    return row


def fhcc_melanoma():
    # The 62 OME-TIFF files are pictures of a few hundred pixels.
    return lambda p: not p.endswith(".ome.tiff") and ("", stem(p), "", "H&E")


def aurora():
    kind = {"NT": "adjacent normal", "TTP": "primary tumour", "TTM": "metastasis"}

    def row(p):
        m = re.match(r"/H&E-slides/(AUR-\w{4})-((NT|TTP|TTM)\d+-.+?)\.([0-9A-F]{4})[0-9A-F-]+\.svs$", p)
        return m and (m[1], f"{m[1]}-{m[2]}-{m[4]}", kind[m[3]], "H&E")

    return row


def brain_mets():
    title = "Clinical_Data"
    who = {r["Accession"]: r["Patient ID"] for r in sheet("Brain-Mets-Lung-MRI-Path-Segs_Clinical_Data_2025_11_13.xlsx", title)}

    def row(p):
        s = stem(p).removesuffix("_wsi")
        return p.endswith(".svs") and (who[s], s, "", "H&E")

    return row


def bevacizumab():
    def row(p):
        folder = p.split("/")[1]
        return stem(p), f"{folder}-{stem(p)}", "effective" if folder[0] == "e" else "invalid", "H&E"

    return row


def her2():
    def row(p):
        cohort, s = p.split("/")[1], stem(p)
        if cohort == "Yale_HER2_cohort":
            return s, s, "HER2 positive" if s.startswith("Her2Pos") else "HER2 negative", "H&E"
        return s, s, "trastuzumab response", "H&E"

    return row


def post_nat():
    who = {r["scan ID"]: r["patient ID"] for r in sheet("FINAL-BreastPathQ_TrainTest_Clinical_Features.xlsx")}
    
    def row(p):
        case = f"patient {who[stem(p)]}" if stem(p) in who else ""
        return case, stem(p), "test" if p.startswith("/test/") else "train", "H&E"

    return row


def dcism():
    def row(p):
        m = re.match(r"/(H&E|CK)[^/]*/[^/]+/((Case\d+)-\w+)\.svs$", p)
        stain = m and {"H&E": "H&E", "CK": "CK5/6"}[m[1]]
        return m and (m[2], f"{m[3]}-{stain.replace('&', '').replace('/', '')}", m[2].split("-")[1], stain)

    return row


def nadt():
    stains = {"HE": "H&E", "Ki67": "Ki-67", "P53": "p53", "CytokeratinHMW": "HMWCK", "PDL1": "PD-L1", "PD1": "PD-1"}
    sites = {"Lymphnode": "lymph node", "Seminalvesicle": "seminal vesicle", "Prostate": "prostate"}

    def row(p):
        m = re.match(r"/[^/]+/((\d{4})\.(\w+)\.(\w+)\.slide\.(\d+)\.(.+))\.tiff$", p)
        if not m:
            return None
        return m[2], f"{m[2]}-{m[4]}-{m[5]}-{m[6]}", sites[m[3]], stains.get(m[6], m[6])

    return row


def upenn_gbm():
    who = {r["ImageID"]: r["PatientID"] for r in sheet("radiology_mapping.csv")}
    return lambda p: p.endswith(".ndpi") and (who.get(stem(p), ""), stem(p), "", "H&E")


SETS = {
    "sln-breast": ("sln-breast", sln_breast),
    "ptrc-hgsoc": ("ptrc-hgsoc", ptrc_hgsoc),
    "fhcc-ptrc-melanoma": ("fhcc-ptrc-melanoma", fhcc_melanoma),
    "aurora-metastatic-breast-multiomics": ("aurora-metastatic-breast", aurora),
    "brain-mets-lung-mri-path-segs": ("brain-mets-lung-slides", brain_mets),
    "ovarian-bevacizumab-response": ("ovarian-bevacizumab-response", bevacizumab),
    "her2-tumor-rois": ("her2-tumor-rois", her2),
    "post-nat-brca": ("post-nat-brca", post_nat),
    "he-vs-mpm": ("he-vs-mpm", dcism),
    "nadt-prostate": ("nadt-prostate", nadt),
    "upenn-gbm": ("upenn-gbm-slides", upenn_gbm),
}


def main():
    listed = {}
    for f in sys.argv[1:]:
        for r in csv.DictReader(open(f), delimiter="\t", quoting=csv.QUOTE_NONE):
            listed.setdefault(r["collection"], []).append(r)
    for name, files in listed.items():
        if name not in SETS:
            print(f"{name}: not in SETS, left out")
            continue
        entry, rule = SETS[name]
        rule, rows = rule(), []
        for f in files:
            row = rule(f["path"])
            if row:
                case, slide, dataset, stain = row
                # The files name the marker alone.
                if stain != "H&E":
                    stain = f"IHC: {stain}"
                rows.append([f["path"][1:], case, slide, f["size"], f["package"], f["md5"], dataset, stain])
        for r in rows:
            if r[3] in ("", "0"):
                print(f"{name}: left out, as the archive has no contents for it: {r[0]}")
        rows = [r for r in rows if r[3] not in ("", "0")]
        slides = {r[2] for r in rows}
        if len(slides) != len(rows):
            sys.exit(f"{name}: two files have the same slide name")
        rows.sort()
        out = f"# {name}, listed by scripts/tcia-files.py. series is the path in the package.\n"
        out += "series\tcase\tslide\tsize\tpackage\tmd5\tdataset\tstain\n"
        out += "".join("\t".join(r) + "\n" for r in rows)
        (CATALOG / "tables" / f"{entry}.tsv").write_text(out)
        size = sum(int(r[3]) for r in rows)
        toml = CATALOG / f"{entry}.toml"
        text = re.sub(r"(?m)^slides = \d+$", f"slides = {len(rows)}", toml.read_text())
        toml.write_text(re.sub(r"(?m)^size_bytes = \d+$", f"size_bytes = {size}", text))
        sums = sum(1 for r in rows if r[5])
        print(f"{entry}: {len(rows)} slides of {len({r[1] for r in rows if r[1]})} cases, {size / 1e9:.1f} GB, {sums} with an MD5")


if __name__ == "__main__":
    main()
