"""Adds up the counts of results/images.csv by organ and cancer, into results/by-cancer.csv,
and by organ alone into results/by-organ.csv, which has the colon and rectum together.

    python by_cancer.py

One line for each method, run, set, organ and cancer. `scored` says whether it has the
15 patients we ask for. `patients` is empty where the makers don't name them, and then
it isn't scored, however many images there are. PUMA is the exception: `cases`, not patients. No picture is needed for this.
"""
import csv
from collections import defaultdict

from score import summary
from sets import HERE, listed

LEAST = 15  # patients. README.md says why.
SEEN = {  # whether the method learned from the set, or a setting was chosen on it
    ("cellpose-sam", "pannuke"): "yes", ("cellpose-sam", "nuinsseg"): "yes",
    ("cellpose-sam", "nucls"): "unknown", ("cellpose-sam", "ocelot"): "unknown",
    ("stardist-he", "puma"): "threshold chosen on 10 of its images",
    ("kongnet-he", "pannuke"): "yes, other images of the same fields", ("kongnet-he", "nucls"): "unknown", ("kongnet-he", "ocelot"): "unknown",
    ("cellpose-sam", "pancan"): "unknown", ("kongnet-he", "pancan"): "unknown",
}
MARKED = {
    "puma": "a doctor correcting a network's outlines, checked by a dermatopathologist",
    "nucls": "medical students and doctors, corrected by two coordinators with a pathologist",
    "ocelot": "two pathologists, merged by a third",
    "pancan": "three students correcting a network's outlines, reviewed by two pathologists",
    "nuinsseg": "people drawing by hand",
    "pannuke": "a network, checked by pathologists",
    "cellbindb": "not stated on its download page",
}
# PUMA has one image from each of 100 cases, 50 primary and 50 metastatic. It doesn't name patients, and somebody
# may have given one of each, so there are at least about 50.
CASES = {"puma": 100}
ORGANS = {  # PanNuke's, NuInsSeg's and CellBinDB's names, where ours differ
    "head & neck": "head and neck", "ovarian": "ovary", "pancreatic": "pancreas",
    "esophagus": "oesophagus", "salivory gland": "salivary gland", "tonsile": "tonsil", "cardia": "stomach, cardia",
    "pylorus": "stomach, pylorus", "melanoma": "skin",
}


def places():
    """(set, image) -> organ, cancer, patient. Empty where the makers don't say."""
    with open(HERE / "lists/cancers.csv", newline="") as f:
        known = {(r["set"], r["patient"]): (r["organ"], r["cancer"]) for r in csv.DictReader(f)}
    out = {}
    for name in MARKED:
        for r in listed(name):
            if name in ("nucls", "ocelot", "pancan"):
                patient = r["group"][:12]
                at = (*known[name, patient], patient)
            elif name == "puma":
                at = ("skin", "melanoma", "")
            else:
                part = r["part"].lower()
                cancer = {"nuinsseg": "melanoma" if part == "melanoma" else "none", "cellbindb": "", "pannuke": ""}[name]
                at = (ORGANS.get(part, part), cancer, "")
            out[name, r["id"]] = at
    return out


def table(by_organ=False):
    where, groups = places(), defaultdict(list)
    with open(HERE / "results/images.csv", newline="") as f:
        for r in csv.DictReader(f):
            if r["rule"] == "centre":
                organ, cancer, patient = where[r["set"], r["image"]]
                if by_organ:
                    organ, cancer = "colon and rectum" if organ in ("colon", "rectum") else organ, ""
                groups[r["method"], r["run"], r["set"], organ, cancer].append(
                    (tuple(int(r[k]) for k in ("right", "found", "labelled")), patient or r["image"], patient))
    lines = []
    for (method, run, name, organ, cancer), rows in sorted(groups.items()):
        s = summary([c for c, _, _ in rows], [g for _, g, _ in rows])
        patients = len({p for _, _, p in rows if p})
        lines.append({
            "task": "find nuclei", "image_type": "H&E", "method": method, "run": run, "set": name, "organ": organ,
            "cancer": cancer, "images": s["images"], "patients": patients or "",
            "cases": CASES.get(name, ""), "scored": "yes" if patients >= LEAST or name in CASES else "no", "score_name": "F1, centres within 3 µm",
            **{k: round(float(s[k]), 4) for k in ("f1", "f1_low", "f1_high", "share_found", "share_right")},
            **({"worst_tenth_f1": round(float(s["worst_tenth_f1"]), 4)} if by_organ else {}),
            "labelled": s["labelled"], "marked_by": MARKED[name], "seen_before": SEEN.get((method, name), "no")})
    return lines


def main():
    for name, by_organ in (("by-cancer", False), ("by-organ", True)):
        lines = table(by_organ)
        with open(HERE / f"results/{name}.csv", "w", newline="") as f:
            w = csv.DictWriter(f, lines[0], lineterminator="\n")
            w.writeheader()
            w.writerows(lines)


if __name__ == "__main__":
    main()
