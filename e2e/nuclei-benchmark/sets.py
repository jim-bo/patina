"""The image sets: where each comes from, and how its labels become one form.

A label file is a compressed .npz with
  labels    a map the size of the image: 0 is background, 1..n a nucleus
  centres   n x 2, in pixels, x first
  outlined  n flags: False where people drew only a box
  unsure    optional map: True where the labellers could not tell
"""
import csv
import hashlib
import io
import json
import os
import re
import time
import urllib.request
import zipfile
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
ROOT = Path(os.environ.get("NUC_BENCH", "/tmp/nuclei-benchmark"))
SEED = "patina-nuclei-1"

# um: the pixel size, "assumed" where the makers don't state it.
SETS = {
    "puma": {"title": "PUMA", "um": 0.2263, "rule": "outline", "group": "image"},
    "nucls": {"title": "NuCLS, corrected single-rater set", "um": 0.2, "rule": "centre", "group": "patient"},
    "ocelot": {"title": "OCELOT 2023", "um": 0.1943, "rule": "centre", "group": "patient"},
    "pancan": {"title": "Pan-Cancer-Nuclei-Seg, the images corrected by hand", "um": 0.25, "rule": "outline", "group": "patient"},
    "nuinsseg": {"title": "NuInsSeg, human part", "um": 0.25, "assumed": True, "rule": "outline", "group": "image"},
    "pannuke": {"title": "PanNuke, fold 3", "um": 0.25, "rule": "outline", "group": "image"},
    "cellbindb": {"title": "CellBinDB, human H&E part", "um": 0.25, "assumed": True, "rule": "outline", "group": "image"},
    "tcga": {"title": "TCGA fields without labels", "um": 0.25, "rule": None, "group": "patient"},
}
ZENODO = "https://zenodo.org/api/records/{}/files/{}/content"
FILES = {
    "puma": [
        (ZENODO.format(15050523, "01_training_dataset_tif_ROIs.zip"), "images.zip", "1e16d440f0f94156fd5c0ea3f082bd90"),
        (ZENODO.format(15050523, "01_training_dataset_geojson_nuclei.zip"), "labels.zip", "1f695c66db9461251c581e850f73c044"),
    ],
    "ocelot": [(ZENODO.format(8417503, "ocelot2023_v1.0.1.zip"), "all.zip", "215230295b0440b4dc356519ef9ff644")],
    "nuinsseg": [(ZENODO.format(10518968, "NuInsSeg.zip"), "all.zip", "08f9a33e23e983d82ee93aa58e69d095")],
    "cellbindb": [(ZENODO.format(14312044, "CellBinDB.zip"), "all.zip", "e770f1287619eb45e74d131430e20fe5")],
    "pancan": [(
        "https://huggingface.co/datasets/MedOtter/Pan-Cancer-Nuclei-Seg/resolve/2b7c155ecb4e77f936a8a315a61cd15d3cf42a09/data/train-00000-of-00001.parquet",
        "all.parquet", "2e1a81ad363fbecb244e03d87c1c568f",
    )],
    "pannuke": [(
        "https://huggingface.co/datasets/RationAI/PanNuke/resolve/main/data/fold3-00000-of-00001.parquet",
        "fold3.parquet", "7338162ff1c46e76917a58f9cfb66947",
    )],
}
# The folders of NuCLS's corrected single-rater set, on its authors' Google Drive.
NUCLS = {"images": "1IyFVpB87VnX1Xjshyoj9TfpwPgTdorcF", "labels": "1ovjc4bLlzNS5y0kOq3eN6tvH0mAywXvG"}
FIELD = 512  # pixels across, of a TCGA field


def order(*parts):
    """A fixed order that looks random."""
    return hashlib.sha256("|".join((SEED, *map(str, parts))).encode()).hexdigest()


def tried(work, waits=(5, 30, 120)):
    """What work() gives. A busy server gets a few more tries, each after a longer wait."""
    for wait in waits:
        try:
            return work()
        except OSError as e:
            print(f"{e}; trying again in {wait} s", flush=True)
            time.sleep(wait)
    return work()


def get(url):
    def once():
        with urllib.request.urlopen(url, timeout=120) as r:
            return r.read()

    return tried(once)


def save(url, path):
    def once():
        with urllib.request.urlopen(url, timeout=120) as r, open(path, "wb") as f:
            while block := r.read(1 << 20):
                f.write(block)

    tried(once)


def archive(name):
    """Downloads a set's files once and checks them. Returns their paths."""
    out = []
    for url, file, md5 in FILES[name]:
        path = ROOT / "downloads" / name / file
        if not path.exists():
            path.parent.mkdir(parents=True, exist_ok=True)
            part = path.with_suffix(".part")
            save(url, part)
            part.rename(path)
        with open(path, "rb") as f:
            if (have := hashlib.file_digest(f, "md5").hexdigest()) != md5:
                raise SystemExit(f"{path}: checksum {have}, expected {md5}")
        out.append(path)
    return out


def drive_folder(i):
    page = get(f"https://drive.google.com/embeddedfolderview?id={i}#list").decode()
    return {n: f for f, n in re.findall(r'id="entry-([^"]+)".*?flip-entry-title">([^<]*)', page, re.S)}


def drive_file(i):
    return get(f"https://drive.usercontent.google.com/download?id={i}&export=download&confirm=t")


def listed(name):
    with open(HERE / "lists" / f"{name}.csv", newline="") as f:
        return list(csv.DictReader(f))


def share(rows):
    """This machine's part of a list, when SHARD says there are more, such as 2/6."""
    k, n = map(int, os.environ.get("SHARD", "1/1").split("/"))
    return rows[k - 1 :: n]


def from_map(m, unsure=None):
    """The label form, from a map with any numbers in it."""
    from scipy import ndimage

    ids, flat = np.unique(m, return_inverse=True)
    lab = flat.reshape(m.shape).astype(np.int32)
    if ids[0] != 0:
        lab += 1
    n = int(lab.max())
    at = np.array(ndimage.center_of_mass(np.ones_like(lab), lab, range(1, n + 1))).reshape(-1, 2)
    out = {"labels": lab, "centres": at[:, ::-1] + 0.5, "outlined": np.ones(n, bool)}
    return out | ({"unsure": unsure} if unsure is not None else {})


def from_rings(rings, size, outlined=None):
    """The label form, from outlines in pixels. Where two overlap, the later one wins."""
    lab = np.zeros(size[::-1], np.int32)
    centres = []
    for k, ring in enumerate(rings, 1):
        fill(lab, ring, k)
        centres.append(ring_centre(ring))
    return {
        "labels": lab,
        "centres": np.array(centres, float).reshape(-1, 2),
        "outlined": np.ones(len(rings), bool) if outlined is None else np.array(outlined, bool),
    }


def fill(lab, ring, k):
    """Gives the pixels whose middle is inside the outline the number k. Pillow's
    polygons also take pixels the outline only touches, which made every nucleus larger."""
    x0, y0 = np.asarray(ring, float).T
    x1, y1 = np.roll(x0, -1), np.roll(y0, -1)
    h, w = lab.shape
    for row in range(max(0, int(np.floor(y0.min()))), min(h, int(np.ceil(y0.max())))):
        y = row + 0.5
        cut = (y0 <= y) != (y1 <= y)
        at = np.sort(x0[cut] + (y - y0[cut]) * (x1[cut] - x0[cut]) / (y1[cut] - y0[cut]))
        for a, b in np.ceil(at - 0.5).clip(0, w).astype(int).reshape(-1, 2):
            lab[row, a:b] = k


def ring_centre(ring):
    p = np.asarray(ring, float)
    p, o = p - p[0], p[0]
    q = np.roll(p, -1, 0)
    cross = p[:, 0] * q[:, 1] - q[:, 0] * p[:, 1]
    if abs(cross.sum()) < 1e-9:
        return p.mean(0) + o
    return ((p + q) * cross[:, None]).sum(0) / (3 * cross.sum()) + o


def puma(rows):
    from PIL import Image

    images, labels = (zipfile.ZipFile(p) for p in archive("puma"))
    for r in rows:
        im = Image.open(io.BytesIO(images.read(f"01_training_dataset_tif_ROIs/{r['id']}.tif"))).convert("RGB")
        text = labels.read(f"01_training_dataset_geojson_nuclei/{r['id']}_nuclei.geojson")
        rings = []
        for f in json.loads(text)["features"]:
            g = f["geometry"]
            parts = g["coordinates"] if g["type"] == "MultiPolygon" else [g["coordinates"]]
            rings.append(max((p[0] for p in parts), key=len))
        yield r["id"], im, from_rings(rings, im.size)


def ocelot(rows):
    from PIL import Image

    top, files = "ocelot2023_v1.0.1", zipfile.ZipFile(archive("ocelot")[0])
    for r in rows:
        im = Image.open(io.BytesIO(files.read(f"{top}/images/{r['file']}.jpg"))).convert("RGB")
        lines = files.read(f"{top}/annotations/{r['file']}.csv").decode().split()
        at = np.array([list(map(float, n.split(",")[:2])) for n in lines]).reshape(-1, 2)
        yield r["id"], im, {"labels": np.zeros(im.size[::-1], np.int32), "centres": at + 0.5, "outlined": np.zeros(len(at), bool)}


def nuinsseg(rows):
    from PIL import Image
    import tifffile

    z = zipfile.ZipFile(archive("nuinsseg")[0])
    have = set(z.namelist())
    for r in rows:
        organ, name = r["file"].split("/")
        im = Image.open(io.BytesIO(z.read(f"{organ}/tissue images/{name}.png"))).convert("RGB")
        # The folder the authors say to score with. In "label masks" an overlap of two
        # nuclei has a number of its own, so it would count as a third.
        lab = tifffile.imread(io.BytesIO(z.read(f"{organ}/label masks modify/{name}.tif")))
        vague = f"{organ}/vague areas/mask binary/{name}.png"
        unsure = np.asarray(Image.open(io.BytesIO(z.read(vague))).convert("L")) > 0 if vague in have else None
        yield r["id"], im, from_map(lab, unsure)


def cellbindb(rows):
    from PIL import Image
    import tifffile

    z = zipfile.ZipFile(archive("cellbindb")[0])
    names = {n.rsplit("/", 1)[-1]: n for n in z.namelist()}
    for r in rows:
        im = Image.fromarray(tifffile.imread(io.BytesIO(z.read(names[f"{r['id']}-img.tif"])))).convert("RGB")
        yield r["id"], im, from_map(tifffile.imread(io.BytesIO(z.read(names[f"{r['id']}-instancemask.tif"]))))


def pannuke(rows):
    from PIL import Image
    import pyarrow.parquet as pq

    table = pq.read_table(archive("pannuke")[0], columns=["image", "instances"])
    for r in rows:
        row = table.slice(int(r["row"]), 1).to_pylist()[0]
        im = Image.open(io.BytesIO(row["image"]["bytes"])).convert("RGB")
        lab = np.zeros(im.size[::-1], np.int32)
        for k, nucleus in enumerate(row["instances"], 1):
            lab[np.asarray(Image.open(io.BytesIO(nucleus["bytes"])))] = k
        yield r["id"], im, from_map(lab)


def pancan(rows):
    """The table says each image is 100 µm wide. It isn't: next to the slides, they are the middle 64 µm
    of such a square, 256 pixels of 0.25 µm, as the paper says. Slides scanned at 0.5 µm were enlarged."""
    from PIL import Image
    import pyarrow.parquet as pq

    table = pq.read_table(archive("pancan")[0], columns=["image", "instance_mask"])
    for r in rows:
        row = table.slice(int(r["row"]), 1).to_pylist()[0]
        im = Image.open(io.BytesIO(row["image"]["bytes"])).convert("RGB")
        yield r["id"], im, from_map(np.asarray(Image.open(io.BytesIO(row["instance_mask"]["bytes"]))).astype(np.int32))


def nucls(rows):
    from concurrent.futures import ThreadPoolExecutor
    from PIL import Image

    def one(r):
        im = Image.open(io.BytesIO(drive_file(r["image_id"]))).convert("RGB")
        rings, outlined = [], []
        for n in csv.DictReader(io.StringIO(drive_file(r["label_id"]).decode())):
            x0, y0, x1, y1 = (float(n[k]) for k in ("xmin", "ymin", "xmax", "ymax"))
            drawn = n["type"] == "polyline" and n["coords_x"].count(",") > 1
            if drawn:
                rings.append(list(zip(map(float, n["coords_x"].split(",")), map(float, n["coords_y"].split(",")))))
            else:
                rings.append([(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
            outlined.append(drawn)
        return r["id"], im, from_rings(rings, im.size, outlined)

    with ThreadPoolExecutor(4) as pool:
        yield from pool.map(one, rows)


def open_slide(series):
    from wsidicom import WsiDicom

    return WsiDicom.open(f"s3://idc-open-data/{series}/", file_options={"s3": {"anon": True}})


def tcga(rows):
    from concurrent.futures import ThreadPoolExecutor

    def one(r):
        with open_slide(r["series"]) as slide:
            return r["id"], slide.read_region((int(r["x"]), int(r["y"])), 0, (FIELD, FIELD)).convert("RGB"), None

    with ThreadPoolExecutor(16) as pool:
        yield from pool.map(one, rows)


READ = {"puma": puma, "nucls": nucls, "ocelot": ocelot, "pancan": pancan, "nuinsseg": nuinsseg, "pannuke": pannuke, "cellbindb": cellbindb, "tcga": tcga}
