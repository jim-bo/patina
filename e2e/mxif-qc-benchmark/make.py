"""python make.py   Draws the faults and writes one file per slide: areas, faults, answers.

Each kind goes on 8 of a slide's 40 plain areas. Every plain area also stays in
the set untouched, so a method is scored on what the fault changed.
"""
import json, os, sys, zlib
import numpy as np
from damage import KINDS, draw, grain
from remote import ROOT, SLIDES

EACH = 8


def levels(slide):
    """Per band: empty glass, the middle of the tissue, and bright tissue (99th percentile)"""
    from fetch import tissue

    low = np.load(f"{ROOT}/{slide}_low.npy")
    t = tissue(low)
    glass = [float(np.percentile(c[c > 0][::7], 5)) for c in low]
    mid, bright = zip(*[np.percentile(c[t][::3], [50, 99]) for c in low])
    return [dict(glass=round(g, 1), middle=round(float(m), 1), bright=round(float(max(b - g, 5)), 1)) for g, m, b in zip(glass, mid, bright)]


def items(slide):
    """(name, kind, pixels, mask, band) for every area of the slide, drawn faults included"""
    z = np.load(f"{ROOT}/{slide}.npz")
    px, areas = z["px"], json.loads(str(z["areas"]))
    lv = json.load(open(f"{ROOT}/{slide}_levels.json"))
    glass, bright = [x["glass"] for x in lv], [x["bright"] for x in lv]
    plain = [i for i, a in enumerate(areas) if a["kind"] == "plain"]
    noise = grain(px)
    for i, a in enumerate(areas):
        yield dict(slide=slide, area=i, kind=a["kind"], outline=a.get("outline")), px[i]
    for k, kind in enumerate(KINDS):
        rng = np.random.default_rng(zlib.crc32(f"{slide} {kind}".encode()))
        for i in rng.permutation(plain)[:EACH]:
            new, m, band = draw(px[i], kind, glass, bright, noise, rng)
            yield dict(slide=slide, area=int(i), kind=kind, band=band, share=round(float(m.mean()), 3)), new


def main():
    for s in SLIDES:
        n = s["slide"]
        if os.path.exists(f"{ROOT}/{n}.npz") and not os.path.exists(f"{ROOT}/{n}_levels.json"):
            json.dump(levels(n), open(f"{ROOT}/{n}_levels.json", "w"))
            print(n, "ready", flush=True)


if __name__ == "__main__":
    main()
