"""Writes lists/cancers.csv: which cancer each TCGA patient of OCELOT and NuCLS had.

    python cancers.py

The study and the diagnosis are what the Genomic Data Commons records for the patient. The
diagnosis is only used where a study holds clearly different cancers (endometrium).
"""
import csv
import json
import urllib.request

from sets import HERE, listed

FROM = "https://api.gdc.cancer.gov/cases"
# TCGA study: organ, cancer.
STUDIES = {
    "BLCA": ("bladder", "urothelial carcinoma"),
    "BRCA": ("breast", "carcinoma"),
    "HNSC": ("head and neck", "squamous cell carcinoma"),
    "KICH": ("kidney", "chromophobe carcinoma"),
    "KIRC": ("kidney", "clear cell carcinoma"),
    "KIRP": ("kidney", "papillary carcinoma"),
    "PRAD": ("prostate", "adenocarcinoma"),
    "STAD": ("stomach", "adenocarcinoma"),
    "UCEC": ("endometrium", None),
}


def cancer(study, diagnosis):
    organ, name = STUDIES[study]
    if name is None:
        name = "serous carcinoma" if "serous" in diagnosis.lower() else "endometrioid carcinoma"
        if name.startswith("endometrioid") and "endometrioid" not in diagnosis.lower():
            raise SystemExit(f"{study}: no name for {diagnosis}")
    return organ, name


def main():
    who = sorted({(s, r["group"][:12]) for s in ("nucls", "ocelot") for r in listed(s)})
    ask = {"filters": {"op": "in", "content": {"field": "submitter_id", "value": [p for _, p in who]}},
           "fields": "submitter_id,project.project_id,diagnoses.primary_diagnosis,diagnoses.diagnosis_is_primary_disease",
           "size": 2000}
    post = urllib.request.Request(FROM, json.dumps(ask).encode(), {"Content-Type": "application/json"})
    with urllib.request.urlopen(post, timeout=120) as r:
        found = {h["submitter_id"]: h for h in json.load(r)["data"]["hits"]}
    with open(HERE / "lists/cancers.csv", "w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["set", "patient", "study", "diagnosis", "organ", "cancer"])
        for name, p in who:
            all_ = found[p]["diagnoses"]
            first = next((d for d in all_ if str(d.get("diagnosis_is_primary_disease")).lower() == "true"), all_[0])
            study = found[p]["project"]["project_id"].removeprefix("TCGA-")
            w.writerow([name, p, study, first["primary_diagnosis"], *cancer(study, first["primary_diagnosis"])])


if __name__ == "__main__":
    main()
