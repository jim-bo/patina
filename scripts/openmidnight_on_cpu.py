"""Run training/train_openmidnight.py on a computer without a GPU, to test it.

The recipe asks for CUDA by name, and for xFormers, which loads only with it.
Here the first is the processor and the second is written in plain PyTorch.
Much too slow for a real network; scripts/openmidnight-test.sh trains a tiny one.
"""

import os
import sys
import types
from pathlib import Path

import torch
import torch.distributed as dist
import torch.nn.functional as F
from torch.distributed.fsdp import FullyShardedDataParallel as FSDP


class BlockDiagonalMask:
    """Sequences of several lengths in one row, each seeing only itself."""

    def __init__(self, lengths, batches=None):
        self.lengths, self._batch_sizes = list(lengths), batches
        of = torch.repeat_interleave(torch.arange(len(self.lengths)), torch.tensor(self.lengths))
        self.mask = of[:, None] == of[None]

    @classmethod
    def from_seqlens(cls, lengths):
        return cls(lengths)

    @classmethod
    def from_tensor_list(cls, tensors):
        lengths = [t.shape[1] for t in tensors for _ in range(t.shape[0])]
        row = torch.cat([t.reshape(1, -1, *t.shape[2:]) for t in tensors], 1)
        return cls(lengths, [t.shape[0] for t in tensors]), row

    def split(self, x):
        out, at, n = [], 0, 0
        for b in self._batch_sizes:
            each = self.lengths[n]
            out.append(x[:, at : at + b * each].reshape(b, each, *x.shape[2:]))
            at, n = at + b * each, n + b
        return out


class SwiGLU(torch.nn.Module):
    def __init__(self, in_features, hidden_features, out_features, bias=True):
        super().__init__()
        self.w12 = torch.nn.Linear(in_features, 2 * hidden_features, bias=bias)
        self.w3 = torch.nn.Linear(hidden_features, out_features, bias=bias)

    def forward(self, x):
        a, b = self.w12(x).chunk(2, -1)
        return self.w3(F.silu(a) * b)


def attention(q, k, v, attn_bias=None, p=0.0):
    q, k, v = (t.transpose(1, 2) for t in (q, k, v))
    mask = None if attn_bias is None else attn_bias.mask
    return F.scaled_dot_product_attention(q, k, v, attn_mask=mask).transpose(1, 2)


def scaled_index_add(x, index, source, scaling=None, alpha=1.0):
    source = source if scaling is None else source * scaling
    return torch.index_add(x, 0, index, source, alpha=alpha)


def index_select_cat(tensors, indexes):
    return torch.cat([t[i].flatten() for t, i in zip(tensors, indexes)])


def without_a_gpu():
    fmha = types.SimpleNamespace(BlockDiagonalMask=BlockDiagonalMask)
    ops = types.ModuleType("xformers.ops")
    ops.__dict__.update(
        fmha=fmha, SwiGLU=SwiGLU, memory_efficient_attention=attention, unbind=torch.unbind,
        scaled_index_add=scaled_index_add, index_select_cat=index_select_cat,
    )
    xformers = types.ModuleType("xformers")
    xformers.ops = ops
    sys.modules.update({"xformers": xformers, "xformers.ops": ops})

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
    import train_openmidnight

    train_openmidnight.main()
