# Configurable workflows

**Built, with parts left.** Designed 2026-12-16.
How it works today: [Workflows](../../docs/workflows.md).
Work: from [#81](https://github.com/jim-bo/patina/pull/81) to
[#96](https://github.com/jim-bo/patina/pull/96), and later templates.

## Why

PHI review had almost every part a general workflow needs, but only for PHI.
Pipeline engines such as Nextflow, CWL and Galaxy run automated steps well and
treat a person as a pause button. Commercial pathology platforms review well,
with pipelines only the vendor can define. Patina takes steps and data from the
first group, and tasks, sheets and sign-off from the second.

## Decided

- **A workflow is a versioned template of steps**, in a small TOML file. A run
  stays on the version it started with.
- **Four kinds of step:** automatic (a command that already exists), human (a
  sheet to answer), gate (a rule that routes the case) and review (a sampled
  second check).
- **A new ability arrives as a command first**, and is then a step for free.
- **Progress is worked out from what the steps wrote**, not stored apart. Work
  done in the viewer, by script or by an agent therefore counts.
- **A step goes stale when its input changes**, for example when a region is
  redrawn, and has to run again.
- **Steps run on a slide, a case or a batch.** Thresholds and spectral
  libraries are set once for a batch.
- **Agents may start runs, run automatic steps and answer what a template opens
  to them. They never sign off.**
- **Research first.** What an audit would need is recorded from the start, so
  that a stricter mode can follow.
- **Untested templates stay hidden** until someone switches experimental
  workflows on.

## Left

- Unmixing raw spectral images ([#285](https://github.com/jim-bo/patina/issues/285)),
  which needs a test image and its spectral library.
- Registering the cycles of a cyclic multiplex experiment to each other.
- Editing a template in a form, and steps that run an outside container.
