#!/usr/bin/env bash
# Train a tiny model on two machines of a Slurm cluster, have Slurm stop it on
# the way, and compare it with one trained in one go by one process: they have
# to be the same. Takes about a minute.
#
#   scripts/slurm-test-cluster.sh        # once
#   scripts/training-test.sh             # PYTHON and PATINA_SERVER_PROGRAM name others
#
# Needs Python with torch, numpy, safetensors and tifffile, and patina-server.
set -euo pipefail
cd "$(dirname "$0")/.."
python=${PYTHON:-python3}
PATINA_SERVER_PROGRAM=$(realpath "${PATINA_SERVER_PROGRAM:-target/debug/patina-server}")
export PATINA_SERVER_PROGRAM OMP_NUM_THREADS=1
work=$(mktemp -d)
job= failing=
trap 'scancel $job $failing 2>/dev/null || true; rm -rf "$work"' EXIT

"$python" - "$work" <<'PY'
import sys
import numpy as np, tifffile
rng = np.random.default_rng(1)
rows = ["uri,id,patient,group,data"]
for i in range(6):
    # Pink or purple tissue with dark nuclei, on glass.
    colour = [(215, 130, 175), (150, 110, 190)][i % 2]
    image = np.full((1792, 1792, 3), 243, np.uint8)
    image[224:1568, 224:1568] = colour
    for y, x in rng.integers(240, 1540, (1500, 2)):
        image[y : y + 12, x : x + 12] = (70, 45, 120)
    noise = rng.integers(-12, 12, image.shape)
    image = np.clip(image + noise, 0, 255).astype(np.uint8)
    about = {"axes": "YXS", "PhysicalSizeX": 0.5, "PhysicalSizeXUnit": "µm",
             "PhysicalSizeY": 0.5, "PhysicalSizeYUnit": "µm"}
    tifffile.imwrite(f"{sys.argv[1]}/{i}.ome.tif", image, tile=(256, 256),
                     photometric="rgb", metadata=about)
    rows.append(f"{i}.ome.tif,{i},P{i},{'ab'[i % 2]},public")
open(f"{sys.argv[1]}/list.csv", "w").write("\n".join(rows) + "\n")
PY
"$PATINA_SERVER_PROGRAM" training-set --slides "$work/list.csv" --out "$work/set.json" --held-out 0.3

train=("$python" training/train_dino.py --set "$work/set.json" --steps 200 --batch 4
  --dim 64 --depth 2 --prototypes 256 --save-every 40 --score-tiles 20 --name m --device cpu)
"${train[@]}" --out "$work/one" > "$work/one.log" 2>&1 &
one=$!

log=$work/two.log
touch "$log"
job=$(sbatch --parsable --nodes 2 --ntasks-per-node 1 --cpus-per-task 1 --output "$log" \
  training/train.sbatch "${train[@]}" --out "$work/two")
wait_for() {
  for _ in $(seq 240); do
    grep -q "$1" "$log" && return
    # Slurm waits two minutes before it runs a job a second time.
    [ "$(squeue -h -j "$job" -o %T 2>/dev/null)" != PENDING ] ||
      scontrol update "jobid=$job" StartTime=now 2>/dev/null || true
    sleep 0.5
  done
  echo "never came to $1:" >&2
  tail -n 40 "$log" >&2
  exit 1
}
# Beside it: a program that fails on one machine must not leave the other
# waiting, nor be started again.
bad=$work/bad.log
failing=$(sbatch --parsable --nodes 2 --ntasks-per-node 1 --cpus-per-task 1 --output "$bad" \
  training/train.sbatch bash -c '[ $RANK = 0 ] && exec sleep 600; sleep 1; exit 3')
wait_for '"step": 50,'
scancel --signal=TERM "$job"
wait_for 'start 2: 2 processes on 2 machines'
wait_for '"model"'
grep -q 'process 1 failed with code 3' "$bad" && [ -z "$(squeue -h -j "$failing" 2>/dev/null)" ] ||
  { echo "a failure on one machine did not end the job:" >&2; cat "$bad" >&2; exit 1; }
wait "$one" || { tail -n 40 "$work/one.log" >&2; exit 1; }

"$python" - "$work" <<'PY'
import sys
from safetensors.torch import load_file
one, two = (load_file(f"{sys.argv[1]}/{n}/model/m.safetensors") for n in ("one", "two"))
apart = max((one[k] - two[k]).abs().max().item() for k in one)
print(f"two machines, stopped once, against one process: at most {apart:.1e} apart")
sys.exit(not apart < 1e-4)
PY
