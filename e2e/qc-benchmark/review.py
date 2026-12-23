"""The set for people to judge: is this slide fit for use, does it need a new scan, or should it
be left out? None of the slides was used to train or tune the outlines except the benchmark's 20
tuning slides, which are marked in the answer file.

    python fetch.py review.json            # the slides, into $QC_BENCH/src
    python review.py make FOLDER           # FOLDER/slides under neutral names, and a blank sheet
    python review.py score KEY.csv SHEET.csv SHEET.csv ...   # once people have filled them in
"""
import csv, hashlib, itertools, json, os, random, shutil, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get("QC_BENCH", "/tmp/qc-bench")
EVAL = os.environ.get("QC_EVAL", HERE + "/../../target/release/examples/qc_eval")
VERDICTS = ["accept", "rescan", "exclude"]


def make(folder):
    os.makedirs(folder + "/slides", exist_ok=True)
    tune = {j["slide"] for j in json.load(open(HERE + "/sources.json")) if j["split"] == "tune"}
    key = []
    for j in json.load(open(HERE + "/review.json")):
        name = "R" + hashlib.sha256(("qc review " + j["slide"]).encode()).hexdigest()[:6]
        shutil.copyfile(f"{ROOT}/src/{j['slide']}.tif", f"{folder}/slides/{name}.tif")
        key.append(dict(id=name, slide=j["slide"], source=j["source"], licence=j["licence"],
                        tuning=j["slide"] in tune))
    key.sort(key=lambda k: k["id"])
    with open(ROOT + "/review-key.csv", "w", newline="") as f:
        w = csv.DictWriter(f, key[0])
        w.writeheader()
        w.writerows(key)
    order = [k["id"] for k in key]
    random.Random(1).shuffle(order)
    with open(folder + "/sheet.csv", "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["id", "verdict", "out of focus", "fold", "bubble", "pen", "too little tissue", "stain", "other", "note"])
        w.writerows([i] + [""] * 9 for i in order)
    print(len(key), "slides; the key is", ROOT + "/review-key.csv, not in the folder")


def kappa(a, b):
    """Cohen's kappa of two lists of verdicts."""
    n = len(a)
    same = sum(x == y for x, y in zip(a, b)) / n
    chance = sum(a.count(v) * b.count(v) for v in VERDICTS) / n / n
    return same, (same - chance) / (1 - chance) if chance < 1 else 1.0


def score(key, *sheets):
    K = {k["id"]: k for k in csv.DictReader(open(key))}
    P = {}
    for s in sheets:
        rows = {r["id"]: r["verdict"].strip().lower() for r in csv.DictReader(open(s))}
        bad = {i: v for i, v in rows.items() if v and v not in VERDICTS}
        if bad:
            sys.exit(f"{s}: not a verdict: {bad}")
        P[os.path.basename(s)[:-4]] = rows
    for (a, A), (b, B) in itertools.combinations(P.items(), 2):
        both = [i for i in K if A.get(i) and B.get(i)]
        if both:
            same, k = kappa([A[i] for i in both], [B[i] for i in both])
            print(f"{a} and {b}: same verdict on {same:.0%} of {len(both)} slides, kappa {k:.2f}")
    # What most people said; a tie is nobody's verdict.
    truth = {}
    for i in K:
        said = [p[i] for p in P.values() if p.get(i)]
        top = [v for v in VERDICTS if said and said.count(v) * 2 > len(said)]
        if top:
            truth[i] = top[0]
    print("agreed:", {v: sum(t == v for t in truth.values()) for v in VERDICTS}, "no majority:", len(K) - len(truth))
    # Patina's limits, as in the Slide QC template.
    lst = ROOT + "/review.list"
    open(lst, "w").write("\n".join(f"{ROOT}/src/{K[i]['slide']}.tif" for i in truth))
    out = subprocess.run([EVAL, lst], stdout=subprocess.PIPE, check=True, text=True).stdout
    R = {os.path.basename(r["path"])[:-4]: r["report"] for r in map(json.loads, out.splitlines())}
    for name, use in (("all slides", truth), ("without the tuning slides", [i for i in truth if K[i]["tuning"] != "True"])):
        flag = {i for i in use if (r := R[K[i]["slide"]])["tissue_mm2"] < 1 or r["blur"] > .3}
        bad = {i for i in use if truth[i] != "accept"}
        print(f"{name}: Patina sends back {len(flag & bad)} of the {len(bad)} slides people reject, and {len(flag - bad)} of the {len(use) - len(bad)} they accept")


if __name__ == "__main__":
    dict(make=make, score=score)[sys.argv[1]](*sys.argv[2:])
