# Compute: Slurm, clouds and other backends

A Patina server can run cell detection, cell measuring, slide QC, embedding and
the PHI check itself, or leave them for a **worker** next to the data (see [storage.md](storage.md#jobs-next-to-the-data)). This page
is about the second case: how a worker hands jobs to a batch system, how to
add a new one (a site's own cluster setup, Cloud Run, Cloud Batch, AWS
Batch, Azure, Kubernetes, GA4GH TES), and how to say which compute may run
which data when there is more than one.

To use a cluster from the desktop app alone, over SSH and with no server, see
[Your cluster over SSH](clusters.md).

It is written for whoever connects Patina to a cluster or cloud account,
including an AI assistant doing that work for a site.

## Two layers

1. **The worker protocol** (fixed): how any compute talks to the server.
   Plain HTTPS from the worker to the server, so no compute needs an open
   port.
2. **Launchers** (one per backend): how a claimed job becomes a run on that
   backend, and how the worker watches it.

Slurm (`worker --slurm`) and child processes (`worker --processes`) are the
launchers built in today. A new backend is a new launcher; nothing on the
server changes.

## The worker protocol

All calls carry `Authorization: Bearer <API token>` of an administrator or
an account in `[jobs] workers`. `name` is the worker's own name; the server
calls it `<account>/<name>`.

| Call | What it does |
|---|---|
| `POST /api/v1/worker/claim` `{name, locations, kinds, detectors, device, target}` | The oldest queued job this worker may run, or `{"job": null}`. The claim lasts one lease (60 s). |
| `GET /api/v1/worker/jobs/{id}?name=` | The job again, for the worker that claimed it only: how a cloud batch job with no shared folder gets its job. |
| `POST /api/v1/worker/jobs/{id}/report` `{name, done, total, message}` | Progress. Renews the lease. Answers `{"cancel": true}` once someone cancelled. |
| `POST /api/v1/worker/jobs/{id}/detections?name=` | The results (Patina's detections encoding). Finishes the job. |
| `POST /api/v1/worker/jobs/{id}/slides/{slide}?name=` | One slide's result, for a job over a batch of slides (below). The last one finishes the job. |
| `GET /api/v1/worker/jobs/{id}/slides/{slide}/detections?name=` | The slide's stored cells, for measuring them. |
| `POST /api/v1/worker/jobs/{id}/moves` `{name, what, slide, to, allows, ...}` | Asks to copy a slide nearer, and says what was copied or deleted ([movement log](#the-movement-log)). |
| `POST /api/v1/worker/jobs/{id}/fail` `{name, error}` | It failed (or stopped: `error` = `"cancelled"`). |

A claim that is not renewed runs out and the job goes back in the queue;
after three tries it fails. The full schemas are in the API reference.

## Steps, batches and runs

A **step** is one kind of work done slide by slide: `detect`, `measure`,
`slide_qc`, `phi_check` or [`embed`](#embedding-slides). A **run** does one step on many slides:

```sh
curl -H "Authorization: Bearer $PATINA_TOKEN" -H "Content-Type: application/json" \
  -d '{"step": "slide_qc"}' https://patina.example.org/api/v1/projects/PROJECT/runs
```

The body takes `step`, `slides` (left out: all of the project's), `detector`,
`params` and `again`. Agents have the same as `start_run`, `run_status` and
`cancel_run`.

- **Each slide runs where its data is.** Slides are grouped by storage location,
  and each group goes to a worker or stays on the server by the same rules as
  a single detection.
- **A worker gets slides in batches** of 10 (more in a run of over 2,000 slides),
  as one job: one Slurm job does several slides, and does not wait in the queue
  for each.
- **An interrupted batch goes on where it stopped.** Each slide's result is sent
  when it is ready, and whoever claims the job next is told which are
  `finished`. A slide that fails does not stop the others; `run_status` lists it
  with the reason.
- **Slides already done are left out:** those whose stored result was made by
  the same step with the same settings, unless `again` is true. Measuring is
  always done, because the cells may have changed.

The PHI check on a worker uses the server's rules, and needs the same OCR
models: a worker without them fails the slide instead of finding less.
Update workers together with the server. A worker of an older version takes
detection jobs only, and can't do them in batches.

## What a job runs

Whatever the backend, the job itself runs the same program, in one of two
ways:

- `patina-server worker exec FILE`: the details the launcher wrote to FILE,
  in a folder the job also sees (Slurm, child processes).
- `patina-server worker exec --job ID`, or without arguments and with the id in
  `PATINA_JOB`: the job is read from the server.
  Everything else comes from the environment, which suits cloud batch jobs:

| Variable | |
|---|---|
| `PATINA_SERVER` | the server's URL |
| `PATINA_TOKEN` | the API token (from the backend's secret store) |
| `PATINA_WORKER_NAME` | the launching worker's `--name`, so the server knows the job is its |
| `PATINA_STORAGE` or `PATINA_STORAGE_TOML` | the storage locations, as a file or as its text |
| `PATINA_MODELS` | model folders (optional) |
| `PATINA_DEVICE` | `cpu`, `cuda`, `cuda:N` or `metal` (optional) |
| `PATINA_CA_CERT` | the server's own CA certificate file, if it has one (optional) |
| `PATINA_PROXY_SECRET` | the secret in the server's `proxy_secret_file`, when it answers [another site](server.md#a-server-open-to-the-public) only (optional) |

Either way the job reads the slide through its own view of the storage,
reports progress (so it keeps the claim alive and sees cancels), and sends
the results or says it failed.

The server image (`ghcr.io/jim-bo/patina-server`, built at each release) has
`patina-server` in it, so it can run jobs as is: override its entrypoint
with `patina-server worker exec --job ID`. It is built without GPU support;
a CUDA build needs `--features cuda` (see [analysis.md](analysis.md#on-a-gpu)).

## Trying out a cluster

```sh
patina-server compute check --slurm --spool /shared/patina/spool \
  --storage /shared/patina/storage.toml --device cuda \
  --sbatch-args "--partition gpu --gres gpu:1" \
  --wrap-with "apptainer exec --nv /shared/patina/patina.sif"
```

Run it on a login node, with the options that real work gets. It submits four
small jobs, waits for them (half an hour at most, `--wait`), and says whether

- jobs can be submitted and cancelled;
- the GPU calculates, and gets the same numbers as the processor;
- each storage location can be read from there, and how fast. The first file it
  finds may already be in the machine's memory, which makes it look faster;
- a program that Slurm tells to stop hears of it, in its container too, and is
  started again later;
- two machines can talk to each other, which training on several needs. This is
  plain TCP: a cluster's faster network, if it has one, is not measured;
- with `--server URL`, the machines reach the Patina server.

The report, `compute-check.md`, has no names, paths or addresses in it, so it can
be shared. The reasons for what did not work can hold those, and are only on your
screen. The jobs' logs stay in the spool folder.

Without `--slurm` it tries out the computer it runs on.

### Without a server

The desktop app's [runs over SSH](clusters.md) use the same program and the same
steps, but nothing talks to a server: `patina-server worker exec --folder DIR`
reads `DIR/job.json` and leaves each slide's result in `DIR/out`, where the
app collects it. `patina-server worker about` prints what the program can run.

## Writing a launcher

In Rust, implement `patina_server::launcher::Launcher` and pass it to
`patina_server::launcher::drive`:

```rust
pub trait Launcher {
    fn backend(&self) -> &str;          // "Slurm", for messages
    fn max_jobs(&self) -> usize;        // jobs given to the backend at once
    fn submit(&mut self, run: &Run, token: &str) -> Result<String, String>;
    fn poll(&mut self, run: &Run, handle: &str) -> State;
    fn cancel(&mut self, run: &Run, handle: &str);
}
pub enum State { Queued, Running, Done, Failed(String) }
```

`drive` does the part every backend shares: it claims jobs, calls `submit`
(the returned handle is the backend's own job id), reports for each job
while `poll` says `Queued` so the claim does not run out, calls `cancel` if
someone cancels it then, and fails the Patina job with the reason when
`poll` says `Failed`. Once `poll` says `Running` the job reports for itself.

`run.details` holds what `worker exec` needs (server, worker name, device,
the job). `LaunchOptions` writes it to a spool folder for backends that
share one; a cloud launcher sets the environment above instead and runs
`worker exec --job {run.id}`.

The rules a launcher must keep:

- **The token goes only into the job's environment**, never a file, a
  command line or a log. On a cloud, store it in the secret manager and
  reference it from the job.
- **Call the backend with the backend's own identity** (a service account,
  an IAM role, a managed identity, the worker's Unix account), never with
  long-lived keys in a settings file.
- **Report `Failed` with something useful**: the end of the job's log, or
  the backend's reason.

`src/slurm.rs` (about 120 lines) and `Processes` in `src/launcher.rs` are
the examples.

## The conformance tests

`crates/patina-server/tests/launchers.rs` checks that a launcher behaves:

1. a job runs on the backend and its cells reach the server;
2. the API token is in no file the launcher wrote;
3. a job that ends without results fails, with the end of its log;
4. for backends with a queue, cancelling a queued job cancels it on the
   backend;
5. with `--stay`, one backend job does several of the server's jobs.

They run against child processes always, and against Slurm with
`PATINA_TEST_SLURM=1` (after `scripts/slurm-test-cluster.sh`). A new
launcher adds a case: `conformance(&site, "MyBackend", &|l| ...)`. For a
site's own cluster, run the same test there with that site's `sbatch`
options.

## Embedding slides

The step `embed` cuts a slide's tissue into tiles and describes each one in
numbers with a pretrained image network. Models of whole slides learn from these
instead of from pixels.

```sh
curl -H "Authorization: Bearer $PATINA_TOKEN" -H "Content-Type: application/json" \
  -d '{"step": "embed", "params": {"pixel_size_um": 0.5}}' \
  https://patina.example.org/api/v1/projects/PROJECT/runs
```

- **The encoder** is `detector`, DINOv2 small when left out. That one was trained on
  photographs, not on pathology, so take it as a check that everything works more
  than as the best features. [UNI2-h and CONCH v1.5](#pathology-encoders) were
  trained on tissue. Install an encoder with the other [models](analysis.md); a
  worker needs it in its `--models` folder.
- **The tiles** lie side by side, read at `pixel_size_um` microns
  per pixel (0.5 when left out). They are 224 x 224 pixels for DINOv2 small,
  256 x 256 for UNI2-h and 512 x 512 for CONCH v1.5. A tile counts as tissue when at least
  `min_tissue` of it (0.25) has colour. Pen marks have colour too. Slides need a
  known pixel size. Fluorescence slides need an encoder
  [trained on their channels](training.md), which finds tiles by
  brightness instead.
- **To save time**, `tiles` describes only so many of a slide's tiles, drawn by chance. The same slide
  always gives the same ones. Their file goes in a folder of its own, whose name ends in `_500tiles` for 500. A model of whole slides may need fewer than you think, but check that on
  your own study first.
- **The numbers stay next to the slide**, in the folder the location names with
  `results_in`, at `embeddings/PROJECT/ENCODER_224px_0.5um/SLIDE.h5` (with the encoder's own tile size). Files are named by slide
  id, not slide name. Without a location that names one, the server uses
  `results` in its data folder; a worker fails the slide and says what to set.
- **The server keeps where the file is**, with its size, SHA-256 and what made it, in
  the slide's key-values. The slide's [data tag](#where-data-may-go) is in the
  record and in the file: what is made from a slide is as private as the slide.
- **The file** has the layout many pathology tools use for features:
  `features` (tiles x numbers) and `coords` (each tile's top-left corner in
  full-resolution pixels, with `patch_size` and `patch_size_level0`). [Trident](trident.md) 0.3.2, for one, reads it.
  h5py gives the file's text attributes as bytes.

```python
import h5py
with h5py.File("SLIDE.h5") as f:
    features, coords = f["features"][:], f["coords"][:]
```

Networks you [train on your own slides](training.md) work as encoders too.

### Pathology encoders

| Encoder | Describes | A tile becomes | Weights |
| --- | --- | --- | --- |
| [UNI2-h](https://huggingface.co/MahmoodLab/UNI2-h) (`uni2-h`) | Tiles of 256 pixels, 128 µm across at 0.5 µm per pixel | 1,536 numbers | 2.7 GB |
| [CONCH v1.5](https://huggingface.co/MahmoodLab/conchv1_5) (`conch-v1.5`) | Tiles of 512 pixels, 256 µm across at 0.5 µm per pixel | 768 numbers, which slide-level models such as TITAN learn from | 1.2 GB |

Both are from the Mahmood Lab, who publish the weights under their own terms
(CC BY-NC-ND 4.0). Patina contains no weights and passes none on:

- **They are for non-commercial, academic research.** The terms also cover models
  trained on what these encoders put out.
- **Everyone who uses them needs their own approval**, others in your organisation
  too. Ask on the model's page, with a Hugging Face account whose primary e-mail
  is your institution's. Before you put one on a shared server, make sure that everyone
  who can start runs there has been approved.
- **To download one**, set `HF_TOKEN` to an access token of your account and run
  `patina-server models download uni2-h`, or start the app from a terminal that has
  `HF_TOKEN` and use **Analyze > Download models…**. The file is checked before it is used. You can also
  download it in your browser and set `PATINA_MODELS_URL` to its folder, with the
  file named `uni2-h.bin` or `conch-v1.5.bin`.

They need a GPU for whole slides: on four processor cores, a tile took about 2 s
with UNI2-h and 5 s with CONCH v1.5. Given the same tiles, Patina's numbers
are PyTorch's to within 0.00005, on a processor. For CONCH v1.5 that is PyTorch
with the loader in common use, which stores the places of patches more
coarsely than the published file; with the file's own places the numbers of
12 tiles differed by up to 1.5% (one minus the cosine).

How a slide is read matters more than that. Patina averages the pixels when it
makes a tile smaller; other tools do it in their own way. On a public slide read at 1 µm per
pixel, numbers from another reader differed by 0.1 to 3% (8 tiles). So use one
tool for all the slides of a study.

`cargo run --release -p patina-server --example embed_slide` does the same for one
file, without a server.

## Several compute targets

With more than one place to run jobs (a hospital cluster and a cloud
project, say), list them in `server.toml`. Each says what storage it
reaches, which [data classes](#where-data-may-go) it
may touch, and in what order to use them:

```toml
[jobs]
workers = ["svc-slurm", "svc-gcp"]

[[jobs.compute]]
name     = "hospital-a100"
launcher = "slurm"                          # for people; not checked
accounts = ["svc-slurm"]                    # who may serve it (empty: any worker)
reaches  = ["pathology-share", "versity"]   # storage locations (empty: any)
allows   = ["identified", "deidentified"]   # data classes (left out: public only)
rank     = 1                                # lower goes first
overflow_after = 600                        # seconds before lower ranks may help

[[jobs.compute]]
name     = "gcp-l4"
launcher = "cloud-run"
accounts = ["svc-gcp"]
reaches  = ["gs-research"]
allows   = ["deidentified"]
rank     = 2
```

Then:

- each worker says which target it serves: `worker --target hospital-a100`.
  A worker that names none, or one it may not serve, gets no jobs;
- a worker is handed a job only if its target reaches the job's location
  and allows what the slides are tagged;
- while a better ranked target that may run the job has a live worker, the
  others leave the job to it, until the job has waited that target's
  `overflow_after` (left out: never). "Cluster first, cloud when the queue
  is long" is a rank and an `overflow_after`;
- a job on a location that no target may run is refused when it is started
  (`jobs = "worker"`), or runs on the server (`jobs = "auto"`), with the
  reason.

`GET /api/v1/workers` shows which target each worker serves.

## Where data may go

Every slide has a **data tag**: a class, and whether the data is *sensitive*.
The classes, the strictest first, are `identified`, `limited`, `deidentified`
and `public`. Sensitive data is any that needs a place that says it takes it,
whatever its class.

- **A storage location has a tag** for all its slides: `data_class` and
  `sensitive = true` in its `[[storage]]` table. Without a class it counts as
  `identified`, as do files on the server itself. Slides streamed from public
  addresses are `public`.
- **A slide can have one of its own**, set with
  `PUT /api/v1/projects/{p}/data-tags`. The stricter of the two holds, so a
  slide's own tag can't open up what its location closes.
- **A compute target takes what it lists** in `allows`: classes, and
  `"sensitive"` for sensitive data of those classes. With no list it takes
  public data only.
- **With no targets listed at all**, a worker may have what its location is
  tagged for. A slide tagged more strictly than its location waits until you
  list a target that allows it.
- **Machines the server starts on Cloud Run** get public slides only.

The tag is checked when work is started, when a worker claims it, and when the
batch job begins. If a slide's tag gets stricter meanwhile, jobs that may no
longer have it are stopped.

```sh
curl -X PUT -H "Authorization: Bearer $PATINA_TOKEN" -H "Content-Type: application/json" \
  -d '{"slides": ["SLIDE"], "class": "identified", "sensitive": true}' \
  https://patina.example.org/api/v1/projects/PROJECT/data-tags
```

Whoever may organise a project can make a tag stricter. Loosening one takes an
administrator and a `reason`, is kept in the audit log, and is refused to agents.

These rules cover work on other machines. Who may look at a slide in Patina is
decided by its project, as before. Copies that people make of a public dataset,
exports and DICOM uploads are not checked against the tag; they are in the audit
and access logs.

### The movement log

`GET /api/v1/movements` lists, newest first, each time slide data went to another
machine or was refused: administrators see all, and a project's managers see
theirs with `?project=`. `?slide=` narrows it to one slide.

| `what` | When |
|---|---|
| `hand_out` | A worker was given a job |
| `copy`, `copied` | A worker was allowed to copy a slide nearer, and it is there (with its size and SHA-256) |
| `deleted` | A worker removed copies to make room |
| `refused` | Any of these was not allowed |

Each entry has the slides, from where, to where, their tag, the job, the run, who
asked, and the rule that allowed or refused it. If the entry can't be written, the
data does not go.

## Reading slides from nearby

A worker whose slides are on an object store can read them from closer by. In its
own storage file:

```toml
[[storage]]
name        = "archive"
kind        = "s3"
# endpoint, bucket, keys...
copies      = ["/mnt/mirror/archive"]   # folders with the same files, nearest first
keep_in     = "/scratch/patina"         # slides may be copied here
keep_gb     = 500                       # at most this much (100 when left out)
keep_allows = ["deidentified"]          # data it takes (left out: public only)
```

- **A slide found in `copies` or `keep_in` is read from there**, if its size is
  still that of the one in the store. A copy in `keep_in` is also given up when
  the store says the file changed.
- **Before a run's cell detection, measuring or embedding**, which read most of a slide, it is
  copied into `keep_in` whole. Work that reads little streams it instead.
- **The slides used longest ago make room**, but none used in the last 24 hours. When
  there is no room, or anything goes wrong, the slide is read from the store.
- **Only one-file formats are copied:** SVS, TIFF, NDPI, SCN, BIF and QPTIFF.
- The folder is made readable by the worker's account only. One that is already
  there keeps its permissions.

## A machine for each run, on Cloud Run

A launcher needs a worker that is always there. A server that itself runs on
Google Cloud can do without: it starts a
[Cloud Run job](https://docs.cloud.google.com/run/docs/create-jobs) for each
cell detection, and nothing runs, or costs anything, in between.

```toml
[jobs]
token_file = "/secrets/jobs/value"     # 32 characters or more, on the first line

[jobs.cloud_run]
job = "projects/PROJECT/locations/REGION/jobs/NAME"
```

- **The job** runs `patina-server worker exec`, with `PATINA_SERVER`,
  `PATINA_WORKER_NAME=detect`, `PATINA_MODELS`, and `PATINA_TOKEN` set to the
  secret in `token_file` (from Secret Manager). The server adds `PATINA_JOB`.
  Give it no retries, and a timeout that you are willing to pay for.
- **The server** starts it as its own service account, which needs
  `run.jobs.runWithOverrides` on the job (in the role Cloud Run Developer).
- **That secret** opens only the calls about a job that such a machine has. It
  can't claim others or read a project.
- **Which runs.** Detection on slides at public addresses, or made up. Slides
  in storage locations go to their workers as always.
- **Only the models of the server itself are offered**, so both need the same
  models folder.
- **When a machine never reports**, the run fails after four minutes; when one
  stops halfway, after a minute. It is not tried again by itself.

### A whole slide, shared by several

With `[limits.detection.whole_slide]`, people can also find the cells of a
whole slide. One machine would take hours, so several share it:

- **Where to look.** The server looks at an overview of the slide and leaves out
  glass and dark background (the detector's `skip_empty`). `POST
  .../analysis/estimate` says how much tissue there is, and how many machines
  and minutes it takes, without starting anything.
- **How many.** One for every 600 tiles (`tiles_per_machine` in
  `[jobs.cloud_run]`), 40 at most. A tile is 0.009 mm² on H&E and 0.037 mm² on
  fluorescence. It is one Cloud Run execution with as many
  tasks, and each machine takes the part with its number
  (`CLOUD_RUN_TASK_INDEX`). A machine may take twice as long as its tiles should,
  and 20 minutes at least, whatever the job's
  own timeout is, and the project's CPU quota has to allow four for each.
- **Joining.** The machines leave their parts with the server, among its large
  pieces. The one that is done last puts them together, and finds what one
  machine would have: a cell on a seam is counted once.
- **What is kept.** Less of each cell (`compact`): the nucleus, with fewer
  points, its shape, and the mean of each channel. About 200 bytes, or 100 MB
  for half a million cells. They replace every cell the slide had. A slide with
  more than 1.2 million cells is refused in the end, because the server could
  not send them.
- **When a machine stops** or fails, the run fails, and nothing changes on the
  slide. One that has not reported for a minute counts as stopped, and the
  others are told to stop too, because each costs until it ends.
- **Changing them.** Google Cloud takes 32 MB in a request, so sets of more
  than about 150,000 cells can be looked at, measured and taken off on such a
  site, but not given classes there.

Set [`[limits.detection]`](server.md#a-server-open-to-the-public) with it, so
that the bill has a limit. `scripts/gcp-accounts.mjs` sets all of this up, and
says what it costs.

## Not yet

- Cloud launchers for queued jobs (Cloud Run jobs and Cloud Batch first, then AWS Batch,
  Azure, Kubernetes and GA4GH TES). Each needs a real account to test
  beyond recorded API answers.
- A CUDA build of the server image.
- Short-lived tokens minted per job.
- Choosing the worker that already has a copy of the slide: targets go by `rank`.
- Copying from a slow shared folder to a node's own disk; `keep_in` is for
  object stores.
- Ranking by queue depth or cost, beyond `rank` and `overflow_after`.
