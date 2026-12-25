#!/usr/bin/env bash
# Train a tiny network with the published OpenMidnight recipe, without a GPU:
# on two machines of a Slurm cluster, with Slurm stopping it on the way, and
# again in one go. The two have to be the same. Takes about two minutes.
#
#   scripts/slurm-test-cluster.sh        # once
#   PYTHON=... OPENMIDNIGHT=... scripts/openmidnight-test.sh
#
# OPENMIDNIGHT is a copy of github.com/MedARC-AI/openmidnight at the commit that
# training/train_openmidnight.py names, PYTHON one with the packages it asks for
# (xFormers aside), and with tifffile. Not in the automatic checks, as those
# packages are many.
set -euo pipefail
cd "$(dirname "$0")/.."
python=${PYTHON:-python3}
PATINA_SERVER_PROGRAM=$(realpath "${PATINA_SERVER_PROGRAM:-target/debug/patina-server}")
export PATINA_SERVER_PROGRAM OMP_NUM_THREADS=1 PYTHONWARNINGS=ignore
work=$(mktemp -d)
jobs=
trap 'scancel $jobs 2>/dev/null || true; rm -rf "$work"' EXIT

"$python" scripts/make-training-slides.py "$work"
"$PATINA_SERVER_PROGRAM" training-set --slides "$work/list.csv" --out "$work/set.json" \
  --held-out 0.3 --every-level

# As the recipe, but small, for few steps, and in full precision.
settings=(
  train.use_pretrained=false train.batch_size_per_gpu=2 train.num_workers=1
  train.OFFICIAL_EPOCH_LENGTH=4 optim.epochs=5 optim.early_stop=5 optim.warmup_epochs=1
  teacher.warmup_teacher_temp_epochs=2 crops.local_crops_number=2
  crops.global_crops_size=112 crops.local_crops_size=56 compute_precision.grad_scaler=false
)
for part in dino ibot; do
  settings+=($part.head_n_prototypes=64 $part.head_hidden_dim=64)
done
for who in student teacher; do
  for part in backbone dino_head ibot_head; do
    for what in param reduce; do
      settings+=(compute_precision.$who.$part.mixed_precision.${what}_dtype=fp32)
    done
  done
done
submit() {
  sbatch --parsable --nodes 2 --ntasks-per-node 1 --cpus-per-task 1 --output "$work/$1.log" \
    training/train.sbatch "$python" scripts/openmidnight_on_cpu.py \
    --code "$OPENMIDNIGHT" --config "$OPENMIDNIGHT/dinov2/configs/train/vits14_reg4.yaml" \
    --set "$work/set.json" --out "$work/$1" --name m \
    --save-every 8 --teacher-every 4 --average 3 "${settings[@]}"
}
wait_for() {
  for _ in $(seq 360); do
    grep -q "$3" "$work/$1.log" 2>/dev/null && return
    # Slurm waits two minutes before it runs a job a second time.
    [ "$(squeue -h -j "$2" -o %T 2>/dev/null)" != PENDING ] ||
      scontrol update "jobid=$2" StartTime=now 2>/dev/null || true
    sleep 0.5
  done
  echo "$1 never came to $3:" >&2
  tail -n 40 "$work/$1.log" >&2
  exit 1
}
stopped=$(submit stopped)
jobs=$stopped
wait_for stopped "$stopped" '^saved step 8 '
scancel --signal=TERM "$stopped"
wait_for stopped "$stopped" '^starting at step [1-9]'
grep -E '^(saved|stopped|starting)' "$work/stopped.log"
wait_for stopped "$stopped" '^{"model"'
whole=$(submit whole)
jobs="$stopped $whole"
wait_for whole "$whole" '^{"model"'

"$python" - "$work" <<'PY'
import sys
from safetensors.torch import load_file
one, two = (load_file(f"{sys.argv[1]}/{n}/model/m.safetensors") for n in ("whole", "stopped"))
apart = max((one[k] - two[k]).abs().max().item() for k in one)
print(f"stopped once, against in one go: at most {apart:.1e} apart")
sys.exit(apart != 0)
PY
