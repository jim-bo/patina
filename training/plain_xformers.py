"""The parts of xFormers that DINOv2's training uses, in plain PyTorch.

xFormers comes compiled, and only for the GPUs it knew at the time: 0.0.32 stops
with "invalid argument" on NVIDIA's Blackwell. `install()` puts these in its
place, before the recipe is imported. The arithmetic is the same.
"""

import itertools
import sys
import types

import torch
import torch.nn.functional as F


class BlockDiagonalMask:
    """Sequences of several lengths in one row, each seeing only itself."""

    def __init__(self, lengths, batches=None):
        self.lengths, self._batch_sizes = list(lengths), batches
        # Neighbours of one length are worked on together.
        self.runs = [(len(list(same)), n) for n, same in itertools.groupby(self.lengths)]

    @classmethod
    def from_seqlens(cls, lengths):
        return cls(lengths)

    @classmethod
    def from_tensor_list(cls, tensors):
        lengths = [t.shape[1] for t in tensors for _ in range(t.shape[0])]
        row = torch.cat([t.reshape(1, -1, *t.shape[2:]) for t in tensors], 1)
        return cls(lengths, [t.shape[0] for t in tensors]), row

    def split(self, row):
        out, at, first = [], 0, 0
        for b in self._batch_sizes:
            n = self.lengths[first]
            out.append(row[:, at : at + b * n].reshape(b, n, *row.shape[2:]))
            at, first = at + b * n, first + b
        return out


def memory_efficient_attention(q, k, v, attn_bias=None, p=0.0):
    """Tensors are (batch, tokens, heads, numbers), as xFormers has them."""
    if attn_bias is not None:
        out, at = [], 0
        for b, n in attn_bias.runs:
            part = [t[0, at : at + b * n].reshape(b, n, *t.shape[2:]) for t in (q, k, v)]
            out.append(memory_efficient_attention(*part, p=p).reshape(1, b * n, *q.shape[2:]))
            at += b * n
        return torch.cat(out, 1)
    q, k, v = (t.transpose(1, 2) for t in (q, k, v))
    return F.scaled_dot_product_attention(q, k, v, dropout_p=p).transpose(1, 2)


class SwiGLU(torch.nn.Module):
    def __init__(self, in_features, hidden_features, out_features, bias=True):
        super().__init__()
        self.w12 = torch.nn.Linear(in_features, 2 * hidden_features, bias=bias)
        self.w3 = torch.nn.Linear(hidden_features, out_features, bias=bias)

    def forward(self, x):
        a, b = self.w12(x).chunk(2, -1)
        return self.w3(F.silu(a) * b)


def scaled_index_add(x, index, source, scaling=None, alpha=1.0):
    source = source if scaling is None else source * scaling
    return torch.index_add(x, 0, index, source.to(x.dtype), alpha=alpha)


def index_select_cat(tensors, indexes):
    return torch.cat([t[i].flatten() for t, i in zip(tensors, indexes)])


def cross_entropy(scores, wanted, temperature=1.0, bw_inplace=False):
    """In full precision: the recipe hands over both so."""
    return -(wanted * F.log_softmax(scores / temperature, dim=-1)).sum(-1)


def install():
    ops = types.ModuleType("xformers.ops")
    ops.__dict__.update(
        fmha=types.SimpleNamespace(BlockDiagonalMask=BlockDiagonalMask),
        memory_efficient_attention=memory_efficient_attention,
        SwiGLU=SwiGLU,
        unbind=torch.unbind,
        scaled_index_add=scaled_index_add,
        index_select_cat=index_select_cat,
        cross_entropy=cross_entropy,
    )
    xformers = types.ModuleType("xformers")
    xformers.ops = ops
    sys.modules.update({"xformers": xformers, "xformers.ops": ops})
