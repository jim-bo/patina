"""python score.py            Measures the rules, sets cut-offs on `tune`, scores `held-out`.

One budget for everything: a method may flag 5% of the plain areas of the `tune`
slides. The share it flags on the `held-out` slides is a result, not a setting.
Ranges resample slides, not areas, because areas of one slide are alike.
"""
import json, os, sys
import numpy as np
from concurrent.futures import ProcessPoolExecutor
from damage import KINDS
from make import items
from remote import HERE, ROOT, SLIDES
from rules import RULES, measure

BUDGET = 0.05
NETS = ["Air_bubbles", "External_Artifacts", "Out_of_focus", "Tissue_folds"]
SPLIT = {s["slide"]: s["split"] for s in SLIDES}


def rules_for(slide):
    p = f"{ROOT}/{slide}_rules.json"
    if not os.path.exists(p) or "--again" in sys.argv:
        lv = json.load(open(f"{ROOT}/{slide}_levels.json"))
        json.dump([{**it, "p": measure(px, lv)} for it, px in items(slide)], open(p, "w"))
    return json.load(open(p))


def shared(plain):
    """One cut-off per column: its median over `plain` plus z times its usual spread. The same z
    for all, the smallest at which they together flag no more than BUDGET of `plain`"""
    mid, wide = np.median(plain, 0), np.quantile(plain, 0.9, 0) - np.median(plain, 0)
    for z in np.arange(0, 60, 0.02):
        cut = mid + z * np.maximum(wide, 1e-6)
        if (plain > cut).any(1).mean() <= BUDGET:
            return cut


def table(rows, names):
    """One row per area. Probabilities as log-odds, so that a cut-off can fall between 0.99 and 0.999.
    Each number is less the middle of its slide's plain areas: worse than usual for this slide?"""
    x = np.array([[r["p"][n] for n in names] for r in rows], float)
    for j, n in enumerate(names):
        if n in NETS:
            x[:, j] = np.log((x[:, j] + 1e-4) / (1 - x[:, j] + 1e-4))
    for s in {r["slide"] for r in rows}:
        here = np.array([r["slide"] == s for r in rows])
        plain = here & np.array([r["kind"] == "plain" for r in rows])
        x[here] -= np.median(x[plain], axis=0)
    return x


def report(rows, hit, rng):
    """share flagged per kind, with a 95% range from resampling the slides"""
    slides = sorted({r["slide"] for r in rows})
    plain = {(r["slide"], r["area"]): bool(h) for r, h in zip(rows, hit) if r["kind"] == "plain"}
    out = {}
    for k in ["plain", *KINDS, "outlined"]:
        per = {s: (sum(h for r, h in zip(rows, hit) if r["slide"] == s and r["kind"] == k), sum(r["slide"] == s and r["kind"] == k for r in rows)) for s in slides}
        per = {s: v for s, v in per.items() if v[1]}
        if not per:
            continue
        v = np.array(list(per.values()), float)
        b = v[rng.integers(0, len(v), (4000, len(v)))].sum(1)
        out[k] = dict(flagged=int(v[:, 0].sum()), of=int(v[:, 1].sum()), low=round(float(np.quantile(b[:, 0] / b[:, 1], 0.025)), 3),
                      high=round(float(np.quantile(b[:, 0] / b[:, 1], 0.975)), 3), slides={s: [int(a), int(c)] for s, (a, c) in per.items()})
        if k in KINDS:  # the same areas, before the fault was drawn
            out[k]["before"] = sum(plain[r["slide"], r["area"]] for r in rows if r["kind"] == k)
    return out


def main():
    have = [s["slide"] for s in SLIDES if os.path.exists(f"{ROOT}/{s['slide']}_levels.json")]
    with ProcessPoolExecutor(4) as e:
        R = [r for rows in e.map(rules_for, have) for r in rows]
    methods = {"Rules": (R, list(RULES))}
    ps = [f"{ROOT}/{s}_qualifai_tissue.json" for s in have]
    Q = [r for p in ps if os.path.exists(p) for r in json.load(open(p))]
    if Q:
        methods["QUALIFAI"] = (Q, NETS)
        key = lambda r: (r["slide"], r["area"], r["kind"])
        q = {key(r): r["p"] for r in Q}
        methods["Both"] = ([{**r, "p": {**r["p"], **{n: q[key(r)][n] for n in NETS}}} for r in R if key(r) in q], list(RULES) + NETS)
    res, seen = {}, {}
    for name, (rows, names) in methods.items():
        rng = np.random.default_rng(0)
        x = table(rows, names)
        half = np.array([SPLIT[r["slide"]] for r in rows])
        kind = np.array([r["kind"] for r in rows])
        cut = shared(x[(half == "tune") & (kind == "plain")])
        found = {"cut-offs from tune": (cut, x > cut)}
        if name == "QUALIFAI":
            found["the authors' 0.5"] = (np.full(len(names), 0.5), np.array([[r["p"][n] > 0.5 for n in names] for r in rows]))
        for how, (cut, hit) in found.items():
            o = dict(cut={n: round(float(c), 4) for n, c in zip(names, cut)})
            for h in ("tune", "held-out"):
                at = np.where(half == h)[0]
                if not len(at):
                    continue
                o[h] = report([rows[i] for i in at], hit[at].any(1), rng)
                o[h + ", by part"] = {n: {k: round(float(hit[at][kind[at] == k, j].mean()), 2) for k in ["plain", *KINDS, "outlined"] if (kind[at] == k).any()} for j, n in enumerate(names)}
            res[f"{name}; {how}"] = o
            if name in ("Rules", "QUALIFAI") and how == "cut-offs from tune":
                for r, h in zip(rows, hit.any(1)):
                    if h and r["kind"] in ("plain", "outlined"):
                        seen.setdefault((r["slide"], r["area"]), []).append(name)
    if Q:  # antibody aggregates: one band, with the specks and without
        A = [r for r in Q if "Antibody_aggregates" in r["p"]]
        res["QUALIFAI's antibody aggregates model, at 0.5"] = {
            half: {k: [sum(r["p"]["Antibody_aggregates"] > 0.5 for r in A if r["kind"] == k and SPLIT[r["slide"]] == half),
                       sum(r["kind"] == k and SPLIT[r["slide"]] == half for r in A)] for k in ("plain", "specks")}
            for half in ("tune", "held-out")}
    json.dump([[*k, v] for k, v in seen.items()], open(f"{ROOT}/flagged.json", "w"))
    json.dump(res, open(f"{HERE}/results/scores.json", "w"), indent=1)
    for n, o in res.items():
        print("\n" + n)
        if "cut" not in o:
            print("  ", o)
            continue
        for half in ("tune", "held-out"):
            if half in o:
                print(" ", half, " ".join(f"{k} {v['flagged']}{'<-%d' % v['before'] if 'before' in v else ''}/{v['of']} ({v['low']:.0%}-{v['high']:.0%});" for k, v in o[half].items()))


if __name__ == "__main__":
    main()
