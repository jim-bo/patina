#!/usr/bin/env python3
"""Target registration error of an exported affine registration against
ground-truth landmarks (scripts/make-registration-pairs.py writes them).

    python3 e2e/overnight/tre.py REG.json LANDMARKS.csv [UM_PER_PX=0.325]

REG.json is `registration.export` output; its transform.matrix maps moving
level-0 pixels to fixed ones as [a, b, c, d, e, f]. LANDMARKS.csv has
moving_x, moving_y, fixed_x, fixed_y. Prints mean, median, p90 and max in um.
Compare with the error_um the app reports (finding N31).
"""
import csv
import json
import math
import sys

reg = json.load(open(sys.argv[1]))
m = reg["transform"]["matrix"]
um = float(sys.argv[3]) if len(sys.argv) > 3 else 0.325
errs = []
for r in csv.DictReader(open(sys.argv[2])):
    x, y = float(r["moving_x"]), float(r["moving_y"])
    fx = m[0] * x + m[1] * y + m[2]
    fy = m[3] * x + m[4] * y + m[5]
    errs.append(math.hypot(fx - float(r["fixed_x"]), fy - float(r["fixed_y"])) * um)
errs.sort()
print(f"n={len(errs)} mean={sum(errs)/len(errs):.2f} um median={errs[len(errs)//2]:.2f} "
      f"p90={errs[int(len(errs)*0.9)]:.2f} max={errs[-1]:.2f} (reported by the app: {reg.get('error_um')})")
