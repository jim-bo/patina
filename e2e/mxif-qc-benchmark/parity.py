"""python parity.py EXAMPLE [SLIDE]   Compares Patina's Rust rules with rules.py, number by number.

EXAMPLE is target/release/examples/multiplex_qc_area:
cargo build --release -p patina-phi --example multiplex_qc_area
"""
import json, subprocess, sys, tempfile
import numpy as np
from make import items
from remote import ROOT
from rules import RULES, measure

ORDER = ["blur", "fold", "all bands bright", "glow", "specks", "dim", "lost", "one stain fails"]


def main(example, slide="NSCLC-0747"):
    levels = f"{ROOT}/{slide}_levels.json"
    lv = json.load(open(levels))
    took = [(it, px[:, :666, :666]) for it, px in items(slide)][::4]
    with tempfile.NamedTemporaryFile() as f:
        for _, px in took:
            f.write(px.astype("u1").tobytes())
        f.flush()
        said = subprocess.run([example, f.name, levels], check=True, capture_output=True, text=True).stdout
    rust = np.array([json.loads(line) for line in said.splitlines()])
    python = np.array([[measure(px, lv)[k] for k in ORDER] for _, px in took])
    assert rust.shape == python.shape and set(ORDER) == set(RULES)
    for k, a, b in zip(ORDER, rust.T, python.T):
        print(f"{k:18} largest difference {np.abs(a - b).max():.4f}, spread of the numbers {b.std():.3f}")
    assert np.abs(rust - python).max() < 0.02


if __name__ == "__main__":
    main(*sys.argv[1:])
