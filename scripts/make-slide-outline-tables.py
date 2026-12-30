#!/usr/bin/env python3
"""List the outlines people drew on TCGA slides and put on Zenodo, for the catalog.

    scripts/make-slide-outline-tables.py FOLDER

FOLDER holds each record's zip files in a folder named by its number, or gets
them. Writes, with one row for each slide of the catalog that has outlines:

- catalog/tables/tcga-*-tumour-outlines.tsv: tumour areas (record 5320076);
- catalog/tables/tcga-*-lymphoid-structures.tsv: tertiary lymphoid structures
  and germinal centres (record 10614928).

Says what it left out: empty files, and tumour outlines whose rings don't cover
what their own tiles do, so that they can't be told apart. Reads those files as
`read_outline_csv` in crates/patina-catalog/src/layers.rs does. Run
`scripts/make-idc-entries.py slide-outlines` after it.
"""

import collections
import csv
import math
import sys
import urllib.request
import zipfile
from multiprocessing import Pool
from pathlib import Path

RECORDS = "https://zenodo.org/records/"
STUDIES = ("BLCA BRCA CESC CRC ESCA GBM HNSC KIRC KIRP LGG LIHC LUAD LUSC OV PAAD PCPG PRAD SARC SKCM "
           "STAD THCA THYM UCEC").split()
# Pieces of fewer pixels are left over from cutting an outline.
SPECK = 16_000
# So are those smaller than this part of the largest ring of their shape.
LEFTOVER = 0.01
TABLES = Path(__file__).resolve().parent.parent / "catalog" / "tables"


def area(ring):
    return abs(sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(ring, ring[1:] + ring[:1]))) / 2


def size(shape):
    return [max(p[i] for p in shape) - min(p[i] for p in shape) for i in (0, 1)]


def rings(shape):
    steps = [math.dist(p, q) for p, q in zip(shape, shape[1:])]
    usual = sorted(steps)[len(steps) // 2] if steps else 0
    out, start = [], 0
    for k, step in enumerate(steps):
        if step > 4 * max(math.dist(shape[k], shape[start]), 1) and step > 2 * usual \
                and len(set(shape[start:k + 1])) >= 3:
            out.append(shape[start:k + 1])
            start = k + 1
    out = [r for r in [*out, shape[start:]] if len(set(r)) >= 3]
    return [r for r in out if area(r) >= LEFTOVER * max(map(area, out))]


def holds(ring, point):
    (x, y), inside = point, False
    for (x1, y1), (x2, y2) in zip(ring, ring[1:] + ring[:1]):
        if (y1 > y) != (y2 > y) and x < (x2 - x1) * (y - y1) / (y2 - y1) + x1:
            inside = not inside
    return inside


def read(text):
    """The number of outlines in a file, and how much of its tiles' area they cover."""
    shapes = []
    for line in text.splitlines():
        if line.startswith("X_base"):
            shapes.append([])
        elif line.strip():
            x, y = line.split(",")
            shapes[-1].append((float(x), float(y)))
    shapes = [s for s in shapes if s]
    squares = collections.Counter(round(size(s)[0]) for s in shapes
                                  if len(set(s)) == 4 and abs(size(s)[0] - size(s)[1]) < 2)
    side, n = max(squares.items(), key=lambda x: (x[1], x[0]), default=(0, 0))
    tiles = [n >= 5 and max(size(s)) <= side + 2 for s in shapes]
    found, covered = 0, 0
    for shape, tile in zip(shapes, tiles):
        if tile:
            continue
        rs = rings(shape)
        for i, r in enumerate(rs):
            hole = sum(holds(q, r[0]) for j, q in enumerate(rs) if j != i) % 2
            found += not hole and area(r) >= SPECK
            covered += area(r) * (-1 if hole else 1)
    tiled = sum(area(s) for s, tile in zip(shapes, tiles) if tile)
    return found, covered / tiled if tiled else 1


def had(folder, record, name):
    """A file of a record, downloaded if it is not in the folder."""
    path = folder / record / name
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        ask = urllib.request.Request(f"{RECORDS}{record}/files/{name}", headers={"User-Agent": "patina-catalog"})
        with urllib.request.urlopen(ask, timeout=120) as r:
            path.write_bytes(r.read())
    return path


def archive(job):
    folder, study = job
    path = had(folder, "5320076", f"{study}.zip")
    out, left = {}, collections.Counter()
    with zipfile.ZipFile(path) as z:
        for f in z.infolist():
            name = f.filename.rsplit("/", 1)[-1]
            if not name.startswith("TCGA-") or not name.endswith(".csv"):
                continue
            try:
                found, cover = read(z.read(f).decode())
            except (ValueError, IndexError):
                left["unreadable"] += 1
                continue
            if not found:
                left["empty"] += 1
            elif not 0.95 <= cover <= 1.05:
                left["unclear"] += 1
            else:
                old = out.get(name.split(".")[0])
                if old:
                    left["second file of a slide"] += 1
                if not old or f.file_size > old[1]:
                    out[name.split(".")[0]] = (f"{study}.zip#{f.filename}", f.file_size, found)
    return out, left


def lymphoid(folder):
    """The files with lymphoid structures, by slide, in ASAP's XML. Those in
    `annotations_svs_spacings` are in the slides' own pixels."""
    out, left = {}, collections.Counter()
    with zipfile.ZipFile(had(folder, "10614928", "data.zip")) as z:
        for f in z.infolist():
            if not f.filename.startswith("data/annotations_svs_spacings/TCGA-"):
                continue
            n = z.read(f).count(b"<Annotation ")
            if n:
                out[f.filename.rsplit("/", 1)[-1].split(".")[0]] = (f"data.zip#{f.filename}", f.file_size, n)
            else:
                left["empty"] += 1
    return out, left


def tables(name, record, files, left):
    for old in TABLES.glob(f"tcga-*-{name}.tsv"):
        old.unlink()
    total = 0
    for table in sorted(TABLES.glob("tcga-*.tsv")):
        with table.open() as f:
            head = f.readline()
            slides = list(csv.DictReader(f, delimiter="\t")) if head[0] == "#" else []
        if not slides or "modality" not in slides[0]:
            continue
        rows = [(s["case"], s["slide"], s["width"], s["height"], *files.pop(s["slide"]))
                for s in slides if s["modality"] == "Slide" and s["slide"] in files]
        if not rows:
            continue
        total += len(rows)
        with (TABLES / f"{table.stem}-{name}.tsv").open("w") as f:
            f.write(f"# Zenodo {record}, listed by scripts/make-slide-outline-tables.py. "
                    "series is the archive and the file in it.\n")
            f.write("series\tcase\tslide\tsize\tshapes\twidth\theight\n")
            for case, slide, w, h, series, bytes_, found in rows:
                f.write(f"{series}\t{case}\t{slide}\t{bytes_}\t{found}\t{w}\t{h}\n")
        print(table.stem, name, len(rows))
    print(f"{name}: {total} slides; left out: {dict(left)}; not in the catalog: {len(files)}")


def main():
    folder = Path(sys.argv[1])
    with Pool(4) as p:
        got = p.map(archive, [(folder, s) for s in STUDIES], chunksize=1)
    files, left = {}, collections.Counter()
    for out, l in got:
        files.update(out)
        left += l
    tables("tumour-outlines", "5320076", files, left)
    tables("lymphoid-structures", "10614928", *lymphoid(folder))


if __name__ == "__main__":
    main()
