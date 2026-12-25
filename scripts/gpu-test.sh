#!/bin/bash
# What scripts/gcp-gpu-test.mjs runs on the rented computer: a plain Ubuntu
# with an NVIDIA GPU, and /work with Patina, slides and room for results.
set -uo pipefail
exec > >(tee /work/out/log.txt) 2>&1
cd /tmp && date -u
step() { echo; echo "== $1 ($(date -u +%T))"; }

step "The computer"
export LD_LIBRARY_PATH=/usr/local/nvidia/lib64:/usr/lib/x86_64-linux-gnu
/usr/local/nvidia/bin/nvidia-smi || nvidia-smi
nproc
free -g

step "Installing"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq || exit 1
apt-get install -y -qq --no-install-recommends python3-venv ca-certificates libstdc++6 procps >/dev/null || exit 1
python3 -m venv v || exit 1
v/bin/pip -q install --no-cache-dir torch==2.7.1 --index-url https://download.pytorch.org/whl/cu126 || exit 1
v/bin/pip -q install --no-cache-dir numpy safetensors || exit 1
# PyTorch brings NVIDIA's libraries, which Patina uses too.
for d in "$PWD"/v/lib/python3*/site-packages/nvidia/*/lib; do
  LD_LIBRARY_PATH="$LD_LIBRARY_PATH:$d"
done
cp /work/in/patina-server /work/in/device_check /work/in/analysis_tests . || exit 1
chmod +x patina-server device_check analysis_tests
cp -r /work/in/training /work/in/slides . || exit 1
ldd device_check | grep "not found"
./patina-server --data data models download stardist-he dinov2-small cellpose-sam || exit 1

step "Cellpose-SAM, one tile on the GPU and the processor"
PATINA_TEST_CPSAM=data/models/cellpose-sam.pt PATINA_DEVICE=cuda \
  timeout 300 ./analysis_tests --ignored --nocapture gpu_and_processor

step "Networks on the GPU"
PATINA_TRY_CELLPOSE_SAM_ON_GPU=1 PATINA_DEVICE=cuda timeout 420 ./device_check data/models slides/pancreas-he.ome.tif gpu.json
cp gpu.json /work/out/

step "Networks on this computer's processor"
PATINA_DEVICE=cpu timeout 420 ./device_check data/models slides/pancreas-he.ome.tif cpu-there.json
cp cpu-there.json /work/out/

if [ "${1:-}" = networks ]; then
  step "Done"
  exit
fi

step "How fast tiles are read"
./patina-server training-set --slides slides/list.csv --out set.json || exit 1
time ./patina-server training-tiles --set set.json --end 6000 | wc -c

step "Training on the GPU"
train() {
  exec v/bin/python training/train_dino.py --set set.json --out "$1" --name "$1" \
    --patina ./patina-server --device cuda \
    --init data/models/dinov2-small.safetensors --init-licence Apache-2.0 \
    --steps 300 --batch 32 --save-every 100 --rate 1e-5 --balance groups --score-tiles 500
}
time (train whole)
(train parts) > parts.txt 2>&1 &
pid=$!
for _ in $(seq 1500); do
  grep -q '"step": 150' parts.txt && break
  kill -0 "$pid" 2>/dev/null || break
  sleep 0.2
done
kill -TERM "$pid"
wait "$pid"
echo "told to stop: code $?"
tail -1 parts.txt
(train parts)
v/bin/python - <<'PY'
from safetensors.torch import load_file

a, b = (load_file(f"{n}/model/{n}.safetensors") for n in ("whole", "parts"))
print("largest difference between the models:", max((a[k] - b[k]).abs().max().item() for k in a))
PY
cp whole/model/whole.json parts/model/parts.json /work/out/

step "Done"
