"""Make Patina's copies of the HTAN patient and slide tables, and of the
bronchial biopsy grades.

    python3 -I scripts/make-htan-portal-tables.py DIR

HTAN's portal links to files of its tables, but on 2026-12-30 their address
(htanfiles.assets.cbioportal.org) led nowhere, for anyone. The portal's own pages
hold the same tables whole. DIR has what was taken from them, as published:

- `cases.tsv` and `specimens.tsv`: the rows of the Cases and Biospecimens tabs of
  https://humantumoratlas.org/explore/phase1, for Boston University, Dana-Farber
  and Vanderbilt;
- `slides.tsv`: from the Files tab, the General Commons number of each image (the
  part of its `drs_uri` after the slash) and the specimens it shows, joined by ";";
- `paper.xlsx`: the Source Data of Beane et al. 2019,
  https://pmc-oa-opendata.s3.amazonaws.com/PMC6478943.1/41467_2019_9834_MOESM33_ESM.xlsx

The grades are read from the Gene Expression Omnibus (GEO). Values are copied and
never changed; only the columns named here are kept. Days counted from birth and
years of birth are left out: they say no more than the age does, and they would
help to identify someone.

Run `make-general-commons-entries.py write` afterwards: it takes each image's
patient from the slides written here.
"""

import csv
import gzip
import re
import sys
import urllib.request
from pathlib import Path

import openpyxl

ROOT = Path(__file__).resolve().parent.parent / "catalog"
COPIES = ROOT / "clinical" / "copies"
SETS = ["htan-bu-he", "htan-bu-multiplex", "htan-dfci-multiplex", "htan-vanderbilt-he", "htan-vanderbilt-multiplex"]
PATIENT = ["Gender", "Race", "Ethnicity", "VitalStatus", "CauseofDeath", "AgeatDiagnosis", "PrimaryDiagnosis",
           "Morphology", "TissueorOrganofOrigin", "SiteofResectionorBiopsy", "Laterality", "TumorGrade",
           "AJCCStagingSystemEdition", "AJCCPathologicStage", "AJCCPathologicT", "AJCCPathologicN", "AJCCPathologicM",
           "AJCCClinicalStage", "PriorMalignancy", "PriorTreatment", "ClassificationofTumor",
           "ProgressionorRecurrence", "LastKnownDiseaseStatus"]
SPECIMEN = ["TumorTissueType", "PreinvasiveMorphology", "DegreeofDysplasia", "HistologyAssessmentBy",
            "AcquisitionMethodType", "PreservationMethod", "SpecimenLaterality"]
PAPER = ["Age at Baseline", "Sex", "Race", "Baseline Smoking Status", "Pack-years at Baseline",
         "Previous LC History", "Previous LUSC History", "Asbestos Exposure", "HighRisk LC Job", "COPD Status",
         "COPD GOLD Category"]
# A biopsy (BX) and never a brushing (BR), which has a grade of its own.
BIOPSY = re.compile(r"PCGA-01-\d{4}-\d+-\d+-\d{5}BX|PCGA02_\d+_\d{7}")
SERIES = {"GSE109743": ("title", "grade"), "GSE313145": ("pcga id", "dysplasia grade"),
          "GSE320381": ("title", "histologic grade")}


def tsv(path):
    with open(path, encoding="utf-8", newline="") as f:
        return list(csv.DictReader((line for line in f if not line.startswith("#")), delimiter="\t"))


def patient(specimens):
    """The patient of an image: the first two parts of its specimens' numbers."""
    (one,) = {re.match(r"HTA\d+_\d+", s)[0] for s in specimens}
    return one


def write(name, columns, rows, about):
    COPIES.mkdir(exist_ok=True)
    with open(COPIES / f"{name}.tsv", "w", encoding="utf-8", newline="") as f:
        f.write("\t".join(columns) + "\n")
        for r in rows:
            f.write("\t".join(re.sub(r"\s+", " ", str("" if r.get(c) is None else r.get(c))).strip()
                              for c in columns) + "\n")
    print(f"{name}: {len(rows)} rows, {about}")


def geo(series):
    """The samples of a GEO series, from its matrix files."""
    base = f"https://ftp.ncbi.nlm.nih.gov/geo/series/{series[:-3]}nnn/{series}/matrix/"
    index = urllib.request.urlopen(base, timeout=60).read().decode()
    out = []
    for file in sorted(set(re.findall(r'href="(GSE[^"]+\.gz)"', index))):
        text = gzip.decompress(urllib.request.urlopen(base + file, timeout=120).read()).decode()
        samples = []
        for line in text.splitlines():
            values = [v.strip('"') for v in line.split("\t")[1:]]
            if line.startswith("!Sample_title"):
                samples = [{"title": v} for v in values]
            elif line.startswith("!Sample_source_name_ch1"):
                for s, v in zip(samples, values):
                    s["source"] = v
            elif line.startswith("!Sample_characteristics"):
                for s, v in zip(samples, values):
                    key, _, value = v.partition(": ")
                    s[key] = value
        out += samples
    return out


def paper(path):
    """Each patient and each biopsy's grade, from the paper's Source Data."""
    book = openpyxl.load_workbook(path, read_only=True)
    patients, grades = {}, {}
    for sheet, keep in (("Table 1", patients), ("Table 2", grades)):
        rows = [r for r in book[sheet].iter_rows(values_only=True) if r[0]]
        head = next(i for i, r in enumerate(rows) if r[0] == "SampleID")
        for r in rows[head + 1:]:
            r = dict(zip(rows[head], r))
            if keep is patients:
                case = f"HTA3_{int(r['Patient']):04}"
                row = {c: r[c] for c in PAPER}
                assert keep.setdefault(case, row) == row, case
            elif m := BIOPSY.match(r["SampleID"]):
                keep[m[0]] = r["Dysplasia_Grade"]
    return patients, grades


def main(folder):
    cases = {r["HTANParticipantID"]: r for r in tsv(folder / "cases.tsv")}
    specimens = {r["BiospecimenID"]: r for r in tsv(folder / "specimens.tsv")}
    shows = {}
    for line in (folder / "slides.tsv").read_text(encoding="utf-8").splitlines():
        number, ids = line.split("\t")
        shows[number.lower()] = ids.split(";")

    slides = []
    for name in SETS:
        for r in tsv(ROOT / "tables" / f"{name}.tsv"):
            ids = shows[r["series"].split("/")[-1].lower()]
            # Ten scans were there twice, and the copy that is kept has a specimen
            # number that no list describes: 19... for the original's 11...
            ids = [i if i in specimens or (first := i.replace("_19", "_11")) not in specimens else first for i in ids]
            biopsy = BIOPSY.match(r["slide"])
            row = {"sample": biopsy[0] if biopsy else r["slide"], "slide": r["slide"], "HTANParticipantID": patient(ids), "BiospecimenID": "; ".join(ids),
                   "dataset": name, "series": r["series"]}
            known = [specimens[i] for i in ids if i in specimens]
            for c in SPECIMEN if len(known) == len(ids) else []:
                row[c] = "; ".join(sorted({k[c] for k in known}))
            slides.append(row)
    slides.sort(key=lambda r: (r["dataset"], r["HTANParticipantID"], r["slide"], r["series"]))
    write("htan-portal-slides", ["sample", "slide", "HTANParticipantID", "BiospecimenID", *SPECIMEN, "dataset", "series"], slides,
          f"{sum('TumorTissueType' in r for r in slides)} with their specimen's description")

    imaged = sorted({r["HTANParticipantID"] for r in slides})
    write("htan-portal-patients", ["HTANParticipantID", *PATIENT], [cases[c] for c in imaged], "every imaged patient")

    about, in_paper = paper(folder / "paper.xlsx")
    boston = {r["HTANParticipantID"] for r in slides if r["dataset"].startswith("htan-bu-")}
    rows = [{"HTANParticipantID": c, **about[c]} for c in sorted(boston & set(about))]
    write("htan-bronchial-patients", ["HTANParticipantID", *PAPER], rows, "of the paper's patients")

    grades = {}
    for series, (number, grade) in SERIES.items():
        for s in geo(series):
            if (m := BIOPSY.match(s[number])) and "biopsy" in s["source"].lower():
                grades.setdefault(m[0], []).append((series, s[grade]))
    rows = {}
    for r in slides:
        biopsy = r["sample"]
        if not BIOPSY.fullmatch(biopsy) or not (biopsy in grades or biopsy in in_paper):
            continue
        found = grades.get(biopsy, [])
        said = {g.lower() for _, g in found}
        assert len(said) <= 1, (biopsy, found)
        rows[biopsy] = {"biopsy": biopsy, "HTANParticipantID": r["HTANParticipantID"],
                        "histologic grade": found[0][1] if found else "",
                        "GEO series": "; ".join(s for s, _ in found), "Dysplasia_Grade": in_paper.get(biopsy, "")}
    n = sum(r["sample"] in rows for r in slides)
    write("htan-bronchial-grades", ["biopsy", "HTANParticipantID", "histologic grade", "GEO series", "Dysplasia_Grade"],
          rows.values(), f"for {n} slides")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
