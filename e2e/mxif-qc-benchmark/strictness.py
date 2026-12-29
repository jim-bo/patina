"""python strictness.py   The cut-offs behind lenient, standard and strict in Patina's app.

As score.py, which must have run, but for three budgets: the eight rules together
may flag 2, 5 or 10% of the plain areas of the `tune` slides. The cut-offs are
`cuts` in crates/patina-core/src/multiplex_qc.rs.
"""
import json
import numpy as np
import score
from damage import KINDS
from rules import RULES

rows = [r for s in score.SLIDES for r in json.load(open(f"{score.ROOT}/{s['slide']}_rules.json"))]
numbers = score.table(rows, list(RULES))
half = np.array([score.SPLIT[r["slide"]] for r in rows])
kind = np.array([r["kind"] for r in rows])
for name, budget in (("lenient", 0.02), ("standard", 0.05), ("strict", 0.10)):
    score.BUDGET = budget
    cut = score.shared(numbers[(half == "tune") & (kind == "plain")])
    hit = (numbers > cut).any(1) & (half == "held-out")
    print(name, {k: round(float(c), 4) for k, c in zip(RULES, cut)})
    for k in ["plain", *KINDS, "outlined"]:
        of = (half == "held-out") & (kind == k)
        print(f"  {k:16} {hit[of].sum()} of {of.sum()}")
