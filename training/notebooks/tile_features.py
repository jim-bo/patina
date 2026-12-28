"""What a published network sees in each tile, kept in a file for each slide.

The notebook calls `features`. On a cluster the same work is a program, which
shares the slides out over its processes and leaves out what is there already:

    python tile_features.py --set sets/v2/set.json --out features

Needs PyTorch and transformers.
"""

import argparse
import os
import sys
from pathlib import Path

import numpy as np
import torch

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from patina_tiles import TrainingSet

# Meta's DINOv2, small, taught on everyday photographs. Apache-2.0.
ENCODER = "facebook/dinov2-small"


class Encoder:
    def __init__(self):
        from transformers import AutoModel

        self.device = "cuda" if torch.cuda.is_available() else "cpu"
        self.model = AutoModel.from_pretrained(ENCODER).eval().to(self.device)
        self.mean = torch.tensor([0.485, 0.456, 0.406], device=self.device)[:, None, None]
        self.sd = torch.tensor([0.229, 0.224, 0.225], device=self.device)[:, None, None]

    @torch.inference_mode()
    def __call__(self, pictures: torch.Tensor) -> np.ndarray:
        """768 numbers for each picture: of the whole, and the mean of its patches."""
        x = (pictures.to(self.device) / 255 - self.mean) / self.sd
        seen = self.model(pixel_values=x).last_hidden_state
        return torch.cat([seen[:, 0], seen[:, 1:].mean(1)], 1).float().cpu().numpy()


_encoder = None


def features(data: TrainingSet, tiles: np.ndarray, folder="features", batch=64) -> torch.Tensor:
    """A row of numbers for each of these tiles, made now if they are not in `folder`."""
    global _encoder
    rows = np.zeros((len(tiles), 768), dtype=np.float32)
    Path(folder).mkdir(parents=True, exist_ok=True)
    for number in np.unique(tiles["slide"]):
        file = Path(folder) / f"{data.slides[number]['id']}.npz"
        # By where a tile is, so that another version of the set can use it too.
        # The set cuts a slide the same way each time, for one tile size.
        known = {}
        if file.exists():
            with np.load(file) as had:
                known = dict(zip(map(tuple, had["at"].tolist()), had["features"]))
        mine = np.flatnonzero(tiles["slide"] == number)
        at = [(float(t["x"]), float(t["y"])) for t in tiles[mine]]
        new = [i for i, place in enumerate(at) if place not in known]
        if new:
            _encoder = _encoder or Encoder()
            loader = torch.utils.data.DataLoader(data.dataset(tiles[mine[new]]), batch_size=batch)
            made = np.concatenate([_encoder(pictures) for pictures, _ in loader])
            known.update(zip([at[i] for i in new], made))
            part = file.with_suffix(f".{os.getpid()}.tmp.npz")
            np.savez(part, at=np.array(list(known)), features=np.stack(list(known.values())))
            part.replace(file)
        rows[mine] = [known[place] for place in at]
    return torch.from_numpy(rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--set", required=True)
    parser.add_argument("--out", default="features")
    parser.add_argument("--storage", help="as for patina-server training-tiles")
    args = parser.parse_args()
    rank, world = int(os.environ.get("RANK", 0)), int(os.environ.get("WORLD_SIZE", 1))
    if torch.cuda.is_available():
        torch.cuda.set_device(int(os.environ.get("LOCAL_RANK", 0)))
    data = TrainingSet(args.set, storage=args.storage)
    for number in range(rank, len(data.slides), world):
        features(data, data.tiles[data.tiles["slide"] == number], args.out)
        print(f"process {rank}: {data.slides[number]['id']}", flush=True)
