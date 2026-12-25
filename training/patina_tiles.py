"""Tiles of a Patina training set, for a program that trains a network.

    from patina_tiles import Tiles

    with Tiles("set.json", balance="slides", seed=1, start=step * batch) as tiles:
        for tile in tiles:
            tile.pixels   # uint8 array, height x width x 3

Patina reads the slides, in a process of its own (`patina-server
training-tiles`), so whatever it opens can be trained on. The order depends on
the set, the balance and the seed alone: to go on after a stop, start at the
step where it stopped. Needs numpy.
"""

import json
import os
import signal
import struct
import subprocess
from typing import Iterator, NamedTuple, Optional

import numpy as np

_HEAD = struct.Struct("<QIIII")


class Tile(NamedTuple):
    """One tile. `pixels` is None when it could not be read; `error` says why."""

    step: int
    slide: int
    tile: int
    pixels: Optional[np.ndarray]
    error: Optional[str]


class Tiles:
    """An iterator over the tiles of a set, for ever unless told otherwise.

    `held_out` without a `balance` gives each held-out tile once. `start` and
    `end` count over all processes together. `about` is what the
    stream says of itself: the set's id, its data tag, the slides.
    """

    def __init__(
        self,
        training_set: str,
        *,
        held_out: bool = False,
        balance: Optional[str] = None,
        seed: int = 0,
        rank: int = 0,
        world: int = 1,
        start: int = 0,
        end: Optional[int] = None,
        storage: Optional[str] = None,
        threads: Optional[int] = None,
        patina: Optional[str] = None,
    ):
        command = [patina or os.environ.get("PATINA_SERVER_PROGRAM", "patina-server")]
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
        env = dict(os.environ)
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
