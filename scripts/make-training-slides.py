"""Six small made-up slides, and their list, for the tests of training.

    python scripts/make-training-slides.py FOLDER [fluorescence]

Needs numpy and tifffile.
"""

import sys

import numpy as np
import tifffile

folder, fluorescence = sys.argv[1], "fluorescence" in sys.argv[2:]
rng = np.random.default_rng(1)


def stained(i):
    """Pink or purple tissue with dark nuclei, on glass."""
    image = np.full((1792, 1792, 3), 243, np.uint8)
    image[224:1568, 224:1568] = [(215, 100, 175), (150, 90, 190)][i % 2]
    for y, x in rng.integers(240, 1540, (1500, 2)):
        image[y : y + 12, x : x + 12] = (70, 45, 120)
    return image + rng.integers(-12, 12, image.shape)


def glowing(i):
    """DAPI, CD8 and autofluorescence, brighter on one slide than on another."""
    image = np.full((1792, 1792, 3), 6)
    image[224:1568, 224:1568] = (20, 15, 12)
    for k, (y, x) in enumerate(rng.integers(240, 1540, (1500, 2))):
        image[y : y + 12, x : x + 12, 0] = 150
        if k % 5 == 0:
            image[y : y + 12, x : x + 12, 1] = 170
    return (image + rng.integers(-3, 3, image.shape)) * (0.7 + 0.12 * i)


rows = ["uri,id,patient,group,data"]
for i in range(6):
    image = np.clip(glowing(i) if fluorescence else stained(i), 0, 255).astype(np.uint8)
    about = {
        "axes": "YXS",
        "PhysicalSizeX": 0.5,
        "PhysicalSizeXUnit": "µm",
        "PhysicalSizeY": 0.5,
        "PhysicalSizeYUnit": "µm",
    }
    kept = {"tile": (256, 256), "photometric": "rgb"}
    if fluorescence:
        image = image.transpose(2, 0, 1)
        about |= {"axes": "CYX", "Channel": {"Name": ["DAPI", "CD8", "Autofluorescence"]}}
        kept["photometric"] = "minisblack"
    with tifffile.TiffWriter(f"{folder}/{i}.ome.tif") as f:
        f.write(image, metadata=about, subifds=1, **kept)
        f.write(image[..., ::2, ::2] if fluorescence else image[::2, ::2], subfiletype=1, **kept)
    rows.append(f"{i}.ome.tif,{i},P{i},{'ab'[i % 2]},public")
with open(f"{folder}/list.csv", "w") as f:
    f.write("\n".join(rows) + "\n")
