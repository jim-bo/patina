# Training networks on your slides

Patina prepares slides for training an image network, feeds the tiles to the
training program, and takes the trained network back as an
[encoder](compute.md#embedding-slides). The training itself is a Python program
with PyTorch: yours, a published recipe, or the small one that comes with Patina.

**To try ideas in a notebook, start with [From a notebook](#from-a-notebook).** The numbered steps
after it are the commands underneath, for longer runs.

It runs on one machine or on several of a Slurm cluster, on brightfield and fluorescence slides, by
commands. Starting it from the server, or in a cloud, comes later.

## From a notebook

[find_metastases.ipynb](https://github.com/jim-bo/patina/blob/main/training/notebooks/find_metastases.ipynb)
goes the whole way on public slides: from outlines in Patina to a model, back to Patina to look at
its mistakes, and round again with better labels. Copy it for your own project.

```python
from patina_project import Patina      # training/patina_project.py, needs numpy

project = Patina("http://127.0.0.1:7272", token).project("Lymph node metastases")
v1 = project.training_set("sets/v1", ["Tumor", "Other"], rest="Other", held_out=0.2)

v1.tiles                               # a table: slide, tile, x, y, label, held_out
v1.dataset(v1.tiles, transform)        # pictures and labels, for a PyTorch DataLoader

project.show_scores(slide, v1, tiles, scores, "Tumour score")      # colours over the slide
project.ask(slide, v1, tiles[0], "Is there tumour here?")          # a note, pinned to the place
```

![Tumour scores of a model over a CAMELYON16 slide, beside the published outlines](screenshots/training-scores.png)

*Scores from the notebook on slide `tumor_020`: yellow is high. The red outlines are the dataset's own, which on this slide are not
complete. No pathologist has checked the scores.*

- **The token** of the server that the app starts on your computer is in `server/local-token` in Patina's
  settings folder. A shared server gives you one when you [sign in](api.md). Keep it out of the notebook.
- **`patina-server`** has to be on that computer too: it cuts the tiles. The slides stay on the server and are read
  through it, as far as you may see them.
- **Labels are the classes of the outlines.** A tile has one if at least three quarters of it (`cover`) lies in outlines of that
  class. `rest` names the class of tissue that no outline touches. Leave it out unless everything
  was outlined, or say which slides were with `complete`.
- **Outlines that are drafts are left out**, until a person approves them.
- **Patients are kept apart whole**, by the key-value `Case` of each slide (`patient`). A slide without one
  counts as a patient of its own.
- **A folder holds one version for good.** When outlines have changed, make the next version in another folder. The set
  records the version of each slide's outlines.
- **Scores take the place of the cells** on a slide. If there are any, `show_scores` says so and stops, unless you add
  `replace=True`.
- **Slides are taken as identified** unless their [data tag](compute.md#where-data-may-go) says otherwise. The set carries the
  strictest tag of its slides.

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
- **`--every-level`** takes tiles from any place in the tissue and from every zoom level the
  file holds, instead of a grid at one size, as [OpenMidnight](#a-published-recipe-openmidnight)
  does. Levels of a slide count as its tiles do, so `balance="tiles"` draws each level of each
  slide equally often. A place is kept when more than 60% of it is stained by that
  recipe's rule of colour, which is made for haematoxylin and eosin (H&E): use it for H&E slides only.
- **`--channels "DAPI=200,CD8=200"`** is for fluorescence slides: the channels the network is given, in
  this order, by the names the slides have, and the intensity of each that counts as full. What is
  brighter is cut off there. `--subtract Autofluorescence` takes a channel away from each of them first.
  Slides without one of the channels are left out, and named. Tiles are then chosen by brightness, as
  [AdvDINO](https://arxiv.org/abs/2508.04955) does: the mean of a tile is above Otsu's threshold for the slide in at least one
  channel, and next to nothing in none. `--min-tissue` has no part in it. The set also holds each
  channel's mean and standard deviation over up to 4,096 of its tiles.
- **`--classes Tumor,Stroma`** labels the tiles by outlines, from GeoJSON files named in a column `outlines`. `--cover` is how
  much of a tile has to lie in them (0.75), and `--rest NAME` the class of tissue that no outline touches, except on slides with `no`
  in a column `complete`. Tiles without a label are left out.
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
        tile.pixels      # height x width x 3 (or the set's channels), or None with tile.error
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
- **`pick`** gives the tiles you list, in that order. `TrainingSet("set.json").tiles` is a table of all of them to choose from.
- **Slides on a Patina server** can be in the list, as `https://.../api/v1/images/ID`. Put the server's address in
  `PATINA_SERVER` and your token in `PATINA_TOKEN`. The token goes to that server only.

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

### A published recipe: OpenMidnight

[OpenMidnight](https://github.com/MedARC-AI/openmidnight) ([paper](https://arxiv.org/abs/2611.00064),
code under Apache-2.0) is an open recipe for a pathology foundation model: a ViT-g/14 that starts from
Meta's DINOv2 and goes on with DINO and iBOT on H&E slides of TCGA. `training/train_openmidnight.py` runs
its own code, unchanged, and gives it tiles straight from your slides:

```sh
git clone https://github.com/MedARC-AI/openmidnight
git -C openmidnight checkout 3cbf163cfd04cf9285ddd7e1f887ae7ea7afc24e
(cd openmidnight && ./install.sh)      # Python 3.10, PyTorch 2.8, xFormers

patina-server training-set --slides list.csv --out set.json --every-level --held-out 0

sbatch --nodes 1 --ntasks-per-node 8 --gpus-per-node h100:8 --cpus-per-task 12 \
  --time 2-00:00:00 --partition gpu \
  training/train.sbatch openmidnight/.venv/bin/python training/train_openmidnight.py \
    --code openmidnight --set set.json --out /shared/run --name my-encoder \
    train.num_workers=6
```

- **What is the recipe's**: the network, losses, crops and colour changes, schedules and settings.
  Other settings go at the end of the command, as `optim.base_lr=2e-4`. The learning rate follows
  the number of GPUs by the recipe's own rule.
- **What is Patina's**: the tiles, drawn as the recipe draws them but without its prepared list of
  places; saving and stopping; and the finished model.
- **Stopping is safe**, as above. The state is saved every 1,250 steps (`--save-every`). A run goes on only
  with the same number of GPUs, and says so otherwise.
- **The finished model** is the average of the last five teachers, one saved every 12,500 steps, as in the
  paper. Patina reads slides for it at 0.5 microns per pixel (`--use-at`).
- **Nothing is sent to Weights & Biases**, which the recipe does by default. `--wandb` turns it on; it
  is an outside service that gets the settings, the losses and the code. The first start downloads
  Meta's weights from the internet.
- **Room**: about 40 GB for the state while it is being replaced, and 5 GB for each saved teacher, 12 in a
  whole run. These are worked out from the network's size, not measured.

**Time.** The paper's run took about 40 hours on eight H100s for 137,500 steps of 384 tiles. That is 46
tiles a second for each GPU. On processors of a cloud machine, reading them from TCGA slides on a local
disk took 2.1 processors and the recipe's crops 1.8, so give each GPU at least 6, and more when
slides come over a network. A network this large at 48 tiles each may not fit in 40 GB.

**GPUs newer than the recipe.** Its attention library, xFormers 0.0.32, does not run on NVIDIA's Blackwell
GPUs. `--plain-attention` uses PyTorch's own instead, which gives the same numbers but for rounding. It
should not be needed on A100, H100 and H200, where neither has been tried.

**What was tried.**

- **The full-size network on one GPU**, an RTX PRO 6000 with 96 GB on Google Cloud, with
  `--plain-attention`: 200 steps from Meta's weights, on three public slides. It was stopped after 102 steps, saved in
  12 seconds and went on. A step of 32 tiles took 1.02 seconds, 31 tiles a second, and it did not wait for tiles. The recipe's
  48 tiles a step did not fit: one GPU has to hold all of the optimiser's state, which the recipe spreads
  over eight.
- **The finished model** gave the same numbers in Patina as in PyTorch, to 0.00006, where a number is about 0.9.
- **Stopping, on a GPU**: the recipe's smallest network, stopped halfway, ended within 0.00012 of one that
  never stopped. Two runs that never stopped were 0.0001 apart, because GPUs do not add in a fixed order.
- **Two machines** of a test cluster, on processors with a tiny network: stopped by Slurm on the way, it ended with
  exactly the network of a run in one go (`scripts/recipe-test.sh openmidnight`).

That shows that the machinery works. **200 steps on three slides say nothing about how good a model gets. Not
tried: several GPUs, a whole run, and so whether the result is as good as the published one.**

## 4. Use the model

Copy the two files in `run/model/` into Patina's models folder, on the server and
on the workers. The model is then an encoder for the step `embed`: give its name as
`detector`, and the `pixel_size_um` it was trained at. One for fluorescence slides finds its channels by
name and says so when a slide lacks one. `GET /api/v1/analysis/detectors`, and
`list_detectors` for agents, show how it was made: the training set's id and data
tag, the recipe and its checksum, the settings and the scores.

A model trained on patient data should be treated as patient data until someone
has decided otherwise. Its data tag says so, but Patina doesn't stop you from
copying the files.
