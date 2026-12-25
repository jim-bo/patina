"""What a published recipe needs to run from its own code on Patina's tiles.

Used by train_openmidnight.py, and meant for other recipes that grew from
Meta's DINOv2: a state to go on from, tiles in place of the recipe's data
loader, and the finished encoder in the form Patina reads.
"""

import ctypes
import hashlib
import json
import multiprocessing
import os
import random
import re
import shutil
import signal
import socket
import sys
import time
from collections import deque
from concurrent.futures import ProcessPoolExecutor

import numpy as np
import torch
import torch.distributed as dist

from patina_tiles import Tiles

# The exit code that says: run me again.
AGAIN = 75


def fingerprint(code):
    """One number for the recipe's programs and settings."""
    files = [p for p in (code / "dinov2").rglob("*") if p.suffix in (".py", ".yaml")]
    if not files:
        sys.exit(f"{code} is not a copy of the recipe's code")
    h = hashlib.sha256()
    for p in sorted(files, key=lambda p: p.relative_to(code).as_posix()):
        h.update(p.relative_to(code).as_posix().encode() + b"\0")
        h.update(hashlib.sha256(p.read_bytes()).digest())
    return h.hexdigest()


def write_whole(write, path):
    """Write a file whole or not at all."""
    part = path.with_name(f"{path.name}.part-{os.getpid()}")
    write(part)
    with open(part, "rb") as f:
        os.fsync(f.fileno())
    os.replace(part, path)


class Run:
    """What the recipe's loop shares with this program: the step it is at, its
    saved state, and whether it was told to stop."""

    # How the tiles of a batch go to the recipe's `collate`.
    @staticmethod
    def samples(transform, tiles):
        from PIL import Image

        return [((transform(Image.fromarray(t.pixels)), ()), i) for i, t in enumerate(tiles)]

    def __init__(self, a, code):
        self.a = a
        self.code = code
        self.folder = a.out / "state"
        self.step = 0
        self.saved = None
        self.told = False
        self.parts = None
        self.about = None
        # What a recipe adds to the model's card, and to how it was trained.
        self.card, self.also = {}, {}

    def rank(self):
        return dist.get_rank()

    # The state. Every process writes its own part: what each GPU holds of the
    # network, the teacher and the optimiser. So a run goes on with the same
    # number of GPUs only.

    def tensors(self):
        """What the training changes, in place, in an order that stays."""
        model, _ = self.parts
        found = []
        for whole in (model.student, model.teacher):
            for part in whole.values():
                for m in self.sharded(part):
                    found += [getattr(p, "_local_shard", p.data) for p in m.params]
        return found + list(model.buffers())

    def fixed(self):
        """What has to be the same for a run to go on."""
        return {
            "processes": dist.get_world_size(),
            "code": self.code,
            "set": self.about["set"],
            "seed": self.a.seed,
            "balance": self.a.balance,
        }

    def save(self):
        if self.saved == self.step:
            return
        began = time.monotonic()
        model, optimizer = self.parts
        folder = self.folder / f"{self.step:07d}"
        folder.mkdir(parents=True, exist_ok=True)
        scaler = model.fp16_scaler
        rates = optimizer.state_dict()
        for group in rates["param_groups"]:
            # The recipe's schedules are NumPy's, which PyTorch won't read back.
            group.update({k: v.item() for k, v in group.items() if isinstance(v, np.generic)})
        state = {
            "step": self.step,
            "fixed": self.fixed(),
            "tensors": self.tensors(),
            "optimizer": rates,
            "scaler": scaler.state_dict() if scaler else None,
            "random": torch.get_rng_state(),
            "random_gpu": torch.cuda.get_rng_state() if torch.cuda.is_available() else None,
        }
        write_whole(lambda p: torch.save(state, p), folder / f"rank_{self.rank()}.pth")
        # The state counts once every part of it is there.
        dist.barrier()
        if self.rank() == 0:
            write_whole(lambda p: p.write_text(folder.name), self.folder / "last")
            for old in self.folder.iterdir():
                if old.is_dir() and old != folder:
                    shutil.rmtree(old, ignore_errors=True)
            print(f"saved step {self.step} in {time.monotonic() - began:.1f} s", flush=True)
        dist.barrier()
        self.saved = self.step

    def there(self):
        last = self.folder / "last"
        return self.folder / last.read_text().strip() if last.exists() else None

    def load(self, folder):
        path = folder / f"rank_{self.rank()}.pth"
        # A run started with more processes than the last has parts missing.
        state = torch.load(path, map_location="cpu", weights_only=True) if path.exists() else None
        was, now = state["fixed"] if state else {}, self.fixed()
        for k, v in now.items():
            if was.get(k) != v:
                before = was.get(k, "fewer" if k == "processes" else "another")
                sys.exit(
                    f"{self.a.out} holds a run with {k} {before}, and this one has {v}. "
                    "Start with the same, or give another --out."
                )
        model, optimizer = self.parts
        with torch.no_grad():
            for mine, its in zip(self.tensors(), state["tensors"], strict=True):
                mine.copy_(its)
        optimizer.load_state_dict(state["optimizer"])
        if model.fp16_scaler:
            model.fp16_scaler.load_state_dict(state["scaler"])
        torch.set_rng_state(state["random"])
        if state["random_gpu"] is not None and torch.cuda.is_available():
            torch.cuda.set_rng_state(state["random_gpu"])
        self.step = self.saved = state["step"]

    def look(self):
        """What the set says of itself, before the processes know each other."""
        a = self.a
        with Tiles(a.set, storage=a.storage, patina=a.patina, balance=a.balance, end=0) as tiles:
            self.check(tiles.about)
            return tiles.about

    def stop_here(self):
        """Between two steps: save if it is time to, and end if told to.

        Slurm tells the processes one by one, so they agree on it first."""
        told = torch.tensor([float(self.told)])
        told = told.cuda() if dist.get_backend() == "nccl" else told
        dist.all_reduce(told)
        if told.item() > 0:
            self.save()
            if self.rank() == 0:
                print(f"stopped at step {self.step}; run the same command to go on", flush=True)
            dist.destroy_process_group()
            sys.exit(AGAIN)
        if self.step % self.a.save_every == 0 and self.step > 0:
            self.save()


def saver_for(run):
    """Stands in for the recipe's checkpointer."""

    class Saver:
        def __init__(self, model, folder, *, optimizer, save_to_disk=True):
            run.parts = (model, optimizer)

        def resume_or_load(self, weights, *, resume=True):
            # The set has to be known to say whether it is the same.
            run.open_tiles(0, 0).close()
            folder = run.there()
            if folder:
                run.load(folder)
            if run.rank() == 0:
                print(f"starting at step {run.step}", flush=True)
            return {"iteration": run.step - 1}

        def save(self, name, *, iteration):
            run.save()

    return Saver


class NoSaver:
    """The recipe's own times to save: `Run.stop_here` has others."""

    def __init__(self, *_, **__):
        pass

    def step(self, *_, **__):
        pass


# The tiles, cropped and recoloured by processes beside the training.

_make = None


def start_helper(*make):
    global _make
    _make = make
    torch.set_num_threads(1)
    # Slurm and Ctrl-C tell every process to stop; the training decides when.
    for s in (signal.SIGTERM, signal.SIGINT):
        signal.signal(s, signal.SIG_IGN)
    # Do not outlive the training, however it ends (Linux: PR_SET_PDEATHSIG).
    ctypes.CDLL(None).prctl(1, signal.SIGKILL)


def make_batch(tiles, seed):
    # A step's crops are the same whichever helper makes them, and after a stop.
    random.seed(seed)
    np.random.seed(seed)
    torch.manual_seed(seed)
    samples, transform, collate = _make
    batch = collate(samples(transform, tiles))
    # As arrays, which come back through a pipe. Tensors would go through
    # /dev/shm, which is often too small in a container.
    return {k: v.numpy() if torch.is_tensor(v) else v for k, v in batch.items()}


class Batches:
    """Stands in for the recipe's data loader."""

    def __init__(self, run, transform, collate, batch, helpers):
        self.run, self.transform, self.collate = run, transform, collate
        self.batch, self.helpers = batch, max(1, helpers)
        self.skipped = 0

    def read(self, tiles):
        """One batch of tiles. One that can't be read gives way to another."""
        got, why = [], None
        for _ in range(self.batch):
            t = next(tiles)
            got.append(t)
            why = t.error or why
        good = [t for t in got if t.pixels is not None]
        if not good:
            raise RuntimeError(f"none of {self.batch} tiles could be read: {why}")
        if why:
            self.skipped += len(got) - len(good)
            who = f"process {self.run.rank()}"
            # Not `print`, which the recipe keeps to the first process.
            sys.stderr.write(f"{who}: {self.skipped} tiles not read so far: {why}\n")
        return [good[i % len(good)] if t.pixels is None else t for i, t in enumerate(got)]

    def __iter__(self):
        run, rank, world = self.run, dist.get_rank(), dist.get_world_size()
        fork = multiprocessing.get_context("fork")
        waiting, step = deque(), run.step
        pool = ProcessPoolExecutor(
            self.helpers, fork, start_helper, (run.samples, self.transform, self.collate)
        )
        with run.open_tiles(step * self.batch * world, None) as tiles, pool:
            while True:
                while len(waiting) < self.helpers + 4:
                    seed = np.random.SeedSequence([run.a.seed, step, rank]).generate_state(1)
                    waiting.append(pool.submit(make_batch, self.read(tiles), int(seed[0])))
                    step += 1
                batch = {
                    k: torch.from_numpy(v) if isinstance(v, np.ndarray) else v
                    for k, v in waiting.popleft().result().items()
                }
                # The recipe asks for a batch when it is done with the last.
                try:
                    run.stop_here()
                except SystemExit:
                    pool.shutdown(wait=False, cancel_futures=True)
                    raise
                yield batch
                run.step += 1


# The finished model.


def renamed(teacher):
    """The recipe's encoder with Hugging Face's names, which Patina reads."""
    out = {}
    for k, v in teacher.items():
        if not k.startswith("backbone."):
            continue
        k = k.removeprefix("backbone.")
        # The blocks are in chunks, but keep their own numbers.
        k = re.sub(r"^blocks\.(?:\d+\.)*(\d+)\.", r"encoder.layer.\1.", k)
        for a, b in (
            ("patch_embed.proj.", "embeddings.patch_embeddings.projection."),
            ("cls_token", "embeddings.cls_token"),
            ("mask_token", "embeddings.mask_token"),
            ("register_tokens", "embeddings.register_tokens"),
            ("pos_embed", "embeddings.position_embeddings"),
            ("norm.", "layernorm."),
        ):
            if k.startswith(a):
                k = b + k.removeprefix(a)
        for a, b in (
            (".ls1.gamma", ".layer_scale1.lambda1"),
            (".ls2.gamma", ".layer_scale2.lambda1"),
            (".attn.proj.", ".attention.output.dense."),
            (".mlp.w12.", ".mlp.weights_in."),
            (".mlp.w3.", ".mlp.weights_out."),
        ):
            k = k.replace(a, b)
        if ".attn.qkv." in k:
            for name, part in zip(("query", "key", "value"), v.chunk(3)):
                out[k.replace(".attn.qkv.", f".attention.attention.{name}.")] = part.contiguous()
        else:
            out[k] = v
    return out


def finish(run, recipe_out, steps, batch):
    """The average of the last teachers, as a model Patina can use."""
    from safetensors.torch import save_file

    a = run.a
    saved = {
        int(p.parent.name.removeprefix("training_")): p
        for p in recipe_out.glob("eval/training_*/teacher_checkpoint.pth")
    }
    used = sorted(s for s in saved if 0 < s <= steps)[-a.average :]
    total = None
    for s in used:
        teacher = renamed(torch.load(saved[s], map_location="cpu", weights_only=True)["teacher"])
        if total is None:
            total = {k: v.double() for k, v in teacher.items()}
        else:
            for k, v in teacher.items():
                total[k] += v
    total = {k: (v / len(used)).float().contiguous() for k, v in total.items()}
    folder = a.out / "model"
    folder.mkdir(exist_ok=True)
    weights = folder / f"{a.name}.safetensors"
    write_whole(lambda p: save_file(total, p), weights)
    h = hashlib.sha256()
    with open(weights, "rb") as f:
        while block := f.read(1 << 24):
            h.update(block)
    about = run.about
    # A set drawn from every level counts those.
    what = "tiles" if about["pixel_size_um"] else "levels of slides"
    card = {
        "name": a.name,
        "title": a.name,
        "kind": "dinov2",
        "file": weights.name,
        "format": "safetensors",
        "sha256": h.hexdigest(),
        "input": "rgb",
        "channels_in": about["channels"],
        # Trained at every level of its slides; this is where Patina uses it.
        "pixel_size_um": about["pixel_size_um"] or getattr(a, "use_at", None),
        "tile_size": about["tile"],
        "tile_overlap": 0,
        "licence": "",
        "training_data": f"{about['tiles']} {what} of Patina training set {about['set']}",
        "training": {
            "set": about["set"],
            "data": about["data"],
            "recipe": run.recipe,
            "code_sha256": run.code,
            "attention": "PyTorch" if a.plain_attention else "xFormers",
            **run.also,
            "started_from": run.started_from,
            "steps": steps,
            "tiles_seen": steps * batch * dist.get_world_size(),
            "average_of_steps": used,
            "settings": run.settings,
        },
    }
    card.update(run.card)
    write_whole(lambda p: p.write_text(json.dumps(card, indent=2)), folder / f"{a.name}.json")
    print(json.dumps({"model": str(folder), "average_of_steps": used}), flush=True)


def open_tiles(run, start, end):
    a = run.a
    tiles = Tiles(
        a.set, storage=a.storage, patina=a.patina, balance=a.balance, seed=a.seed,
        rank=dist.get_rank(), world=dist.get_world_size(), start=start, end=end,
    )
    run.about = tiles.about
    run.check(tiles.about)
    return tiles


def get_ready():
    """What a recipe expects of the process they run in."""
    # Lines of the log appear as they are written.
    sys.stdout.reconfigure(line_buffering=True)
    env = os.environ
    if "RANK" not in env and "MASTER_ADDR" not in env:
        # One process by itself, even from a shell inside a Slurm job.
        with socket.create_server(("127.0.0.1", 0)) as s:
            port = str(s.getsockname()[1])
        env.update(MASTER_ADDR="127.0.0.1", MASTER_PORT=port, RANK="0", WORLD_SIZE="1", LOCAL_RANK="0")
    # The recipe wants this too, which train.sbatch does not give.
    env.setdefault("LOCAL_WORLD_SIZE", env.get("SLURM_NTASKS_PER_NODE", env["WORLD_SIZE"]))


def shared_options(p):
    """Options that every recipe has."""
    p.add_argument("--seed", type=int, default=0, help="of the tiles and their crops")
    p.add_argument("--storage", help="storage locations, for loc:// addresses")
    p.add_argument("--patina", help="the patina-server program")
    p.add_argument("--plain-attention", action="store_true",
                   help="PyTorch's own in place of xFormers, which stops on GPUs newer than itself")
    p.add_argument("--other-code", action="store_true", help="allow another version of the recipe")


def read_arguments(p):
    """The options, and the settings of the recipe that follow them."""
    a, rest = p.parse_known_args()
    if wrong := [r for r in rest if r.startswith("-") or "=" not in r]:
        p.error(f"not an option, nor a setting of the recipe: {' '.join(wrong)}")
    if min(a.save_every, a.teacher_every, a.average) < 1:
        p.error("the numbers of steps and teachers are positive")
    return a, rest


def check_code(a, wanted, commit, name):
    """The copy of the recipe's code has to be the one this was tried with."""
    a.code, a.out = a.code.resolve(), a.out.resolve()
    code = fingerprint(a.code)
    if code != wanted and not a.other_code:
        sys.exit(
            f"{a.code} is not {name} at {commit[:7]}, with which this program was tried: "
            f"git -C {a.code} checkout {commit}, or give --other-code"
        )
    a.out.mkdir(parents=True, exist_ok=True)
    return code
