#!/usr/bin/env python3
"""Write models.json for a folder of Patina models, as Patina's model
download reads it: every model card (<name>.json) with its ONNX file, and
each file's size and SHA-256.

    python3 scripts/make-models-manifest.py ~/patina-models

Publish the folder's .onnx, .json and models.json files together (the
models workflow puts them in a GitHub release); Patina downloads them with
Analyze > Download models, or reads the folder directly as a source.
"""

import hashlib
import json
import os
import sys


def entry(folder, name):
    path = os.path.join(folder, name)
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return {"name": name, "size": os.path.getsize(path), "sha256": h.hexdigest()}


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    folder = sys.argv[1]
    models = []
    for card_name in sorted(os.listdir(folder)):
        if not card_name.endswith(".json") or card_name == "models.json":
            continue
        with open(os.path.join(folder, card_name)) as f:
            card = json.load(f)
        if "file" not in card or "name" not in card:
            continue
        models.append({
            "name": card["name"],
            "title": card.get("title", ""),
            "licence": card.get("licence", ""),
            "training_data_licence": card.get("training_data_licence", ""),
            "files": [entry(folder, card_name), entry(folder, card["file"])],
        })
    if not models:
        sys.exit(f"no model cards in {folder}")
    with open(os.path.join(folder, "models.json"), "w") as f:
        json.dump({"version": 1, "models": models}, f, indent=2)
        f.write("\n")
    print(f"models.json: {', '.join(m['name'] for m in models)}")


if __name__ == "__main__":
    main()
