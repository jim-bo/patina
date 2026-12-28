"""Tiles of a Patina training set, for a program that trains a network.

    from patina_tiles import Tiles

    with Tiles("set.json", balance="slides", seed=1, start=step * batch) as tiles:
        for tile in tiles:
            tile.pixels   # uint8 array, height x width x 3

Patina reads the slides, in a process of its own (`patina-server
training-tiles`), so whatever it opens can be trained on. The order depends on
the set, the balance and the seed alone: to go on after a stop, start at the
step where it stopped. Needs numpy.

`TrainingSet` reads the set itself: its slides, and a table of its tiles to choose
from.
"""

import json
import os
import shutil
import signal
import struct
import subprocess
import tempfile
from typing import Iterator, NamedTuple, Optional

import numpy as np

_HEAD = struct.Struct("<QIIII")


def program() -> str:
    """The patina-server that reads the slides."""
    named = os.environ.get("PATINA_SERVER_PROGRAM", "patina-server")
    found = shutil.which(named)
    if not found:
        raise FileNotFoundError(
            f"{named} is not here: put patina-server on the PATH, or its place in PATINA_SERVER_PROGRAM"
        )
    return found


class Tile(NamedTuple):
    """One tile. `pixels` is None when it could not be read; `error` says why."""

    step: int
    slide: int
    tile: int
    pixels: Optional[np.ndarray]
    error: Optional[str]


class Tiles:
    """An iterator over the tiles of a set, for ever unless told otherwise.

    `held_out` without a `balance` gives each held-out tile once. `pick` gives
    the tiles it lists, in that order: rows of `TrainingSet.tiles`, or pairs of a
    slide's number and a tile's. `start` and `end` count over all processes
    together. `about` is what the stream says of itself: the set's id, its data
    tag, the slides. `environment` adds to that of the reader, such as the
    PATINA_SERVER and PATINA_TOKEN of a server that has the slides.
    """

    def __init__(
        self,
        training_set: str,
        *,
        held_out: bool = False,
        balance: Optional[str] = None,
        pick=None,
        seed: int = 0,
        rank: int = 0,
        world: int = 1,
        start: int = 0,
        end: Optional[int] = None,
        storage: Optional[str] = None,
        threads: Optional[int] = None,
        patina: Optional[str] = None,
        environment: Optional[dict] = None,
    ):
        command = [patina or program()]
        command += ["training-tiles", "--set", str(training_set)]
        if balance:
            command += ["--balance", balance]
        command += ["--seed", str(seed), "--rank", str(rank), "--world", str(world)]
        command += ["--start", str(start)]
        if end is not None:
            command += ["--end", str(end)]
        if held_out:
            command.append("--held-out")
        if storage:
            command += ["--storage", str(storage)]
        listed = None
        if pick is not None:
            pairs = [[int(t[0]), int(t[1])] for t in pick]
            listed = tempfile.NamedTemporaryFile("w", suffix=".json")
            json.dump(pairs, listed)
            listed.flush()
            command += ["--pick", listed.name]
        env = {**os.environ, **(environment or {})}
        if threads:
            env["RAYON_NUM_THREADS"] = str(threads)
        # A signal that tells the training to stop in good order must not stop
        # the reader first: Ctrl-C reaches a whole session, and Slurm's SIGTERM
        # every process of the job. The reader ends when nobody reads.
        self._process = subprocess.Popen(
            command,
            stdout=subprocess.PIPE,
            env=env,
            start_new_session=True,
            preexec_fn=lambda: signal.signal(signal.SIGTERM, signal.SIG_IGN),
        )
        head = self._process.stdout.readline()
        if listed:
            listed.close()  # read by now
        if not head:
            raise RuntimeError(f"patina-server stopped with code {self._process.wait()}")
        self.about = json.loads(head)
        self._shape = (self.about["tile"], self.about["tile"], self.about["channels"])

    def __iter__(self) -> Iterator[Tile]:
        return self

    def __next__(self) -> Tile:
        head = self._process.stdout.read(_HEAD.size)
        if not head:
            if self._process.wait() != 0:
                raise RuntimeError(f"patina-server stopped with code {self._process.returncode}")
            raise StopIteration
        step, slide, tile, ok, size = _HEAD.unpack(head)
        # A buffer that can be written, as PyTorch wants.
        body = bytearray(size)
        if self._process.stdout.readinto(body) != size:
            raise RuntimeError("patina-server stopped in the middle of a tile")
        if not ok:
            return Tile(step, slide, tile, None, body.decode())
        pixels = np.frombuffer(body, dtype=np.uint8).reshape(self._shape)
        return Tile(step, slide, tile, pixels, None)

    def close(self) -> None:
        """Stop reading. The process ends when its output is closed."""
        self._process.stdout.close()
        self._process.kill()
        self._process.wait()

    def __enter__(self) -> "Tiles":
        return self

    def __exit__(self, *_) -> None:
        self.close()


class TrainingSet:
    """A frozen training set, as `patina-server training-set` wrote it.

    `tiles` is a numpy table with a row for each tile: its `slide` (a number in
    `slides`) and its own number `tile` on that slide, its corner `x` and `y` in
    level-0 pixels, its `label` (a number in `classes`, or -1 in a set without
    them) and whether its patient is `held_out`.
    """

    def __init__(self, path, *, storage=None, environment: Optional[dict] = None):
        self.path = str(path)
        self._reading = dict(storage=storage, environment=environment)
        with open(path) as f:
            made = json.load(f)
        if made["cut"].get("every_level"):
            raise ValueError("tiles drawn from every level are not listed: use Tiles")
        self.id: str = made["id"]
        self.slides: list = made["slides"]
        self.classes: list = (made["cut"].get("classes") or {}).get("names", [])
        kinds = [("slide", "i4"), ("tile", "i4"), ("x", "f8"), ("y", "f8")]
        kinds += [("label", "i4"), ("held_out", "?")]
        parts = []
        for number, s in enumerate(self.slides):
            runs = np.array(s["runs"], dtype=np.int64)
            count = runs[:, 2]
            before = np.repeat(np.cumsum(count) - count, count)
            part = np.zeros(count.sum(), dtype=kinds)
            part["slide"] = number
            part["tile"] = np.arange(len(part))
            column = np.repeat(runs[:, 1], count) + part["tile"] - before
            # As Patina rounds them: halves go up.
            part["x"] = np.floor(column * s["side"] + 0.5)
            part["y"] = np.floor(np.repeat(runs[:, 0], count) * s["side"] + 0.5)
            part["label"] = np.repeat(s["labels"], count) if s.get("labels") else -1
            part["held_out"] = s["held_out"]
            parts.append(part)
        self.tiles: np.ndarray = np.concatenate(parts)

    def read(self, tiles=None, **more) -> Tiles:
        """The pixels of these rows of `tiles`, in this order (or of all)."""
        picked = self.tiles if tiles is None else tiles
        return Tiles(self.path, pick=picked[["slide", "tile"]], **self._reading, **more)

    def dataset(self, tiles=None, transform=None):
        """The same for a PyTorch `DataLoader`: `(picture, label)`, where the
        picture is a uint8 tensor of channels x height x width, or what
        `transform` makes of that. A tile that can't be read ends it. Patina reads
        with every core, so the loader needs no workers of its own.
        """
        import torch

        source, picked = self, self.tiles if tiles is None else tiles

        class Pictures(torch.utils.data.IterableDataset):
            def __len__(self):
                return len(picked)

            def __iter__(self):
                worker = torch.utils.data.get_worker_info()
                part = dict(rank=worker.id, world=worker.num_workers) if worker else {}
                with source.read(picked, **part) as read:
                    for t in read:
                        if t.pixels is None:
                            raise RuntimeError(t.error)
                        picture = torch.from_numpy(t.pixels).permute(2, 0, 1)
                        picture = transform(picture) if transform else picture
                        yield picture, int(picked["label"][t.step])

        return Pictures()
