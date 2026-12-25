"""Six small made-up slides, and their list, for the tests of training.

    python scripts/make-training-slides.py FOLDER

Needs numpy and tifffile.
"""

import sys

import numpy as np
import tifffile

folder = sys.argv[1]
rng = np.random.default_rng(1)
rows = ["uri,id,patient,group,data"]
for i in range(6):
    # Pink or purple tissue with dark nuclei, on glass.
    colour = [(215, 100, 175), (150, 90, 190)][i % 2]
    image = np.full((1792, 1792, 3), 243, np.uint8)
    image[224:1568, 224:1568] = colour
    for y, x in rng.integers(240, 1540, (1500, 2)):
        image[y : y + 12, x : x + 12] = (70, 45, 120)
    noise = rng.integers(-12, 12, image.shape)
    image = np.clip(image + noise, 0, 255).astype(np.uint8)
    about = {
        "axes": "YXS",
        "PhysicalSizeX": 0.5,
        "PhysicalSizeXUnit": "µm",
        "PhysicalSizeY": 0.5,
        "PhysicalSizeYUnit": "µm",
    }
    kept = {"tile": (256, 256), "photometric": "rgb"}
    with tifffile.TiffWriter(f"{folder}/{i}.ome.tif") as f:
        f.write(image, metadata=about, subifds=1, **kept)
        f.write(image[::2, ::2], subfiletype=1, **kept)
    rows.append(f"{i}.ome.tif,{i},P{i},{'ab'[i % 2]},public")
with open(f"{folder}/list.csv", "w") as f:
    f.write("\n".join(rows) + "\n")
