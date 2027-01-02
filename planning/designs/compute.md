# One compute layer

**Built for one machine and Slurm; clouds partly.** Designed 2026-12-22
(one interface) and 2026-12-24 (one layer for all work).
How it works today: [compute](../../docs/compute.md),
[training](../../docs/training.md) and the
[build notes](../../docs/reference/compute-status.md).
Work: [#222](https://github.com/jim-bo/patina/pull/222),
[#536](https://github.com/jim-bo/patina/pull/536),
[#545](https://github.com/jim-bo/patina/pull/545),
[#550](https://github.com/jim-bo/patina/pull/550),
[#575](https://github.com/jim-bo/patina/pull/575).

## Why

Only cell detection could leave the server, and each new place to run would have
needed its own code. Embedding slides and training networks need the same
things: slides near by, GPUs, and a way to go on after a stop.

## Decided

- **Two layers.** A fixed protocol between a worker and the server (claim,
  report, send results), and small launchers that start a job on one kind of
  system. A new system is a new launcher and nothing else.
- **A launcher is right when it passes the shared tests**, so a site can write
  its own.
- **A step describes any kind of work:** its program, inputs, outputs, needs and
  how it reads. A run is steps over many slides, and skips what is finished.
- **The nearest copy first.** Patina makes a closer one when that is allowed and
  quicker overall.
- **Tags decide where data may go**, before speed or cost. Places without a tag
  take public data only, and untagged data counts as identified. Every copy is
  logged.
- **Secrets never sit in a settings file.** They reach a job through its
  environment.
- **Scheduling stays with Slurm and Google, and training with PyTorch.** Python
  is used for training only.
- **Patina runs published recipes** and does not invent a training method. A full
  repeat of the OpenMidnight recipe is not planned. The original plan records the order
  "OpenMidnight, then AdvDINO" as decided on 2026-12-24, with a step "recipe 1 is
  reproduced": which of the two holds is the owner's to say.

SkyPilot, Nextflow, PanDA with Rucio, and HTCondor each solve a part of this.
Patina borrows their ideas and keeps a thin planner of its own.

## Learned

- **Work sent to one NVIDIA card from several threads at once gave wrong numbers
  without an error** ([#544](https://github.com/jim-bo/patina/issues/544)). One
  thread at a time uses the card now.
- **Reading is limited by the processor, not the network.** On four cores,
  random tiles came at about 400 a second from a local disk and 353 from a
  public bucket with 64 readers.

## Open

- Launchers for Google Batch, AWS, Azure, Kubernetes and GA4GH TES. One Cloud
  Run job for each run of cell detection exists.
- Other batch systems (PBS, LSF, SGE, HTCondor), through commands in a settings
  file.
- Short-lived tokens for each job, and ranking places by queue or cost.
- More published training recipes. Each needs a go-ahead.
