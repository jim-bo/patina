"""Run training/train_openmidnight.py without a GPU, to test it.

    recipe_on_cpu.py openmidnight --plain-attention ...

The recipes ask for CUDA by name: here that is the processor. xFormers loads only
with it, so give `--plain-attention`. Much too slow for a real network;
scripts/recipe-test.sh trains tiny ones.
"""

import importlib
import os
import sys
from pathlib import Path

import torch
import torch.distributed as dist
from torch.distributed.fsdp import FullyShardedDataParallel as FSDP


def without_a_gpu():
    # The recipe prepares half precision tiles, which processors are bad at.
    torch.Tensor.cuda = lambda self, *_, **__: self.float() if self.dtype == torch.half else self
    to = torch.nn.Module.to
    torch.nn.Module.to = lambda self, *a, **k: (
        self if a and isinstance(a[0], torch.device) else to(self, *a, **k)
    )
    tensor = torch.tensor
    torch.tensor = lambda *a, device=None, **k: tensor(*a, **k)
    torch.cuda.synchronize = torch.cuda.set_device = lambda *_: None
    start = dist.init_process_group
    dist.init_process_group = lambda backend, **k: start("gloo", **k)
    wrap = FSDP.__init__

    def on_the_processor(self, module, *a, device_id=None, sync_module_states=False, **k):
        # Start every process from the first one's network, which FSDP does
        # itself on GPUs only. The whole comes first, then its parts.
        if "auto_wrap_policy" in k:
            for t in module.state_dict().values():
                dist.broadcast(t, 0)
        wrap(self, module, *a, device_id=torch.device("cpu"), **k)
        for stream in ("unshard", "post_backward", "pre_unshard", "all_reduce", "default"):
            if not hasattr(self, f"_{stream}_stream"):
                setattr(self, f"_{stream}_stream", None)

    FSDP.__init__ = on_the_processor


if __name__ == "__main__":
    torch.set_num_threads(int(os.environ.get("OMP_NUM_THREADS", 1)))
    without_a_gpu()
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "training"))
    importlib.import_module(f"train_{sys.argv.pop(1)}").main()
