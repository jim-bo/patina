#!/bin/bash
# Train on one or more machines of a Slurm cluster, as one job:
#
#   sbatch --nodes 2 --ntasks-per-node 4 --gpus-per-node h100:4 \
#     --cpus-per-task 16 --mem 0 --time 1-00:00:00 --partition gpu \
#     training/train.sbatch \
#     python training/train_dino.py --set set.json --out /shared/run --name my-encoder
#
# After the script comes the command, which is started once for each GPU
# (`--ntasks-per-node`). Put a container's command in front of it if you use
# one: apptainer exec --nv image.sif python ...
#
# Two minutes before the time is up, or when Slurm takes the machines back, the
# program is told to stop (SIGTERM). If it then ends with code 75, the job goes
# back in the queue and goes on from its saved state. Slurm itself queues the
# job again when a machine is lost. Any other error ends the job. Keep `--out`
# on storage that every machine sees.
#
# Not only for train_dino.py: any program that reads MASTER_ADDR, MASTER_PORT,
# RANK, WORLD_SIZE and LOCAL_RANK, as PyTorch's do, and keeps to code 75.
#SBATCH --job-name=patina-train
#SBATCH --requeue
#SBATCH --open-mode=append
#SBATCH --signal=TERM@120
set -u
if [ $# = 0 ]; then
  echo "say what to run: sbatch ... train.sbatch python train_dino.py ..." >&2
  exit 2
fi

MASTER_ADDR=$(scontrol show hostnames "$SLURM_JOB_NODELIST" | head -n 1)
MASTER_PORT=$((20000 + SLURM_JOB_ID % 10000))
export MASTER_ADDR MASTER_PORT
if [ -n "${SLURM_CPUS_PER_TASK:-}" ]; then
  # Newer versions of Slurm do not hand this on by themselves.
  export SRUN_CPUS_PER_TASK=$SLURM_CPUS_PER_TASK
  # Each process reads slides with its own processors, not all the machine's.
  export RAYON_NUM_THREADS=$SLURM_CPUS_PER_TASK
fi

echo "== $(date -u +%FT%TZ) job $SLURM_JOB_ID, start $((${SLURM_RESTART_COUNT:-0} + 1)): $SLURM_NTASKS processes on $SLURM_JOB_NUM_NODES machines"
# If one process fails, the others would wait for it for ever, so it ends them.
# Not with --kill-on-bad-exit: to that, code 75 is a failure too, and the first
# process to stop in good order would take the others down with it.
# The trap keeps the shell for as long as its program needs to stop.
srun bash -c '
  export RANK=$SLURM_PROCID WORLD_SIZE=$SLURM_NTASKS LOCAL_RANK=$SLURM_LOCALID
  trap : TERM
  "$@"
  code=$?
  if [ $code != 0 ] && [ $code != 75 ]; then
    echo "== process $RANK failed with code $code" >&2
    scancel --signal=KILL "$SLURM_JOB_ID.$SLURM_STEP_ID"
  fi
  exit $code' patina "$@"
code=$?
if [ $code = 75 ]; then
  echo "== stopped early; asking Slurm to queue the job again"
  scontrol requeue "$SLURM_JOB_ID" && exit 0
  echo "== it did not: submit the same command again to go on"
fi
exit $code
