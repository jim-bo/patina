#!/usr/bin/env python3
"""Make cohorts/lung-ct-immune/patients.csv from the collection's own tables.

    lung-ct-study-table.py CLINICAL.csv PAIRS.csv OUT.csv

CLINICAL.csv is the clinical table of NSCLC Radiogenomics (Bakr et al. 2018,
doi:10.7937/K9/TCIA.2017.7hs46erv, CC BY 3.0). PAIRS.csv has the columns
patient, ct and seg: the Imaging Data Commons UUIDs of each patient's outline
and of the CT series it was drawn on, one pair for each patient.
"""

import csv
import sys
from datetime import datetime, timedelta

COLUMNS = {
    "age": "Age at Histological Diagnosis",
    "sex": "Gender",
    "smoking": "Smoking status",
    "histology": "Histology ",
    "grade": "Histopathological Grade",
    "T stage": "Pathological T stage",
    "N stage": "Pathological N stage",
    "M stage": "Pathological M stage",
    "EGFR": "EGFR mutation status",
    "KRAS": "KRAS mutation status",
    "recurrence": "Recurrence",
}
UNKNOWN = {"Not Collected", "Not collected", "Unknown", "Not Assessed", "N/A"}


def day(text):
    return datetime.strptime(text, "%m/%d/%Y")


def followed(row):
    """Days from surgery to death, or to when the patient was last known alive.

    The collection gives the days to death itself, and they are used as given:
    for 16 of the 51 patients who died they differ from its dates.
    """
    if row["Survival Status"] == "Dead":
        return int(float(row["Time to Death (days)"])), 1
    surgery = day(row["CT Date"]) + timedelta(int(row["Days between CT and surgery"]))
    return (day(row["Date of Last Known Alive"]) - surgery).days, 0


def main():
    clinical, pairs, out = sys.argv[1:]
    with open(clinical, newline="", encoding="utf-8-sig") as f:
        people = {r["Case ID"]: r for r in csv.DictReader(f)}
    with open(pairs, newline="") as f:
        pairs = sorted(csv.DictReader(f), key=lambda r: r["patient"])
    with open(out, "w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["patient", "scan", "outline", "days", "died", *COLUMNS])
        for p in pairs:
            row = people[p["patient"]]
            values = [row[c].strip() for c in COLUMNS.values()]
            values = ["" if v in UNKNOWN else v for v in values]
            w.writerow([p["patient"], f"idc:{p['ct']}", f"idc:{p['seg']}", *followed(row), *values])


if __name__ == "__main__":
    main()
