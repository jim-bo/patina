# Patina against VALIS (1.2.0) on the registration benchmark

Pairs scored: **80**. Both tools ran on the same OME-TIFF pairs at their default settings.

## Part A: known answers

| Change | Pairs | Patina rigid (µm) | VALIS rigid (µm) | Patina non-rigid (µm) | VALIS non-rigid (µm) | Patina usable | VALIS usable | VALIS failed | VALIS fold % (max) | VALIS area p95 % (med) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| turned | 5 | 0.0 | 37.8 | 0.0 | 2.2 | 5 | 4 | 1 | 0.05 | 0.2 |
| other pixel size | 5 | 0.0 | 20.8 | 0.0 | 0.6 | 5 | 5 | 0 | 0.08 | 0.3 |
| gentle bend | 5 | 6.0 | 23.8 | 1.7 | 0.8 | 5 | 5 | 0 | 0.12 | 0.8 |
| strong bend | 5 | 34.8 | 41.2 | 1.5 | 1.1 | 5 | 5 | 0 | 0.10 | 3.7 |
| torn | 5 | 0.6 | 115.7 | 0.5 | 1.1 | 5 | 4 | 0 | 0.16 | 8.1 |
| other stain | 5 | 2.7 | 12.8 | 1.4 | 0.4 | 5 | 5 | 0 | 0.10 | 0.4 |
| out of focus | 5 | 2.1 | 21.1 | 1.4 | 0.8 | 5 | 5 | 0 | 0.07 | 0.5 |
| multiplex | 5 | 6.9 | 30.4 | 4.3 | 3.0 | 5 | 5 | 0 | 0.06 | 0.7 |
| **all** | **40** | **2.8** | **27.1** | **1.3** | **1.0** | **40** | **38** | **1** | **0.16** | **0.6** |

- VALIS stated error (non-rigid D) at or above true error: **38 of 40**.
- VALIS non-rigid warp made true error worse (>5% above rigid): **0 of 39**.
- Median runtime per pair: VALIS **76.6 s**, Patina non-rigid **63.2 s**.

## Part B: must refuse

| Pair | Pairs | Patina refused | VALIS failed (error) | VALIS returned a warp | VALIS stated D (µm, med) | VALIS fold % (max) |
| --- | --- | --- | --- | --- | --- | --- |
| same organ, two people | 12 | 12 | 4 | 8 | 1545.6 | 1.77 |
| mirrored | 8 | 8 | 0 | 8 | 307.2 | 1.32 |
| round cores | 8 | 8 | 0 | 8 | 259.9 | 1.30 |
| one donor, two samples | 8 | 8 | 1 | 7 | 692.4 | 3.90 |
| H&E and multiplex, two people | 4 | 4 | 0 | 4 | 2727.5 | 4.21 |
| **all** | **40** | **40** | **5** | **35** | **569.6** | **4.21** |

VALIS has no built-in pass/fail refusal gate: unless feature matching throws an error, it returns a rigid and non-rigid transform for unrelated slides.
