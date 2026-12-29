# Institutional compute: where it stands (paused 2026-12-22)

A handover note for whoever picks up the compute work next. The design is
in [One compute layer](https://github.com/jim-bo/patina/blob/main/planning/designs/compute.md),
and the wider plan is in [Institutional storage and compute](https://github.com/jim-bo/patina/blob/main/planning/designs/storage-and-studies.md).
The implementer's guide is [docs/compute.md](../compute.md).

## Built

| Step | What | PR |
|---|---|---|
| I1, I2 | Storage locations (`loc://`, posix and S3 with SigV4), tested against Versity S3 Gateway | 181 |
| I3 | Durable jobs (`jobs.db`), the worker claim/lease protocol, `patina-server worker` | 186 |
| I4 | Slurm through `sbatch` (`worker --slurm`), test cluster in CI | 186 |
| I5 | Placement: `jobs = "server" \| "worker" \| "auto"`, `GET /api/v1/workers` | 201 |
| GPU | `--device cpu\|cuda[:N]\|metal`, `cuda`/`metal` features. Tried on an NVIDIA L4 and a Mac with an M4 Pro: StarDist, Cellpose-SAM, KongNet and embedding agree with the processor, but on the Mac finding cells is slower than on its processor ([each test](../where-methods-run.md#the-tests)). Training runs, stops and goes on, on the L4 only | 208 |
| C1 | `Launcher` trait and `drive()`; Slurm is one launcher; `worker --processes` is a second; conformance tests in `tests/launchers.rs` | 222 |
| C2 | `worker exec --job ID` with only environment variables, and `GET /api/v1/worker/jobs/{id}` | 222 |
| C3 | `[[jobs.compute]]` targets (`reaches`, `allows` data classes, `accounts`, `rank`, `overflow_after`) and `worker --target` | 222 |
| Steps and runs | Measuring, slide QC and the PHI check on workers as well as detection; one step over many slides in batches, which skip finished slides (`crates/patina-server/src/steps.rs`) | 536 |
| Data tags | Data classes on locations and slides decide which compute may have them; movement log (`governance.rs`) | 536 |
| Nearer copies | Workers read slides from a mirror, or copy them to scratch first (`patina-slide/src/near.rs`) | 536 |
| Embedding | Whole slides described by DINOv2 small, in HDF5 files next to the slides (`patina-analysis/src/embed.rs`) | 536 |
| Pathology encoders | UNI2-h and CONCH v1.5 for the same step, from the files their authors publish (`patina-analysis/src/timm.rs`). Checked against PyTorch on a processor, not on a GPU | |
| Training | Frozen sets of tiles, a stream of them that resumes at any step, a small trainer, and the trained model as an encoder in Patina (`patina-analysis/src/training.rs`, `training/`) | 536 |
| Clusters | Training on several machines through Slurm (`training/train.sbatch`), batch jobs that do many jobs (`worker --stay`), `patina-server compute check`. Tried on a test cluster only, without GPUs | 550 |
| OpenMidnight | The published recipe for a pathology foundation model, on Patina's tiles, with saving and stopping (`training/train_openmidnight.py`, `training-set --every-level`); encoders with registers and gated layers. The full-size network ran for 200 steps on one rented GPU; no whole run is planned | 575 |
| Fluorescence | Training sets of chosen fluorescence channels, and embedding of fluorescence slides with an encoder trained on them (`patina-analysis/src/fluorescence.rs`). Tried with a tiny network on processors only | |

The plan for what comes next is the
[compute layer design](https://github.com/jim-bo/patina/blob/main/planning/designs/compute.md): GPUs,
data governance, whole-slide embedding and training.

## Decisions so far

- A site builds the layer for its own GPU cluster itself, against
  docs/compute.md and the conformance tests. This project can't reach such a
  cluster to test it.
- GCP is the first cloud: the only one with personal credentials today.
- Access to it is meant to be a service account key saved as the environment
  variable `GCP_SA_KEY_B64`, in base64, in the project's cloud environment settings
  (never pasted into chat, never in a file in the repo). A session started
  after the key is saved can use it.
- Nothing that costs money runs without the owner's OK. Only public slides go
  to the cloud.

## Paused

The owner paused all Cloud Run and Google Cloud work on 2026-12-22, including
writing the launcher against recorded API answers. As of then the service
account had not been created.

## Left to do

- C4 GCP launchers: Cloud Run jobs first, then Cloud Batch. (A server on Google
  Cloud can already start a Cloud Run job for each cell detection on a public
  slide, without a worker: see [compute.md](../compute.md#a-machine-for-each-run-on-cloud-run).)
- C5 Kubernetes, C6 AWS Batch, C7 Azure, C8 GA4GH TES.
- C9 short-lived per-job tokens.
- A CUDA build of the server image.
- slurmrestd, and study rules in placement (both wait on answers: which
  cluster, and where study approvals live).

What needs a live GCP test, and why a mock is not enough:

| Part | Needs |
|---|---|
| Cloud Run job starts the image and claims its job | Cloud Run and Artifact Registry APIs, and a Patina server the job can reach over HTTPS |
| GPU job on Cloud Run (L4) | Cloud Run GPU quota in one region |
| Cloud Batch, including Spot preemption | Batch and Compute Engine APIs, and GPU quota |
| Token only in the environment | Secret Manager and service accounts |
| Private `gs://` reads | One bucket with a public slide copied in |

## Setting up the service account

The steps suggested on 2026-12-22 (below) grant **project-wide** admin on
Cloud Run, Secret Manager, Artifact Registry and Cloud Storage. That is
broader than needed. Prefer one of these instead:

- **A separate, empty project** just for these tests, with a budget alert.
  Project-wide roles are then harmless, because there is nothing else in it.
- **Or tighter roles in a project you already have.** The owner creates the secret,
  the bucket and the Artifact Registry repository first, and the test
  account gets only:
  - `roles/run.developer` and `roles/batch.jobsEditor` on the project;
  - `roles/iam.serviceAccountUser` on one runtime service account only, not
    on the project;
  - `roles/secretmanager.secretAccessor` on the one secret;
  - `roles/storage.objectAdmin` on the one bucket;
  - `roles/artifactregistry.reader` on the one repository;
  - `roles/logging.viewer`.

The broad version, for reference:

```sh
P=your-project-id
SA=patina-tests@$P.iam.gserviceaccount.com
gcloud config set project $P
gcloud services enable run.googleapis.com batch.googleapis.com secretmanager.googleapis.com artifactregistry.googleapis.com compute.googleapis.com logging.googleapis.com
gcloud iam service-accounts create patina-tests
for r in run.admin batch.jobsEditor iam.serviceAccountUser secretmanager.admin artifactregistry.admin storage.admin logging.viewer; do
  gcloud projects add-iam-policy-binding $P --member=serviceAccount:$SA --role=roles/$r
done
gcloud iam service-accounts keys create patina-tests-key.json --iam-account=$SA
```

Then:

1. Save the key file in base64 (`base64 < patina-tests-key.json`) as
   `GCP_SA_KEY_B64` in the cloud environment's settings.
2. Delete the file.
3. Set a budget alert of about $20.

The cloud container already reaches `*.googleapis.com`, and gcloud is
installed in it.
