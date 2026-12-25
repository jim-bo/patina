"""Train a small image network on a Patina training set.

    python train_dino.py --set set.json --out run --name my-encoder

On several GPUs or machines, start it once for each GPU, with `torchrun` or
with train.sbatch on Slurm. They share the work of every step.

This is self-distillation with multiple crops (DINO, Caron et al. 2021) on a
DINOv2-shaped network. It is here to prove the way from slides to a model in
Patina; it is not a published recipe for a foundation model, and has not yet
made a useful one (docs/training.md). It saves its state regularly and when told to stop (SIGTERM,
which Slurm sends before it takes a machine back), and the same command goes
on from there, on as many GPUs as it then gets. On the same number of
processors the result is the same as without the stop, bit for bit.

The result is `run/model/`: weights and a model card. Copy both into Patina's
models folder and it embeds slides with them. Needs PyTorch and safetensors.
"""

import argparse
import copy
import hashlib
import json
import math
import os
import signal
import sys
import time
from datetime import timedelta
from pathlib import Path

import torch
import torch.distributed as dist
import torch.nn.functional as F
from safetensors.torch import load_file, save_file
from torch import nn

from patina_tiles import Tiles

VERSION = 2
MEAN = torch.tensor([0.485, 0.456, 0.406]).view(1, 3, 1, 1)
SD = torch.tensor([0.229, 0.224, 0.225]).view(1, 3, 1, 1)
PATCH = 14
# The exit code for "stopped early, run me again" (sysexits' EX_TEMPFAIL).
AGAIN = 75


class Attention(nn.Module):
    """Named as Hugging Face names DINOv2's parts, which Patina reads."""

    def __init__(self, dim):
        super().__init__()
        self.attention = nn.ModuleDict({k: nn.Linear(dim, dim) for k in ("query", "key", "value")})
        self.output = nn.ModuleDict({"dense": nn.Linear(dim, dim)})

    def forward(self, x):
        b, n, dim = x.shape
        q, k, v = (
            self.attention[k](x).view(b, n, dim // 64, 64).transpose(1, 2)
            for k in ("query", "key", "value")
        )
        x = F.scaled_dot_product_attention(q, k, v)
        return self.output["dense"](x.transpose(1, 2).reshape(b, n, dim))


class Scale(nn.Module):
    def __init__(self, dim):
        super().__init__()
        self.lambda1 = nn.Parameter(torch.ones(dim))

    def forward(self, x):
        return x * self.lambda1


class Block(nn.Module):
    def __init__(self, dim):
        super().__init__()
        self.norm1 = nn.LayerNorm(dim, eps=1e-6)
        self.attention = Attention(dim)
        self.layer_scale1 = Scale(dim)
        self.norm2 = nn.LayerNorm(dim, eps=1e-6)
        self.mlp = nn.ModuleDict({"fc1": nn.Linear(dim, 4 * dim), "fc2": nn.Linear(4 * dim, dim)})
        self.layer_scale2 = Scale(dim)

    def forward(self, x):
        x = x + self.layer_scale1(self.attention(self.norm1(x)))
        y = self.mlp["fc2"](F.gelu(self.mlp["fc1"](self.norm2(x))))
        return x + self.layer_scale2(y)


class Network(nn.Module):
    """A vision transformer with DINOv2's layout and names."""

    def __init__(self, dim, depth, grid):
        super().__init__()
        self.embeddings = nn.Module()
        self.embeddings.cls_token = nn.Parameter(torch.randn(1, 1, dim) * 0.02)
        self.embeddings.position_embeddings = nn.Parameter(torch.randn(1, grid**2 + 1, dim) * 0.02)
        self.embeddings.patch_embeddings = nn.ModuleDict(
            {"projection": nn.Conv2d(3, dim, PATCH, PATCH)}
        )
        self.encoder = nn.ModuleDict({"layer": nn.ModuleList(Block(dim) for _ in range(depth))})
        self.layernorm = nn.LayerNorm(dim, eps=1e-6)

    def forward(self, x):
        x = self.embeddings.patch_embeddings["projection"](x)
        side = x.shape[-1]
        x = x.flatten(2).transpose(1, 2)
        pos = self.embeddings.position_embeddings
        own = math.isqrt(pos.shape[1] - 1)
        if side != own:
            grid = pos[:, 1:].reshape(1, own, own, -1).permute(0, 3, 1, 2)
            grid = F.interpolate(grid, size=(side, side), mode="bicubic", align_corners=False)
            pos = torch.cat([pos[:, :1], grid.flatten(2).transpose(1, 2)], 1)
        x = torch.cat([self.embeddings.cls_token.expand(len(x), -1, -1), x], 1) + pos
        for block in self.encoder["layer"]:
            x = block(x)
        return self.layernorm(x)[:, 0]


class Head(nn.Module):
    def __init__(self, dim, prototypes):
        super().__init__()
        self.mlp = nn.Sequential(nn.Linear(dim, 512), nn.GELU(), nn.Linear(512, 128))
        self.last = nn.Parameter(torch.randn(prototypes, 128) * 0.02)

    def forward(self, x):
        return F.linear(F.normalize(self.mlp(x), dim=-1), F.normalize(self.last, dim=-1))


def crop(tiles, size, area, rngs):
    """A random square of each tile, turned, mirrored and recoloured a little."""
    side = tiles.shape[-1]
    out = []
    for t, rng in zip(tiles, rngs):
        a, x, y, turn, flip, light, *tint = torch.rand(9, generator=rng).tolist()
        n = max(PATCH, round(side * math.sqrt(area[0] + a * (area[1] - area[0]))))
        x, y = (int(v * (side - n + 1)) for v in (x, y))
        c = F.interpolate(
            t[None, :, y : y + n, x : x + n], size=(size, size), mode="bilinear", antialias=True
        )
        c = torch.rot90(c, int(turn * 4), (2, 3))
        c = c.flip(3) if flip < 0.5 else c
        tint = torch.tensor([0.9 + 0.2 * v for v in tint]).view(1, 3, 1, 1).to(c)
        out.append((c * (0.8 + 0.4 * light) * tint).clamp(0, 1))
    x = torch.cat(out)
    return (x - MEAN.to(x)) / SD.to(x)


class Team:
    """The processes that train one network together; often just this one.

    Each has its own share of every step's tiles. What they add up is the same
    whoever has which tile, so a run can go on with another number of them.
    """

    def __init__(self, a):
        env = os.environ
        # torchrun's names, else Slurm's.
        self.rank = int(env.get("RANK", env.get("SLURM_PROCID", 0)))
        self.world = int(env.get("WORLD_SIZE", env.get("SLURM_NTASKS", 1)))
        if "MASTER_ADDR" not in env:
            # Not started as a team, even if from a shell inside a Slurm job.
            self.rank, self.world = 0, 1
        self.device = a.device
        if self.world == 1:
            return
        if a.device == "cuda":
            local = int(env.get("LOCAL_RANK", env.get("SLURM_LOCALID", 0)))
            # Slurm may show each process only its own GPU.
            self.device = f"cuda:{local % torch.cuda.device_count()}"
            torch.cuda.set_device(self.device)
        dist.init_process_group(
            "nccl" if a.device == "cuda" else "gloo",
            rank=self.rank,
            world_size=self.world,
            timeout=timedelta(minutes=10),
        )

    def add(self, *tensors):
        """Replace each tensor by its sum over the team, in one message."""
        if self.world > 1:
            flat = torch.cat([t.reshape(-1).float() for t in tensors])
            dist.all_reduce(flat)
            for t, s in zip(tensors, flat.split([t.numel() for t in tensors])):
                t.copy_(s.view_as(t))

    def wait(self):
        if self.world > 1:
            dist.barrier()

    def leave(self):
        if self.world > 1:
            dist.destroy_process_group()


def loss_of(views, targets, center, a):
    """How badly the student's views predict the teacher's of other crops."""
    total, n = 0.0, 0
    for i, t in enumerate(targets):
        t = F.softmax((t - center) / a.teacher_temperature, dim=-1)
        for j, s in enumerate(views):
            if i != j:
                total = total - (t * F.log_softmax(s / 0.1, dim=-1)).sum(-1).mean()
                n += 1
    return total / n


def save_whole(write, path):
    """Write a file whole or not at all."""
    part = path.with_suffix(f".part-{os.getpid()}")
    write(part)
    with open(part, "rb") as f:
        os.fsync(f.fileno())
    os.replace(part, path)


@torch.no_grad()
def describe(net, a, about, *, held_out, limit):
    """Numbers and groups of some tiles, to score the network with."""
    # Another seed than the training's, so that these are not its next tiles.
    options = {"balance": "groups", "seed": a.seed + 1}
    x, groups, batch = [], [], []

    def flush():
        if batch:
            t = torch.stack(batch).to(a.device)
            x.append(net((t - MEAN.to(t)) / SD.to(t)).cpu())
            batch.clear()

    with tiles_of(a, held_out=held_out, end=limit, **options) as tiles:
        for t in tiles:
            if t.pixels is not None:
                p = torch.from_numpy(t.pixels).permute(2, 0, 1).float() / 255
                batch.append(whole(p[None])[0])
                groups.append(about["slides"][t.slide]["group"])
            if len(batch) == a.batch:
                flush()
    flush()
    return F.normalize(torch.cat(x), dim=-1), groups


def whole(tiles):
    """The tiles cut to whole patches."""
    n = tiles.shape[-1] // PATCH * PATCH
    return tiles[..., :n, :n]


def score(net, a, about):
    """How often a held-out tile's nearest training tiles are of its group."""
    held = {s["group"] for s in about["slides"]}
    if len(held - {None}) < 2:
        return {}
    known, names = describe(net, a, about, held_out=False, limit=a.score_tiles)
    x, truth = describe(net, a, about, held_out=True, limit=a.score_tiles)
    near = (x @ known.T).topk(min(10, len(known)), dim=-1).indices.tolist()
    right = {}
    for t, i in zip(truth, near):
        votes = [names[j] for j in i]
        guess = max(sorted(set(votes), key=str), key=votes.count)
        right.setdefault(t, []).append(guess == t)
    each = {str(g): sum(v) / len(v) for g, v in right.items()}
    return {
        "held_out_tiles": len(truth),
        "group_accuracy_by_group": {g: round(v, 4) for g, v in sorted(each.items())},
        # Every group counts the same, however many tiles it has.
        "group_accuracy": round(sum(each.values()) / len(each), 4),
        "group_accuracy_by_chance": round(1 / len(set(names)), 4),
    }


def tiles_of(a, **options):
    return Tiles(a.set, storage=a.storage, patina=a.patina, **options)


def arguments():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--set", required=True, help="from patina-server training-set")
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--name", required=True, help="the model's name in Patina")
    p.add_argument("--init", help="start from these DINOv2 weights (safetensors)")
    p.add_argument("--init-licence", default="", help="the licence of those weights")
    p.add_argument("--dim", type=int, default=192, help="a multiple of 64")
    p.add_argument("--depth", type=int, default=6)
    p.add_argument("--prototypes", type=int, default=4096)
    p.add_argument("--steps", type=int, default=1000)
    p.add_argument("--batch", type=int, default=32, help="tiles a step, of all GPUs together")
    p.add_argument("--local-crops", type=int, default=4)
    p.add_argument("--rate", type=float, default=5e-4)
    p.add_argument("--momentum", type=float, default=0.996)
    p.add_argument("--teacher-temperature", type=float, default=0.04)
    p.add_argument("--balance", default="slides", choices=["tiles", "slides", "groups"])
    p.add_argument("--seed", type=int, default=0)
    p.add_argument("--save-every", type=int, default=100, help="steps")
    p.add_argument("--score-tiles", type=int, default=2000)
    p.add_argument("--storage", help="storage locations, for loc:// addresses")
    p.add_argument("--patina", help="the patina-server program")
    p.add_argument("--device", default="cuda" if torch.cuda.is_available() else "cpu")
    a = p.parse_args()
    if a.dim % 64 or min(a.steps, a.batch, a.save_every, a.score_tiles) < 1:
        p.error("--dim is a multiple of 64, and the numbers of steps and tiles are positive")
    return a


def main():
    a = arguments()
    a.out.mkdir(parents=True, exist_ok=True)
    # Lines of the log appear as they are written.
    sys.stdout.reconfigure(line_buffering=True)
    team = Team(a)
    if a.batch % team.world:
        sys.exit(f"--batch {a.batch} can't be shared evenly by {team.world} processes")
    share = a.batch // team.world
    first_one = team.rank == 0
    state_file = a.out / "state.pt"
    # What has to be the same for a run to go on.
    fixed = {
        k: v
        for k, v in vars(a).items()
        if k not in ("out", "set", "save_every", "storage", "patina", "device", "score_tiles")
    }

    torch.manual_seed(a.seed)
    weights = load_file(a.init) if a.init else None
    if weights:
        a.dim = weights["embeddings.cls_token"].shape[-1]
        a.depth = len({k.split(".")[2] for k in weights if k.startswith("encoder.layer.")})
    with tiles_of(a, end=0) as tiles:
        about = tiles.about
    fixed["set"] = about["set"]
    if about["tile"] < PATCH * 4:
        sys.exit(f"tiles of {about['tile']} pixels are too small to crop")
    big = about["tile"] // PATCH * PATCH
    small = max(2, round(big * 0.43 / PATCH)) * PATCH
    grid = big // PATCH
    if weights:
        grid = math.isqrt(weights["embeddings.position_embeddings"].shape[1] - 1)

    nets, heads = [], []
    for _ in range(2):
        nets.append(Network(a.dim, a.depth, grid))
        heads.append(Head(a.dim, a.prototypes))
    if weights:
        weights.pop("embeddings.mask_token", None)
        nets[0].load_state_dict(weights)
    nets[1].load_state_dict(nets[0].state_dict())
    heads[1].load_state_dict(heads[0].state_dict())
    first = copy.deepcopy(nets[1])
    student = nn.ModuleDict({"net": nets[0], "head": heads[0]}).to(team.device)
    teacher = nn.ModuleDict({"net": nets[1], "head": heads[1]}).to(team.device).requires_grad_(False)
    optimizer = torch.optim.AdamW(student.parameters(), lr=a.rate, weight_decay=0.04)
    # A process whose tiles all fail to read still adds its part, nothing.
    for p in student.parameters():
        p.grad = torch.zeros_like(p)
    center = torch.zeros(1, a.prototypes, device=team.device)
    step, seconds, skipped = 0, 0.0, 0

    if state_file.exists():
        s = torch.load(state_file, map_location=team.device, weights_only=True)
        if s["fixed"] != json.dumps(fixed, sort_keys=True):
            sys.exit(f"{state_file} is of a run with other settings: use another --out")
        student.load_state_dict(s["student"])
        teacher.load_state_dict(s["teacher"])
        optimizer.load_state_dict(s["optimizer"])
        center, step, seconds, skipped = s["center"], s["step"], s["seconds"], s["skipped"]
        if first_one:
            print(f"going on at step {step} of {a.steps}")

    stop = []
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, lambda *_: stop.append(1))
    began = time.monotonic()

    def save():
        # All have the same numbers, so one of them writes.
        if not first_one:
            return
        state = {
            "fixed": json.dumps(fixed, sort_keys=True),
            "student": student.state_dict(),
            "teacher": teacher.state_dict(),
            "optimizer": optimizer.state_dict(),
            "center": center,
            "step": step,
            "seconds": seconds + time.monotonic() - began,
            "skipped": skipped,
        }
        save_whole(lambda p: torch.save(state, p), state_file)

    if step < a.steps:
        options = {"balance": a.balance, "seed": a.seed, "rank": team.rank, "world": team.world}
        with tiles_of(a, start=step * a.batch, end=a.steps * a.batch, **options) as tiles:
            since, waited, from_step = time.monotonic(), 0.0, step
            while step < a.steps:
                asked = time.monotonic()
                read = [next(tiles) for _ in range(share)]
                waited += time.monotonic() - asked
                good = [t for t in read if t.pixels is not None]
                # Everyone stops at the same step, though the signal may
                # reach them at different ones.
                counts = torch.tensor([len(good), len(read) - len(good), len(stop)], device=team.device)
                team.add(counts)
                together, bad, told = counts.tolist()
                if told:
                    break
                for t in read:
                    if t.error and skipped < 20:
                        print(f"skipped a tile: {t.error}")
                skipped += bad
                if skipped > 1000 and skipped > 0.1 * (step + 1) * a.batch:
                    save()
                    team.wait()
                    sys.exit("more than a tenth of the tiles can't be read")
                step += 1
                if not together:
                    continue
                part = step / a.steps
                warm = min(1.0, step / max(1, a.steps // 10))
                for g in optimizer.param_groups:
                    g["lr"] = a.rate * warm * (0.02 + 0.98 * (1 + math.cos(math.pi * part)) / 2)
                loss = torch.zeros((), device=team.device)
                seen = torch.zeros_like(center)
                optimizer.zero_grad(set_to_none=False)
                if good:
                    pixels = torch.stack([torch.from_numpy(t.pixels) for t in good])
                    x = pixels.to(team.device).permute(0, 3, 1, 2).float() / 255
                    # A tile's random numbers follow from its place in the
                    # order, so they are the same after a stop and whoever
                    # has the tile.
                    rngs = [torch.Generator().manual_seed(a.seed * 1_000_003 + t.step) for t in good]
                    views = [crop(x, big, (0.32, 1.0), rngs) for _ in range(2)]
                    views += [crop(x, small, (0.05, 0.32), rngs) for _ in range(a.local_crops)]
                    with torch.no_grad():
                        targets = [teacher["head"](teacher["net"](v)) for v in views[:2]]
                    out = [student["head"](student["net"](v)) for v in views]
                    # This process's part of the mean over all tiles.
                    mine = len(good) / together
                    loss = loss_of(out, targets, center, a) * mine
                    loss.backward()
                    loss = loss.detach()
                    seen = torch.cat(targets).mean(0, keepdim=True) * mine
                team.add(loss, seen, *(p.grad for p in student.parameters()))
                if not torch.isfinite(loss):
                    sys.exit(f"the loss is {loss.item()} at step {step}: lower --rate")
                nn.utils.clip_grad_norm_(student.parameters(), 3.0)
                optimizer.step()
                with torch.no_grad():
                    m = 1 - (1 - a.momentum) * (1 + math.cos(math.pi * part)) / 2
                    for t, s in zip(teacher.parameters(), student.parameters()):
                        t.lerp_(s, 1 - m)
                    center = center * 0.9 + seen * 0.1
                if first_one and (step % 10 == 0 or step == a.steps):
                    now = time.monotonic()
                    print(json.dumps({
                        "step": step,
                        "loss": round(loss.item(), 4),
                        "tiles_a_second": round((step - from_step) * a.batch / (now - since), 1),
                        # Near 1, reading slides holds the GPU up.
                        "part_spent_waiting_for_tiles": round(waited / (now - since), 2),
                    }))
                    since, waited, from_step = now, 0.0, step
                if step % a.save_every == 0:
                    save()
        save()
        team.wait()
    if step < a.steps:
        if first_one:
            print(f"stopped at step {step} of {a.steps}; run the same command to go on")
        team.leave()
        sys.exit(AGAIN)
    team.leave()
    if not first_one:
        return
    a.device = team.device
    finish(a, teacher["net"], first.to(a.device), about, seconds + time.monotonic() - began, skipped)


def finish(a, net, first, about, seconds, skipped):
    """Score the network and write it as Patina reads models."""
    net.eval()
    scores = score(net, a, about)
    if scores:
        # What the training added: colour alone tells many tissues apart.
        scores["group_accuracy_before_training"] = score(first, a, about)["group_accuracy"]
    folder = a.out / "model"
    folder.mkdir(exist_ok=True)
    weights = folder / f"{a.name}.safetensors"
    save_whole(lambda p: save_file({k: v.cpu().contiguous() for k, v in net.state_dict().items()}, p), weights)
    code = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
    card = {
        "name": a.name,
        "title": a.name,
        "kind": "dinov2",
        "file": weights.name,
        "format": "safetensors",
        "sha256": hashlib.sha256(weights.read_bytes()).hexdigest(),
        "input": "rgb",
        "channels_in": 3,
        "pixel_size_um": about["pixel_size_um"],
        "tile_size": about["tile"],
        "tile_overlap": 0,
        "licence": a.init_licence,
        "training_data": f"{about['tiles']} tiles of Patina training set {about['set']}",
        "training": {
            "set": about["set"],
            "data": about["data"],
            "recipe": f"train_dino.py {VERSION}",
            "code_sha256": code,
            "started_from": Path(a.init).name if a.init else None,
            "steps": a.steps,
            "tiles_seen": a.steps * a.batch - skipped,
            "tiles_skipped": skipped,
            "hours": round(seconds / 3600, 3),
            "settings": {
                k: v
                for k, v in vars(a).items()
                if isinstance(v, (int, float)) or k == "balance"
            },
            "scores": scores,
        },
    }
    save_whole(lambda p: p.write_text(json.dumps(card, indent=2)), folder / f"{a.name}.json")
    print(json.dumps({"model": str(folder), "scores": scores}))


if __name__ == "__main__":
    main()
