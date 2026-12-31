"""How closely people agree with each other on where nuclei are, into results/people.csv.

    python people.py

NuCLS has 54 fields of 5 breast cancer patients that six pathologists each marked on their
own, without a program's suggestions (its "unbiased control"). Each pair is scored like a method against
people: centres within 3 µm, each used once. Pan-Cancer-Nuclei-Seg has 27 images from its 14 studies that three
students each outlined on their own, also without suggestions. They are in the makers' archive, not in the copy `sets.py` reads.
"""
import csv
import io
import itertools
import re
import statistics
import tarfile
from concurrent.futures import ThreadPoolExecutor

import numpy as np
from score import REACH_UM, by_centre, count, f1
from sets import HERE, SETS, drive_file, drive_folder, from_map, get

FOLDER = "1OF9Herx3aHH2HQ0RBt0ge4Pq7MFPIcvU"  # Control, raw, csv
WHO = ("SP.2", "SP.3", "JP.1", "JP.2", "JP.5", "JP.6")  # senior and junior pathologists
SLIDE_UM, IMAGE_UM = 0.25, 0.2
PANCAN = ("https://stonybrookmedicine.app.box.com/index.php?rm=box_download_shared_file"
          "&vanity_name=cnn-nuclear-segmentations-2019&file_id=f_586046955275")


def read(item):
    name, i = item
    person, _, field = name.removesuffix(".csv").split("_#_")
    left, top, bottom, right = map(int, re.search(r"left-(\d+)_top-(\d+)_bottom-(\d+)_right-(\d+)", field).groups())
    boxes = [[float(n[k]) for k in ("xmin", "ymin", "xmax", "ymax")] for n in csv.DictReader(io.StringIO(drive_file(i).decode()))]
    b = np.array(boxes).reshape(-1, 4)
    # Everyone's field has slightly other edges, so compare places on the slide.
    at = (b[:, :2] + b[:, 2:]) / 2 * IMAGE_UM / SLIDE_UM + [left, top]
    return person, field[:12], np.array([left, top]), np.array([right, bottom]), at


def pancan():
    from PIL import Image

    maps, patient = {}, {}
    with tarfile.open(fileobj=io.BytesIO(get(PANCAN))) as t:
        for m in t:
            if at := re.search(r"/(\d+)_labeled_mask_common([012])\.png$", m.name):
                maps[at[2], at[1]] = from_map(np.asarray(Image.open(io.BytesIO(t.extractfile(m).read()))).astype(np.int32))
            elif m.name.endswith("readme.txt"):
                patient = {n: p for n, p in re.findall(r"^(\d+),\w+,(TCGA-\w\w-\w{4})", t.extractfile(m).read().decode(), re.M)}
    images = sorted({i for _, i in maps})
    for one, other in itertools.combinations("012", 2):
        both, there, theirs = np.sum([count(maps[one, i], maps[other, i], "centre", SETS["pancan"]["um"]) for i in images], 0)
        yield {"set": "pancan", "one": f"student {one}", "other": f"student {other}", "fields": len(images),
               "patients": len({patient[i] for i in images}), "both": both, "marked_by_one": there, "marked_by_other": theirs,
               "f1": round(float(f1(both, there, theirs)), 4)}


def main():
    files = [(n, i) for n, i in drive_folder(FOLDER).items() if n.split("_#_")[0] in WHO]
    with ThreadPoolExecutor(4) as pool:
        fields = list(pool.map(read, files))
    lines = []
    for one, other in itertools.combinations(WHO, 2):
        total, n, patients = np.zeros(3, int), 0, set()
        for _, patient, low, high, a in (f for f in fields if f[0] == one):
            near = [f for f in fields if f[:2] == (other, patient) and abs(f[2] - low).max() < 60]
            if not near:
                continue
            _, _, low2, high2, b = min(near, key=lambda f: abs(f[2] - low).sum())
            low2, high2 = np.maximum(low, low2), np.minimum(high, high2)
            a, b = (p[((p >= low2) & (p <= high2)).all(1)] for p in (a, b))
            total += [len(by_centre(a, b, REACH_UM / SLIDE_UM)), len(a), len(b)]
            n += 1
            patients.add(patient)
        lines.append({"set": "nucls", "one": one, "other": other, "fields": n, "patients": len(patients), "both": total[0],
                      "marked_by_one": total[1], "marked_by_other": total[2], "f1": round(float(f1(*total)), 4)})
    lines += pancan()
    with open(HERE / "results/people.csv", "w", newline="") as f:
        w = csv.DictWriter(f, lines[0], lineterminator="\n")
        w.writeheader()
        w.writerows(lines)
    for name in ("nucls", "pancan"):
        print(name, "middle pair", statistics.median(r["f1"] for r in lines if r["set"] == name))


if __name__ == "__main__":
    main()
