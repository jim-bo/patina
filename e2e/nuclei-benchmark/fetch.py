"""Fetches the listed images and puts their labels into one form.

    python fetch.py [SET...]      into $NUC_BENCH/images and $NUC_BENCH/labels

With SHARD=2/6, only the second sixth of each list. What is there already is
kept. Images and labels are checked against pixels.json, so everyone scores the
same ones; --note writes that file.
"""
import hashlib
import json
import sys

import numpy as np
from sets import HERE, READ, ROOT, listed, share


def main(names, note):
    known_at = HERE / "pixels.json"
    known = json.loads(known_at.read_text()) if known_at.exists() else {}
    wrong = []
    for name in names or READ:
        images, labels = ROOT / "images" / name, ROOT / "labels" / name
        for d in (images, labels):
            d.mkdir(parents=True, exist_ok=True)
        rows = [r for r in share(listed(name)) if note or not (images / f"{r['id']}.png").exists()]
        nuclei = 0
        for i, im, lab in READ[name](rows) if rows else ():
            seen = {name: np.asarray(im)} | ({f"{name} labels": lab["labels"].astype("<i4")} if lab else {})
            for what, pixels in seen.items():
                digest = hashlib.sha256(pixels.tobytes()).hexdigest()[:16]
                if note:
                    known.setdefault(what, {})[i] = digest
                elif known[what][i] != digest:
                    wrong.append(f"{what} {i}")
            if lab:
                np.savez_compressed(labels / f"{i}.npz", **lab)
                nuclei += len(lab["centres"])
            im.save(images / f"{i}.png")
        print(f"{name}: {len(rows)} images fetched, {nuclei} labelled nuclei", flush=True)
        if note:
            known_at.write_text(json.dumps(known, indent=0, sort_keys=True) + "\n")
    if wrong:
        sys.exit("not the images that were listed: " + ", ".join(wrong))


if __name__ == "__main__":
    args = sys.argv[1:]
    main([a for a in args if a != "--note"], "--note" in args)
