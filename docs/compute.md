# Compute: Slurm, clouds and other backends

A Patina server can run cell detection itself, or leave it for a **worker**
next to the data (see [storage.md](storage.md#jobs-next-to-the-data)). This page
is about the second case: how a worker hands jobs to a batch system, how to
add a new one (a site's own cluster setup, Cloud Run, Cloud Batch, AWS
Batch, Azure, Kubernetes, GA4GH TES), and how to say which compute may run
which data when there is more than one.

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
| `POST /api/v1/worker/jobs/{id}/fail` `{name, error}` | It failed (or stopped: `error` = `"cancelled"`). |

A claim that is not renewed runs out and the job goes back in the queue;
after three tries it fails. The full schemas are in the API reference.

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
   backend.

They run against child processes always, and against Slurm with
`PATINA_TEST_SLURM=1` (after `scripts/slurm-test-cluster.sh`). A new
launcher adds a case: `conformance(&site, "MyBackend", &|l| ...)`. For a
site's own cluster, run the same test there with that site's `sbatch`
options.

## Several compute targets

With more than one place to run jobs (a hospital cluster and a cloud
project, say), list them in `server.toml`. Each says what storage it
reaches, which data classes (from the storage location's `data_class`) it
may touch, and in what order to use them:

```toml
[jobs]
workers = ["svc-slurm", "svc-gcp"]

[[jobs.compute]]
name     = "hospital-a100"
launcher = "slurm"                          # for people; not checked
accounts = ["svc-slurm"]                    # who may serve it (empty: any worker)
reaches  = ["pathology-share", "versity"]   # storage locations (empty: any)
allows   = ["identified", "deidentified"]   # data classes (left out: any)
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
  and allows the location's data class (a location with no data class only
  goes to targets that leave `allows` out);
- while a better ranked target that may run the job has a live worker, the
  others leave the job to it, until the job has waited that target's
  `overflow_after` (left out: never). "Cluster first, cloud when the queue
  is long" is a rank and an `overflow_after`;
- a job on a location that no target may run is refused when it is started
  (`jobs = "worker"`), or runs on the server (`jobs = "auto"`), with the
  reason. Data is never moved to make a job fit.

Allowed data classes are `identified`, `limited`, `deidentified` and
`public`. `GET /api/v1/workers` shows which target each worker serves.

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
- **How many.** One for every 600 tiles of 0.037 mm² (`tiles_per_machine` in
  `[jobs.cloud_run]`), 40 at most. It is one Cloud Run execution with as many
  tasks, and each machine takes the part with its number
  (`CLOUD_RUN_TASK_INDEX`). A machine may take 20 minutes, whatever the job's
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
  slide.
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
- Ranking by queue depth or cost, beyond `rank` and `overflow_after`.
