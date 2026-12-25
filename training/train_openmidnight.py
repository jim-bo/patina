#!/usr/bin/env python3
"""Train a pathology encoder with the published OpenMidnight recipe, on Patina's tiles.

    git clone https://github.com/MedARC-AI/openmidnight
    git -C openmidnight checkout 3cbf163cfd04cf9285ddd7e1f887ae7ea7afc24e
    torchrun --nproc-per-node 8 train_openmidnight.py --code openmidnight \
        --set set.json --out run --name my-encoder

OpenMidnight (arXiv 2611.00064, Apache-2.0) is a DINOv2 training of a ViT-g/14.
Its network, losses, augmentation, schedules and settings run from its own code,
unchanged. This program gives it four things:

  * tiles, straight from the slides of a `patina-server training-set
    --every-level`, in place of its prepared list of places;
  * a state it can go on from, saved every `--save-every` steps, and in good
    order when the machine is taken back (SIGTERM, then exit code 75);
  * no logs to Weights & Biases, unless `--wandb` asks for them;
  * the finished encoder, the average of its last saved teachers, in the form
    Patina reads.

What follows the options goes to the recipe's settings, as `optim.epochs=20`.
Run it in the recipe's own Python environment (its install.sh). See
docs/training.md.
"""

import argparse
import os
import signal
import sys
import types
from pathlib import Path

import torch.distributed as dist

import plain_xformers
from published import (
    Batches,
    NoSaver,
    Run,
    check_code,
    finish,
    get_ready,
    open_tiles,
    read_arguments,
    saver_for,
    shared_options,
)

VERSION = 1
COMMIT = "3cbf163cfd04cf9285ddd7e1f887ae7ea7afc24e"
# Of the recipe's code at that commit, as `fingerprint` counts it.
CODE = "b5888ef81077e9ed23e31a8c66e0f6921988e6bee23f0859e1993b592cf41ecc"


def no_wandb():
    """Stands in for Weights & Biases, and sends nothing anywhere."""
    nothing = types.SimpleNamespace(save=lambda *_, **__: None)
    return types.SimpleNamespace(
        util=types.SimpleNamespace(generate_id=lambda: "none"),
        init=lambda **_: nothing,
        log=lambda *_, **__: None,
        run=None,
    )


def in_colour(about):
    if about.get("fluorescence"):
        sys.exit("the recipe is for slides in stained colours, not fluorescence channels")


def arguments():
    p = argparse.ArgumentParser(
        description=__doc__.split("\n")[0], formatter_class=argparse.ArgumentDefaultsHelpFormatter
    )
    p.add_argument("--code", required=True, type=Path, help="a copy of OpenMidnight's code")
    p.add_argument("--set", required=True, help="from patina-server training-set")
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--name", required=True, help="the model's name in Patina")
    p.add_argument("--config", type=Path, help="settings; the recipe's vitg14_reg4.yaml if not given")
    p.add_argument("--save-every", type=int, default=1250, help="steps")
    p.add_argument("--teacher-every", type=int, default=12500, help="steps between saved teachers")
    p.add_argument("--average", type=int, default=5, help="how many of the last teachers make the model")
    p.add_argument("--balance", default="tiles", choices=["tiles", "slides", "groups"],
                   help="tiles: each level of each slide as often, as the recipe has it")
    p.add_argument("--use-at", type=float, default=0.5, help="um per pixel Patina reads slides at for it")
    p.add_argument("--wandb", action="store_true",
                   help="log to Weights & Biases, an outside service: settings, losses and code")
    shared_options(p)
    return read_arguments(p)


def main():
    a, settings = arguments()
    code = check_code(a, CODE, COMMIT, "OpenMidnight")
    get_ready()
    if a.plain_attention:
        plain_xformers.install()
    sys.path.insert(0, str(a.code))
    import dinov2.data
    import dinov2.fsdp
    import dinov2.train.train as recipe

    run = Run(a, code)
    run.recipe = f"OpenMidnight {COMMIT[:7]}, train_openmidnight.py {VERSION}"
    run.check = in_colour
    run.sharded = dinov2.fsdp.get_fsdp_modules
    run.open_tiles = lambda start, end: open_tiles(run, start, end)
    signal.signal(signal.SIGTERM, lambda *_: setattr(run, "told", True))

    recipe.CONFIG_FILE_PATH = str(
        (a.config or a.code / "dinov2/configs/train/vitg14_reg4.yaml").resolve()
    )
    recipe.FSDPCheckpointer = saver_for(run)
    recipe.PeriodicCheckpointer = NoSaver
    if not a.wandb:
        recipe.wandb = no_wandb()
    dinov2.data.make_dataset = lambda *, dataset_str, transform, target_transform: transform
    dinov2.data.make_data_loader = lambda *, dataset, collate_fn, batch_size, num_workers, **_: (
        Batches(run, dataset, collate_fn, batch_size, num_workers)
    )
    fetch = recipe._load_pretrained_backbone

    def first_weights(cfg, model):
        if run.there():
            # The saved state has them all.
            return
        # One process on each machine downloads, then the others find it there.
        first = int(os.environ["LOCAL_RANK"]) == 0
        if first:
            fetch(cfg, model)
        dist.barrier()
        if not first:
            fetch(cfg, model)

    recipe._load_pretrained_backbone = first_weights
    # What the program needs of the settings, which the recipe puts together.
    setup = recipe.setup

    def set_up(args):
        cfg = setup(args)
        if cfg.train.centering != "sinkhorn_knopp":
            sys.exit("only train.centering=sinkhorn_knopp can be saved and gone on with")
        run.cfg = cfg
        run.settings = settings
        run.started_from = recipe._resolve_torchhub_name(cfg) if cfg.train.use_pretrained else None
        return cfg

    recipe.setup = set_up

    args = recipe.get_args_parser().parse_args(
        [
            "--config-file",
            recipe.CONFIG_FILE_PATH,
            "--output-dir",
            str(a.out),
            "train.sample_list_path=patina",
            "train.streaming_from_hf=false",
            "train.skip_checkpointer=false",
            f"evaluation.eval_period_iterations={a.teacher_every}",
            *settings,
        ]
    )
    recipe.main(args)
    if dist.get_rank() == 0:
        finish(run, a.out, run.step, run.cfg.train.batch_size_per_gpu)
    dist.barrier()
    dist.destroy_process_group()


if __name__ == "__main__":
    main()
