# Training networks on your slides

Patina prepares slides for training an image network, feeds the tiles to the
training program, and takes the trained network back as an
[encoder](compute.md#embedding-slides). The training itself is a Python program
with PyTorch: yours, a published recipe, or the small one that comes with Patina.

It runs on one machine or on several of a Slurm cluster, on brightfield slides, by
commands. Starting it from the server, or in a cloud, comes later.

## 1. Freeze a training set

List the slides in a CSV file:

```csv
uri,id,patient,group,data,held_out
loc://archive/a.svs,a,P1,artery,deidentified,no
loc://archive/b.svs,b,P2,pancreas,deidentified,yes
```

Only `uri` is needed: a file, from the list's folder, or a
[slide address](storage.md).

```sh
patina-server training-set --slides list.csv --out set.json --storage storage.toml
```

- **Tissue** is found on every slide and cut into tiles of 224 pixels at 0.5 microns
  per pixel (`--tile`, `--pixel-size`). Tiles that are less than a quarter tissue
  are left out (`--min-tissue`).
- **Patients are held out whole**, a tenth of them (`--held-out`). The choice goes by
  the patient's name in the list alone, so adding slides later moves nobody from
  one side to the other, unless the set is so small that a side would be empty.
  A `held_out` column decides it instead, as published test sets do. Fill in
  `patient`: a slide without one counts as a patient of its own.
- **The set has an id** that follows from what is in it. The same slides stored
  elsewhere are the same set. Patina refuses a set that was changed by hand.
- **Its data tag** is the strictest of its slides'. A plain file whose `data` is
  empty counts as identified. See [where data may go](compute.md#where-data-may-go).

The file holds the names from your list and the slides' addresses. Keep it as
safely as the list.

## 2. Read the tiles

```python
from patina_tiles import Tiles   # training/patina_tiles.py, needs numpy

with Tiles("set.json", balance="groups", seed=1, start=step * batch) as tiles:
    for tile in tiles:
        tile.pixels      # height x width x 3, or None with tile.error
```

- **Any slide Patina opens** can be read, at the set's microns per pixel, whatever
  the scanner's.
- **`balance`** draws `tiles`, `slides` or `groups` equally often. Nothing comes a
  second time before all others of its kind came once.
- **The order can be worked out for any step.** To go on after a stop, start at the
  step where it stopped: there is nothing else to save.
- **One GPU** has been tried: an NVIDIA L4 on Google Cloud, 300 steps of 32 tiles. It was stopped
  halfway and went on; its weights then differed by at most 0.00002 from a run that never
  stopped. That is a check of the machinery, not of the model, which did not get better.
- **Several GPUs** each get their own part with `rank` and `world`. `start` counts over
  all of them, so a run can go on with another number of GPUs.
- **A tile that can't be read** comes with the reason instead of ending the run.
- **`held_out=True`** gives the held-out tiles, each once.

It starts `patina-server training-tiles`, which has to be on the `PATH`, or named
in `PATINA_SERVER_PROGRAM`.

Patina's [data rules](compute.md#where-data-may-go) are kept by the server when it
hands out jobs. These commands are run by you, without a server, so where they
run is up to you, and reading the slides is not in the movement log.

## 3. Train

```sh
python training/train_dino.py --set set.json --out run --name my-encoder \
  --steps 10000 --batch 64
```

This small trainer teaches a DINOv2-shaped network by self-distillation (DINO). It
proves the way from slides to a model. **It is not a recipe for a foundation
model, and it has not yet made a useful one.** In a first try, 800 steps on 832 tiles
of three people, it told artery from pancreas in two other people no better
(51%) than untrained networks (51 to 58%). DINOv2 small as published got 92% on the same
tiles. `--init` starts from published DINOv2 weights
without register tokens. Needs PyTorch and safetensors.

- **Stopping is safe.** The state is saved every 100 steps, and at once on SIGTERM,
  which Slurm sends before it takes a machine back. The program then ends with
  code 75; the same command goes on. On processors the result is the same as
  without the stop, bit for bit.
- **The score** is how often a held-out tile's ten nearest training tiles vote for
  its own group. It is given next to chance and to the same network before
  training, because colour alone tells many tissues apart. It needs a `group`
  for at least two kinds of slides.

### On several GPUs and machines

On a Slurm cluster, give the same command to `training/train.sbatch`:

```sh
sbatch --nodes 2 --ntasks-per-node 4 --gpus-per-node h100:4 --cpus-per-task 16 \
  --time 1-00:00:00 --partition gpu \
  training/train.sbatch \
  apptainer exec --nv image.sif \
  python training/train_dino.py --set set.json --out /shared/run --name my-encoder \
    --steps 100000 --batch 1024
```

- **One process for each GPU** (`--ntasks-per-node`). `--batch` is shared out over all of
  them, so it has to divide evenly, and the model is the same however many there are, but for
  rounding. Keep to one type of GPU: every step waits for the slowest.
- **`--out` and the slides** have to be where every machine sees them.
- **When the time is nearly up**, or Slurm takes the machines back, the program saves and the job
  goes back in the queue, as often as it takes. It goes on after a machine is lost too, from the
  last save. Slurm itself waits about two minutes before it runs a job again. `scancel` ends it
  for good; the same command goes on from there.
- **Any other error ends the job** on all machines, and it is not tried again.
- **Is it reading or computing?** Each line of the log has `tiles_a_second` and
  `part_spent_waiting_for_tiles`. If the second is more than a few hundredths, the GPUs are waiting for
  slides: give each process more processors, or bring the slides nearer.
- **On one machine without Slurm**: `torchrun --nproc-per-node 4 training/train_dino.py ...`.
- **Your own program** can use `train.sbatch` too, if it reads `RANK`, `WORLD_SIZE`, `LOCAL_RANK`,
  `MASTER_ADDR` and `MASTER_PORT`, as PyTorch's do, and ends with code 75 when it wants
  to be run again.

This was tried on processors, on a test cluster whose machines are one computer. Several GPUs,
and a real cluster, have not been tried. First see what yours can do with
[`compute check`](compute.md#trying-out-a-cluster).

## 4. Use the model

Copy the two files in `run/model/` into Patina's models folder, on the server and
on the workers. The model is then an encoder for the step `embed`: give its name as
`detector`, and the `pixel_size_um` it was trained at. `GET /api/v1/analysis/detectors`, and
`list_detectors` for agents, show how it was made: the training set's id and data
tag, the recipe and its checksum, the settings and the scores.

A model trained on patient data should be treated as patient data until someone
has decided otherwise. Its data tag says so, but Patina doesn't stop you from
copying the files.
