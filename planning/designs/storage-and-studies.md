# Institutional storage and compute

**First part built, the rest open.** Designed 2026-12-19.
How it works today: [storage](../../docs/storage.md) and
[compute](../../docs/compute.md).
Work: [#181](https://github.com/jim-bo/patina/pull/181),
[#186](https://github.com/jim-bo/patina/pull/186),
[#201](https://github.com/jim-bo/patina/pull/201),
[#208](https://github.com/jim-bo/patina/pull/208).
The compute half continues in [One compute layer](compute.md).

## Why

Research data sits in shared folders, object stores and clouds, under rules
about who may use it for what. The server knew paths and public addresses only,
and ran jobs inside itself.

## Decided

- **Three things the server governs:** where images live (storage locations),
  who may use them for what (studies), and where a job may run (compute).
- **On an institution's own hardware first**, with shared folders,
  S3-compatible stores and Slurm. Clouds reuse the same parts.
- **Credentials stay with the site that reads the data**, never in a project.
- **Training code reads images from storage directly.** The server supplies the
  list and never stands in between.
- **Training sets are frozen releases**, split by patient, so that a model can
  name exactly what it was trained on.

## Changed since

The first rule was that data never moves to make a job fit. The
[compute layer](compute.md) replaced it: a closer copy is allowed where the
data's tags allow it, and every copy is logged.

## Open, not agreed

The original design put eight questions to the owner, and none has been answered. Those
not covered below: whether following a person's view needs consent, where approvals are
kept, and which comes first, a store of embeddings or data for vision-language models.

- **Studies as the governed unit**, after the Five Safes: approved people with an
  end date, a recorded purpose, allowed places, and a release step for what
  leaves.
- Training data for vision-language models.
- Approved outside pipelines as jobs.
- Google and Azure storage locations, and storage access under each person's own
  identity instead of one key for each location.
- [Slurm jobs that belong to the person who asked](../shared-clusters.md) is now
  a goal of its own.
