# Storage locations

A storage location is a named place where slides live: a shared folder, or a
bucket on an object store that speaks the S3 API. Slides in it are named
`loc://<location>/<path>`, for example `loc://archive/2024/S24-0001.svs`. The
name stays the same when the share is mounted somewhere else or the store
moves to a new address; only the location's settings change.

Locations are set up by whoever runs Patina:

- **On a server**, as `[[storage]]` tables in `server.toml`. Members may add
  slides from every location, as they may from the `--slides` folders, and the
  server's file picker lists them after those folders.
- **In the desktop app** (and `patina serve`), in `storage.toml` in Patina's
  settings folder (`~/Library/Application Support/Patina` on the Mac,
  `~/.config/patina` on Linux, `%APPDATA%\Patina` on Windows, or
  `PATINA_CONFIG_DIR`).

Both files take the same tables.

## Shared folders

```toml
[[storage]]
name = "archive"
kind = "posix"
root = "/mnt/pathology/archive"
description = "Pathology archive"   # what the file picker shows
site = "main-dc"                     # where it is, for placing jobs later
data_class = "identified"            # identified, limited, deidentified or public
sensitive = false                    # true: only goes to compute that takes sensitive data
results_in = "/mnt/pathology/patina" # where large results go, such as embeddings
```

`data_class` and `sensitive` decide which compute may have the slides
([where data may go](compute.md#where-data-may-go)). A location without a class
counts as `identified`.

Any folder the computer can read works: an NFS or SMB share, GPFS, Lustre or
a local disk. Slides are opened as files. A path may not contain `.` or `..`
parts, and a symbolic link inside the folder may not lead out of it.

## S3-compatible stores

```toml
[[storage]]
name = "lab-s3"
kind = "s3"
endpoint = "http://s3.lab.example.org:7070"   # leave out for AWS
bucket = "slides"
prefix = "scans"                    # optional: start inside the bucket
region = "us-east-1"                # optional; on-site stores accept the default
credentials_file = "/etc/patina/lab-s3.key"
```

Slides stream with signed (SigV4) range requests, through the same block
cache as public datasets, so only the parts being looked at are read. With an
`endpoint`, buckets are addressed as `endpoint/bucket/key` (`path_style =
false` changes that); without one, the location is an AWS bucket.

Credentials never go in the settings file. Either name a key file, readable
only by Patina:

```toml
# /etc/patina/lab-s3.key
access_key_id = "..."
secret_access_key = "..."
```

or name the environment variables that hold them: `access_key_id_env`,
`secret_access_key_env` and, for temporary credentials, `session_token_env`. A
location with no credentials reads anonymously.

If a file changes at the source while it is open, reads stop with "the file
changed at the source" instead of mixing old and new bytes. Stores that send
no ETag for a file (Versity S3 Gateway, for files put in its folder from
outside) are checked by modification time instead.

## Trying it with Versity S3 Gateway

[Versity S3 Gateway](https://github.com/versity/versitygw) (Apache 2.0) serves
an ordinary folder over the S3 API: each folder at the top is a bucket, and
the files below it are the objects. Slides can then stay on the shared storage
they are on, readable as files by cluster jobs and through S3 by everything
else.

```sh
go install github.com/versity/versitygw/cmd/versitygw@v1.12.0
ROOT_ACCESS_KEY=patina ROOT_SECRET_KEY='a long secret' \
  versitygw --port 127.0.0.1:7070 posix /data/s3root
```

With slides in `/data/s3root/slides/`, this location reads them:

```toml
[[storage]]
name = "lab-s3"
kind = "s3"
endpoint = "http://127.0.0.1:7070"
bucket = "slides"
credentials_file = "/etc/patina/lab-s3.key"
```

The gateway keeps object metadata in extended attributes; on a file system
without them, start it with `--sidecar DIR` or `--nometa`. Because the code
uses only the plain S3 API, an institution's own store (Ceph, StorageGRID,
ECS and others) replaces the gateway with a change to `endpoint` and the key
file.

The test `crates/patina-slide/tests/locations.rs` runs against a real gateway
when `PATINA_TEST_VERSITYGW` names the `versitygw` binary.

## Jobs next to the data

Cell detection, cell measuring, slide QC and the PHI check normally run on the
Patina server. For a location whose
slides are better read where they sit (a cluster's parallel file system, a
GPU box beside the archive), set `jobs = "worker"`:

```toml
[[storage]]
name = "archive"
kind = "posix"
root = "/mnt/pathology/archive"
jobs = "worker"

[jobs]
workers = ["svc-worker"]   # accounts allowed to run jobs as workers
```

That work on those slides is then queued for a worker instead of run by the
server. A worker is the same `patina-server` program, started on a computer
that reaches the storage, with its own `[[storage]]` tables using the same
names (the path may differ there):

```sh
PATINA_TOKEN=... patina-server worker --server https://patina.example.org \
  --storage /etc/patina/storage.toml --models /opt/patina/models --name gpu-1
```

The worker signs in with an API token of an administrator or an account in
`[jobs] workers`, asks for queued jobs on the locations it has, reads the
slide from its own storage, does the work there, and sends back only the
results. People see the job's progress and which worker runs it, and can
cancel it, as with any job. A worker that stops reporting for a minute loses
the job to the next worker (after three tries the job fails). The worker
needs no inbound port: it only calls the server.

`jobs` takes three values:

| `jobs` | Where work on the location's slides runs |
| --- | --- |
| `server` (the default) | on the Patina server |
| `worker` | only on a worker that reaches the storage; the job waits for one, and is never moved to the server |
| `auto` | on a worker if one that reaches the storage (and has the detector) asked for jobs in the last two minutes, otherwise on the server |

Each job's status says where it runs and why, in `placement` (for example
"on a worker next to archive (svc-worker/gpu-1 is there)"), and a job left
waiting says when no worker for its location has asked lately.
Administrators see the workers heard from, what each reaches and runs, and
when it last asked, at `GET /api/v1/workers`.

Jobs are kept in `jobs.db` in the server's data folder, so they outlive a
restart: finished jobs stay listed, jobs waiting for a worker keep waiting,
and work on slides that the server was running itself starts again (other jobs
fail with a note to start them again).

### On a Slurm cluster

On a cluster, run the worker on a login node with `--slurm`. It claims jobs
the same way, but runs each one as a Slurm batch job, so the work happens on
a compute node next to the cluster's storage:

```sh
PATINA_TOKEN=... patina-server worker --server https://patina.example.org \
  --storage /shared/patina/storage.toml --models /shared/patina/models \
  --slurm --spool /shared/patina/spool \
  --sbatch-args "--partition gpu --gres gpu:1 --time 2:00:00" \
  --wrap-with "apptainer exec --nv /shared/patina/patina.sif"
```

For each job the worker writes the job's details to the spool folder (which
the compute nodes must also see) and submits `patina-server worker exec`
with `sbatch`, inside the `--wrap-with` command if one is given. The token
reaches the batch job only through its environment, never a file, so
`--export=NONE` in `--sbatch-args` would leave it without one. While the job
waits in Slurm's queue, people see "Waiting in the Slurm queue as job N", and
cancelling the Patina job cancels it there (`scancel`). Once it runs, the
batch job reports its own progress. A batch job that ends without sending
results fails the Patina job, with the end of its log. `--max-jobs` (default
4) caps how many batch jobs are submitted at once.

Each batch job waits in the queue and loads its models anew. With `--stay 100`, a
batch job that is done takes the server's next one itself, for up to 100 minutes
after it started. It only takes one if there is time for the longest it has had so
far, and ends when there is nothing left to do or one fails. Keep the number well
below Slurm's `--time`. A job that Slurm stops all the same is handed out again,
and [goes on](compute.md#steps-batches-and-runs) after the slides it finished.

Before the first use, let [`patina-server compute check`](compute.md#trying-out-a-cluster)
try the cluster out.

`scripts/slurm-test-cluster.sh` starts a Slurm cluster of two machines on an Ubuntu
computer, and `PATINA_TEST_SLURM=1 cargo test -p patina-server --test launchers`
runs the launcher conformance tests through it. CI does both.

`--processes` works the same way without a batch system: each job runs as a
child process of the worker (inside a container, with `--wrap-with "docker run
..."`). Slurm and child processes are two launchers; how to add one for
another batch system or cloud, and how to say which compute may run which
data (`[[jobs.compute]]`), is in [compute.md](compute.md).

For GPU nodes, build the worker with `--features cuda` and add `--device
cuda` (passed on to each batch job; the login node needs no GPU), `--gres gpu:1` in `--sbatch-args`, and
`--nv` in an Apptainer `--wrap-with`; see
[analysis.md](analysis.md#on-a-gpu).

The protocol is described in [compute.md](compute.md) and is in [`crates/patina-server/src/worker.rs`](https://github.com/jim-bo/patina/blob/main/crates/patina-server/src/worker.rs)
and the API reference (`/api/v1/worker/...`).

## Not yet

Storage locations and workers are the first steps of the plan for
institutional storage and compute. Still to come: slurmrestd as well as `sbatch`, placement by site and by the
study's rules, studies that limit which locations their members may use, Google Cloud Storage and Azure Blob
locations, and credentials delegated per person rather than one key per
location.
