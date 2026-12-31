"""Writes lists/cancers.csv: which cancer each TCGA patient of OCELOT, NuCLS and Pan-Cancer-Nuclei-Seg had.

    python cancers.py

The study and the diagnosis are what the Genomic Data Commons records for the patient. The
diagnosis is only used where a study holds clearly different cancers (endometrium, cervix, pancreas).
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
    "CESC": ("cervix", None),
    "COAD": ("colon", "adenocarcinoma"),
    "GBM": ("brain", "glioblastoma"),
    "HNSC": ("head and neck", "squamous cell carcinoma"),
    "KICH": ("kidney", "chromophobe carcinoma"),
    "KIRC": ("kidney", "clear cell carcinoma"),
    "KIRP": ("kidney", "papillary carcinoma"),
    "LUAD": ("lung", "adenocarcinoma"),
    "LUSC": ("lung", "squamous cell carcinoma"),
    "PAAD": ("pancreas", "adenocarcinoma"),
    "PRAD": ("prostate", "adenocarcinoma"),
    "READ": ("rectum", "adenocarcinoma"),
    "SKCM": ("skin", "melanoma"),
    "STAD": ("stomach", "adenocarcinoma"),
    "UCEC": ("endometrium", None),
    "UVM": ("eye", "melanoma"),
}


def cancer(study, diagnosis):
    organ, name = STUDIES[study]
    d = diagnosis.lower()
    if study == "UCEC":
        name = "serous carcinoma" if "serous" in d else "endometrioid carcinoma" if "endometrioid" in d else "other carcinoma"
    elif study == "CESC":
        name = "other carcinoma" if "adenosquamous" in d else "squamous cell carcinoma" if "squamous" in d else "adenocarcinoma"
    elif study == "PAAD" and "neuroendocrine" in d:
        name = "neuroendocrine carcinoma"
    return organ, name


def main():
    who = sorted({(s, r["group"][:12]) for s in ("nucls", "ocelot", "pancan") for r in listed(s)})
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
            if p not in found:  # no longer there: the study is in the list of images, the diagnosis isn't
                study = next(r["part"] for r in listed(name) if r["group"][:12] == p)
                organ, only = STUDIES[study]
                w.writerow([name, p, study, "", organ, only or "not stated"])
                continue
            all_ = found[p]["diagnoses"]
            first = next((d for d in all_ if str(d.get("diagnosis_is_primary_disease")).lower() == "true"), all_[0])
            study = found[p]["project"]["project_id"].removeprefix("TCGA-")
            w.writerow([name, p, study, first["primary_diagnosis"], *cancer(study, first["primary_diagnosis"])])


if __name__ == "__main__":
    main()
