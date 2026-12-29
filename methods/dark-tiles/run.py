# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy>=2,<3", "openslide-bin==4.0.1.2", "openslide-python==1.4.7"]
# ///
"""An example outside method: how dark is each tile of a slide?

Patina sets PATINA_JOB_DIR. This reads request.json there, prints its progress,
and writes its results to the folder the request calls `out`. The contract is in
docs/outside-methods.md.
"""

import json
import os
from pathlib import Path

import numpy as np
import openslide


def main():
    request = json.loads((Path(os.environ["PATINA_JOB_DIR"]) / "request.json").read_text())
    out = Path(request["out"])
    side, top = request["params"]["tile_px"], request["params"]["top"]
    slide = openslide.OpenSlide(request["slide"]["path"])
    width, height = slide.dimensions
    # The smallest picture of the slide that still gives a tile 16 pixels.
    level = slide.get_best_level_for_downsample(side / 16)
    scale = slide.level_downsamples[level]
    across = max(1, round(side / scale))

    tiles, scores = [], []
    rows = range(0, height, side)
    for done, y in enumerate(rows):
        strip = slide.read_region((0, y), level, (slide.level_dimensions[level][0], across))
        pixels = np.asarray(strip, dtype=np.float32)
        # Where the scanner saved nothing, the slide is see-through: call it white.
        seen = pixels[..., 3:] / 255
        grey = (pixels[..., :3] * seen + 255 * (1 - seen)).mean(axis=2)
        for x in range(0, width, side):
            tile = grey[:, round(x / scale) : round(x / scale) + across]
            if tile.size:
                # Tiles at the right and bottom edges end where the slide does.
                tiles.append([x, y, min(side, width - x), min(side, height - y)])
                scores.append(round(1 - float(tile.mean()) / 255, 4))
        print(json.dumps({"done": done + 1, "total": len(rows), "message": "Reading tiles"}))

    darkest = sorted(range(len(tiles)), key=lambda i: -scores[i])[:top]
    points = [
        {"x": x + w / 2, "y": y + h / 2, "score": scores[i]}
        for i in darkest
        for x, y, w, h in [tiles[i]]
    ]
    save = lambda name, value: (out / name).write_text(json.dumps(value))
    save("prediction_map.json", {"channels": ["Darkness"], "tiles": tiles, "values": scores})
    save("scored_points.json", {"name": "darkest", "points": points})
    save("summary.json", {"values": [{"name": "Mean darkness", "value": float(np.mean(scores))}]})
    save("provenance.json", {"openslide": openslide.__library_version__, "device": "cpu"})


if __name__ == "__main__":
    main()
