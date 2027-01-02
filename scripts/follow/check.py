"""Check `patina_anatomy::follow` on lesions followed over time. See README.md."""
import csv, json, random, subprocess, sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
import SimpleITK as sitk
from scipy.ndimage import find_objects

HERE = Path(__file__).resolve().parent
TOOL = HERE.parents[1] / "target/release/examples/follow"
ROOT, WORK = Path(sys.argv[1]), Path(sys.argv[2])
PAIRS = list(csv.DictReader(open(HERE / "pairs.csv")))
WIDER = 10  # mm, as crates/patina-server/src/carry.rs


def load(path):
    im = sitk.DICOMOrient(sitk.ReadImage(str(path)), "LPS")
    return sitk.GetArrayFromImage(im), np.array(im.GetSpacing())[::-1]


def prepare(job):
    """One scan as raw HU, and where its lesions are."""
    n, name = job
    a, mm = load(ROOT / name)
    raw = WORK / f"{n}.raw"
    a.astype("<i2").tofile(raw)
    mask, _ = load(ROOT / name.replace("/images/", "/masks/"))
    lesions = {}
    for label, box in enumerate(find_objects(mask.astype(int)), 1):
        if not box:
            continue
        m = mask[box] == label
        low = [s.start for s in box]
        k = int(m.sum((1, 2)).argmax())
        on = np.argwhere(m[k])
        mid = (on.min(0) + on.max(0)) / 2
        at = np.array([k, *mid]) + low + 0.5
        half = np.linalg.norm((on - mid) * mm[1:], axis=1).max() + mm[1] / 2
        lesions[label] = {
            "middle": ((np.argwhere(m).mean(0) + low + 0.5) * mm).tolist(),
            "slices": [low[0], box[0].stop - 1],
            "at": (at * mm).tolist(),
            "radius": float(half),
        }
    return name, {"raw": str(raw), "size": list(a.shape), "spacing": mm.tolist(), "lesions": lesions}


def run(jobs):
    """Each job in the tool: the places it gives, by id."""
    half = [jobs[i::2] for i in range(2)]
    running = []
    for i, part in enumerate(half):
        f = WORK / f"jobs{i}.jsonl"
        f.write_text("".join(json.dumps(j) + "\n" for j in part))
        running.append(subprocess.Popen([TOOL, f], stdout=subprocess.PIPE, text=True))
    out = {}
    for p in running:
        for line in p.communicate()[0].splitlines():
            r = json.loads(line)
            out[r["id"]] = r
        assert p.returncode == 0
    return out


def main():
    WORK.mkdir(parents=True, exist_ok=True)
    names = sorted({p[k] for p in PAIRS for k in ("earlier", "later")})
    with ProcessPoolExecutor(4) as pool:
        scans = dict(pool.map(prepare, enumerate(names)))
    two = {}
    for i, p in enumerate(PAIRS):
        two.setdefault((p["earlier"], p["later"]), []).append(i)
    side = lambda s, **more: {k: s[k] for k in ("raw", "size", "spacing")} | more
    start = lambda i: scans[PAIRS[i]["earlier"]]["lesions"][int(PAIRS[i]["earlier_label"])]
    place = lambda i, kind: {"id": f"{kind}:{i}", "at": start(i)["at"], "radius": start(i)["radius"]}
    truth = lambda i: scans[PAIRS[i]["later"]]["lesions"][int(PAIRS[i]["later_label"])]

    jobs = [{"from": side(scans[a]), "onto": side(scans[b]), "places": [place(i, "same") for i in all_]} for (a, b), all_ in two.items()]
    # The later scan, cut to end before the lesion.
    for (a, b), all_ in two.items():
        s, i = scans[b], all_[0]
        mm, n = s["spacing"][0], s["size"][0]
        first, last = (k + e * 25 / mm for k, e in zip(truth(i)["slices"], (-1, 1)))
        lo, hi = (0, int(first)) if first > n - last else (int(last) + 1, n)
        raw = WORK / f"cut{i}.raw"
        np.memmap(s["raw"], "<i2", "r", shape=tuple(s["size"]))[lo:hi].tofile(raw)
        cut = side(s, raw=str(raw), size=[hi - lo, *s["size"][1:]])
        out = [k for k in all_ if not lo - 10 / mm < np.mean(truth(k)["slices"]) < hi + 10 / mm]
        jobs.append({"from": side(scans[a]), "onto": cut, "places": [place(k, "cut off") for k in out]})
    random.seed(1)
    patient = {n: p["patient"] for p in PAIRS for n in (p["earlier"], p["later"])}
    region = lambda name: name.split("/")[0]
    for (a, _), all_ in two.items():
        for kind, want in (("same region", True), ("other region", False)):
            b = random.choice([n for n in names if patient[n] != patient[a] and (region(n) == region(a)) == want])
            jobs.append({"from": side(scans[a]), "onto": side(scans[b]), "places": [place(i, kind) for i in all_]})
    found = run(jobs)

    rows = []
    for i, p in enumerate(PAIRS):
        r, t = found[f"same:{i}"], truth(i)
        if "at" not in r:
            rows.append({"patient": p["patient"], "refused": r["refused"]})
            continue
        s = scans[p["later"]]
        off = lambda l: float(np.linalg.norm(np.subtract(r["at"], l["middle"])))
        k = int(r["at"][0] / s["spacing"][0])
        rows.append({
            "patient": p["patient"], "off": off(t),
            "on slice": t["slices"][0] <= k <= t["slices"][1],
            "nearest": min(s["lesions"].values(), key=off) is t,
            "in circle": float(np.hypot(*np.subtract(r["at"], t["middle"])[1:])) <= start(i)["radius"] + WIDER,
            "alike": r["alike"], "whole": r["whole"]["alike"], "seconds": r["seconds"],
        })
    (WORK / "rows.json").write_text(json.dumps(rows, indent=1))
    ok = [r for r in rows if "off" in r]
    offs = np.array([r["off"] for r in ok])
    print(f"same: {len(rows)} lesions of {len(set(r['patient'] for r in rows))} patients, {len(rows) - len(ok)} refused")
    print(f"  off by: median {np.median(offs):.1f} mm, 9 of 10 within {np.quantile(offs, .9):.1f}, most {offs.max():.1f}")
    for k in ("on slice", "nearest", "in circle"):
        print(f"  {k}: {sum(r[k] for r in ok)}")
    print(f"  surroundings below 0.6 alike: {sum(r['alike'] < .6 for r in ok)}; whole scans, least alike: {min(r['whole'] for r in ok):.3f}; laying, most seconds: {max(r['seconds'] for r in ok):.1f}")
    for kind in ("cut off", "same region", "other region"):
        of = [r for k, r in found.items() if k.startswith(kind + ":")]
        print(f"{kind}: {sum('refused' in r for r in of)} of {len(of)} refused")


main()
