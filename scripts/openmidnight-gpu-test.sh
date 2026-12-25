#!/bin/bash
# What `scripts/gcp-gpu-test.mjs --openmidnight` runs on the rented computer: a
# plain Ubuntu with an NVIDIA GPU, and /work with Patina, slides, the recipe's
# code and room for results. Trains the recipe's own network, from Meta's
# weights, for a few hundred steps, stops it and goes on, and compares the
# finished model in Patina with PyTorch.
set -uo pipefail
exec > >(tee /work/out/log.txt) 2>&1
cd /tmp && date -u
step() { echo; echo "== $1 ($(date -u +%T))"; }
give_up() { echo "GIVING UP: $1"; cp ./*.log /work/out/ 2>/dev/null; sleep 2; exit 1; }

step "The computer"
export LD_LIBRARY_PATH=/usr/local/nvidia/lib64:/usr/lib/x86_64-linux-gnu
nvidia-smi
nproc
free -g
df -h /tmp /dev/shm

step "Installing"
export DEBIAN_FRONTEND=noninteractive
(apt-get update -qq && apt-get install -y -qq --no-install-recommends \
  python3-venv ca-certificates libstdc++6 libgl1 libglib2.0-0 procps git) >/dev/null || give_up apt
python3 -m venv uv && uv/bin/pip -q install uv || give_up uv
uv/bin/uv venv -q -p 3.10 v || give_up python
uv/bin/uv pip install -q -p v/bin/python --no-cache torch==2.8.0 torchvision==0.23.0 \
  xformers==0.0.32.post2 -r /work/in/openmidnight-gpu-test.txt || give_up packages
# Beside the others: it wants an older Hugging Face library than the recipe has.
uv/bin/uv pip install -q -p v/bin/python --no-cache --no-deps --target hf transformers==4.57.1 \
  huggingface-hub==0.36.2 tokenizers==0.22.2 regex==2026.9.29 || give_up transformers
# PyTorch brings NVIDIA's libraries, which Patina uses too.
for d in "$PWD"/v/lib/python3*/site-packages/nvidia/*/lib; do
  LD_LIBRARY_PATH="$LD_LIBRARY_PATH:$d"
done
cp /work/in/patina-server /work/in/embed_image . && chmod +x patina-server embed_image || give_up programs
cp -r /work/in/training /work/in/slides . && mkdir code && tar xf /work/in/openmidnight.tar -C code || give_up files
df -h /tmp | tail -1

step "PyTorch and xFormers on this GPU"
timeout 120 v/bin/python -W ignore - <<'PY' || give_up "PyTorch does not work on this GPU"
import subprocess
import sys

import torch

sys.path.insert(0, "training")
from plain_xformers import BlockDiagonalMask, SwiGLU, memory_efficient_attention

print(torch.__version__, torch.cuda.get_device_name(), torch.cuda.get_arch_list())
theirs = """
import torch
from xformers.ops import fmha, memory_efficient_attention
q = torch.load("q.pt").cuda()
mask = fmha.BlockDiagonalMask.from_seqlens([261, 261, 54, 54])
torch.save(memory_efficient_attention(q, q, q, attn_bias=mask).cpu(), "theirs.pt")
"""
q = torch.randn(1, 630, 24, 64, dtype=torch.half)
torch.save(q, "q.pt")
q = q.cuda()
ours = memory_efficient_attention(q, q, q, attn_bias=BlockDiagonalMask.from_seqlens([261, 261, 54, 54]))
print("plain attention works:", ours.isfinite().all().item())
if subprocess.run([sys.executable, "-W", "ignore", "-c", theirs]).returncode == 0:
    print("xFormers works; apart:", (torch.load("theirs.pt") - ours.cpu()).abs().max().item())
else:
    print("xFormers does not work here")
assert ours.isfinite().all()
SwiGLU(64, 128, 64).cuda().half()(torch.randn(2, 5, 64).cuda().half())
PY

step "A training set at every level"
./patina-server training-set --slides slides/list.csv --out set.json --every-level --held-out 0.2 || give_up set
export PATINA_SERVER_PROGRAM=$PWD/patina-server PYTHONWARNINGS=ignore RAYON_NUM_THREADS=8 OMP_NUM_THREADS=2
# As the recipe, but with its schedules shortened to the steps of this test.
train() { # NAME CONFIG STEPS HELPERS OPTIONS...
  local name=$1 config=$2 steps=$3 helpers=$4
  shift 4
  v/bin/python training/train_openmidnight.py --code code \
    --config "code/dinov2/configs/train/$config" --set set.json --out "$name" --name "$name" --plain-attention "$@" \
    train.num_workers="$helpers" train.OFFICIAL_EPOCH_LENGTH=$((steps / 10)) optim.epochs=10 optim.early_stop=10 \
    optim.warmup_epochs=2
}
stop_at() { # NAME PATTERN
  for _ in $(seq 6000); do
    grep -qE "$2" "$1.log" 2>/dev/null && break
    pgrep -f "train_openmidnight.py.*--out $1 " >/dev/null || break
    sleep 0.2
  done
  # The first of them is the training; its helpers don't listen.
  pgrep -o -f "train_openmidnight.py.*--out $1 " | xargs -r kill -TERM
}
lines() { grep -E '^(saved|stopped|starting|\{"model)|max mem|Error' "$1.log" | cut -c1-420 | awk 'NR <= 8 || NR % 5 == 0'; tail -2 "$1.log" | cut -c1-300; }

step "The recipe's small network: in one go, and stopped on the way"
# In half precision, with the scaler. No pretrained weights: those of this size have another kind of layer.
small=(vits14_reg4.yaml 100 8 --teacher-every 50 --save-every 1000 train.use_pretrained=false)
time train whole "${small[@]}" > whole.log 2>&1 || { tail -30 whole.log; give_up "the small network"; }
lines whole
# What two runs differ by that were never stopped: GPUs add in no fixed order.
train again "${small[@]}" > again.log 2>&1 || give_up "the small network again"
(sleep 2; stop_at parts 'Training.*\[ *50/') &
train parts "${small[@]}" > parts.log 2>&1
echo "told to stop: code $?"
train parts "${small[@]}" >> parts.log 2>&1
echo "went on: code $?"
lines parts
v/bin/python - <<'PY'
from safetensors.torch import load_file

a, b, c = (load_file(f"{n}/model/{n}.safetensors") for n in ("whole", "parts", "again"))
for what, x in (("stopped once", b), ("in one go again", c)):
    print(f"largest difference from the first model, {what}:", max((a[k] - x[k]).abs().max().item() for k in a))
PY
rm -rf whole parts again

step "The recipe's own network, ViT-g, from Meta's weights"
# 32 tiles a step, not 48: one GPU holds the whole optimiser, of which each of
# the recipe's eight holds an eighth.
big=(vitg14_reg4.yaml "${STEPS:-200}" 10 --teacher-every 100 --average 2 --save-every 100000
  train.batch_size_per_gpu=32)
(sleep 2; stop_at giant 'Training.*\[ *1[0-9][0-9]/') &
time train giant "${big[@]}" > giant.log 2>&1
code=$?
echo "told to stop: code $code"
lines giant
[ $code = 75 ] || { tail -40 giant.log | cut -c1-500; give_up "the large network"; }
free -g | head -2
df -h /tmp | tail -1
time train giant "${big[@]}" >> giant.log 2>&1
echo "went on: code $?"
lines giant
cp giant/training_metrics.json giant/model/giant.json giant/config.yaml /work/out/
rm -rf giant/state giant/eval

step "The finished model in Patina and in PyTorch"
v/bin/python - <<'PY'
import numpy as np
from PIL import Image

rng = np.random.default_rng(0)
noise = rng.integers(60, 230, (56, 56, 3)).astype(np.uint8)
Image.fromarray(noise).resize((896, 896), Image.BICUBIC).save("image.png")
PY
PATINA_DEVICE=cuda ./embed_image giant/model/giant.safetensors image.png patina.f32
PYTHONPATH=hf v/bin/python - <<'PY'
import numpy as np
import torch
from PIL import Image
from safetensors.torch import load_file
from transformers import Dinov2WithRegistersConfig, Dinov2WithRegistersModel

net = Dinov2WithRegistersModel(Dinov2WithRegistersConfig(
    hidden_size=1536, num_hidden_layers=40, num_attention_heads=24, image_size=224, patch_size=14,
    use_swiglu_ffn=True, num_register_tokens=4))
print(net.load_state_dict(load_file("giant/model/giant.safetensors")))
net = net.cuda().eval()
x = torch.from_numpy(np.asarray(Image.open("image.png")).copy()).permute(2, 0, 1) / 255
x = (x - torch.tensor([0.485, 0.456, 0.406]).view(3, 1, 1)) / torch.tensor([0.229, 0.224, 0.225]).view(3, 1, 1)
got = torch.from_numpy(np.fromfile("patina.f32", "<f4").copy()).view(64, 64, 1536)
apart = 0
with torch.no_grad():
    for r in range(4):
        for c in range(4):
            tile = x[None, :, r * 224 : r * 224 + 224, c * 224 : c * 224 + 224].cuda()
            want = net(tile).last_hidden_state[0, 5:].cpu().view(16, 16, 1536)
            apart = max(apart, (got[r * 16 : r * 16 + 16, c * 16 : c * 16 + 16] - want).abs().max().item())
print(f"Patina against PyTorch: at most {apart:.2e} apart; the numbers are about {got.abs().mean():.2f}")
PY
cp ./*.log /work/out/
step "Done"
sleep 2
