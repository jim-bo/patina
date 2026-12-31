# Registration benchmark v2.1 scorecard — dev (80 IDC pairs)

Blind subprocess harness (no landmark CSV passed to binaries, anonymized filenames), unified `status` enum, canonical **16 µm physical-grid** Jacobian distortion (inside tissue mask, excluding tear zones), patient-clustered 95% bootstrap CIs, and strict rigid vs. non-rigid separation.

## 1. Sanity controls (Part A)

- **Identity (unregistered) baseline (40 pairs):** median TRE **2794.0 µm**, median p90 TRE **4026.9 µm**.
- **Oracle (ground truth) check (40 pairs):** max p90 TRE **0.0000 µm** (confirms offline scorer is exact).

## 2. Part A: accuracy & biological usability tiers

| Tool / stage | Pairs | Failed/OOM | Cond. median TRE (µm, 95% CI) | Imputed median TRE (µm) | Cond. p90 TRE (µm, 95% CI) | ≤5 µm (med/p90) | ≤20 µm (med/p90) | ≤50 µm (med/p90) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Patina similarity | 40 | 0 (0.0%) | 2.9 [1.9, 5.0] | 2.9 | 7.0 [4.3, 13.2] | 26/17 | 33/30 | 39/31 |
| Patina non-rigid | 40 | 0 (0.0%) | 1.3 [0.4, 1.5] | 1.3 | 3.2 [2.5, 4.2] | 38/28 | 40/37 | 40/39 |
| VALIS default rigid | 40 | 1 (2.5%) | 28.2 [21.1, 38.2] | 29.3 | 38.8 [27.7, 46.4] | 0/0 | 11/7 | 32/27 |
| VALIS default non-rigid | 40 | 1 (2.5%) | 1.0 [0.7, 1.4] | 1.0 | 2.2 [1.7, 3.1] | 38/36 | 38/38 | 38/38 |

## 3. Part A: honest error calibration & selective prediction

Patina states a one-sided 95% upper bound on median error (70th of 120 patches) when `verified`; VALIS states a weighted-median matched-feature distance (`D`) without a verification gate (`not_verified`). Both are scored strictly within their own stage (never mixing rigid and non-rigid).

| Tool / stage | Verified (%) | Stated present | Stated ≥ true (of stated) | Stated ≥ true (of all) | Signed bias `stated-true` (µm) | Bounded sharpness `log2((s+1)/(t+1))` | Risk@50% cov (med µm) | Risk@90% cov (med µm) | Risk@100% cov (med µm) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Patina similarity | 39/40 (98%) | 39/40 | 38/39 | 38/40 | 1.5 | 0.29 | 0.2 | 2.7 | 2.9 |
| Patina non-rigid | 12/40 (30%) | 12/40 | 12/12 | 12/40 | 2.4 | 1.74 | 0.2 | 1.2 | 1.3 |
| VALIS default rigid | 0/40 (0%) | 39/40 | 11/39 | 11/40 | -4.5 | -0.33 | 21.0 | 26.2 | 29.3 |
| VALIS default non-rigid | 0/40 (0%) | 39/40 | 38/39 | 38/40 | 28.0 | 3.65 | 0.7 | 0.9 | 1.0 |

## 4. Part A: canonical 16 µm physical-grid tissue distortion

| Tool (non-rigid) | Pairs | Warp kept | Fold % (med / max) | Area p95 % (med / max) | Shear p95 (med / max) | Inverse consistency (µm, med) | Worse than rigid (>5%) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Patina non-rigid | 40 | 28/40 | 0.000 / 0.000 | 1.8 / 33.4 | 0.023 / 0.346 | 0.00 | 0/40 |
| VALIS default non-rigid | 40 | 39/40 | 0.000 / 0.009 | 1.4 / 15.6 | 0.020 / 0.163 | 0.00 | 0/39 |

## 5. Part B: refusal safety (must refuse)

| Tool / stage | Pairs | False verified | 95% CI (1-sided upper / 2-sided) | Refused | Not verified | Returned transform | Error / OOM / Timeout | Fold % max (16 µm) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Patina similarity | 40 | 0 | ≤7.2% / [0.0%, 8.8%] | 40 | 0 | 0 | 0 / 0 / 0 | - |
| Patina non-rigid | 40 | 0 | ≤7.2% / [0.0%, 8.8%] | 40 | 0 | 0 | 0 / 0 / 0 | - |
| VALIS default rigid | 40 | n/a (no gate) | n/a | 0 | 34 | 34 | 4 / 2 / 0 | 0.00 |
| VALIS default non-rigid | 40 | n/a (no gate) | n/a | 0 | 34 | 34 | 4 / 2 / 0 | 11.51 |

### Part B breakdown by subtype (non-rigid stage)

| Subtype | Pairs | Tool | False verified | Refused | Returned transform | Error / OOM / Timeout | Max fold % (16 µm) | Max RSS (MB) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| same organ, two people | 12 | Patina non-rigid | 0 | 12 | 0 | 0 / 0 / 0 | - | 2023 |
| same organ, two people | 12 | VALIS default non-rigid | n/a | 0 | 8 | 3 / 1 / 0 | 10.12 | 15341 |
| mirrored | 8 | Patina non-rigid | 0 | 8 | 0 | 0 / 0 / 0 | - | 2433 |
| mirrored | 8 | VALIS default non-rigid | n/a | 0 | 8 | 0 / 0 / 0 | 8.76 | 6489 |
| round cores | 8 | Patina non-rigid | 0 | 8 | 0 | 0 / 0 / 0 | - | 82 |
| round cores | 8 | VALIS default non-rigid | n/a | 0 | 8 | 0 / 0 / 0 | 2.99 | 5864 |
| one donor, two samples | 8 | Patina non-rigid | 0 | 8 | 0 | 0 / 0 / 0 | - | 2090 |
| one donor, two samples | 8 | VALIS default non-rigid | n/a | 0 | 6 | 1 / 1 / 0 | 11.51 | 15420 |
| H&E and multiplex, two people | 4 | Patina non-rigid | 0 | 4 | 0 | 0 / 0 / 0 | - | 753 |
| H&E and multiplex, two people | 4 | VALIS default non-rigid | n/a | 0 | 4 | 0 / 0 / 0 | 8.88 | 5430 |

## 6. Compute & reliability (serialized single-pair subprocesses)

| Tool / stage | Pairs | Wall time med / p95 (s) | Peak RSS med / max (MB) | Internal err | OOM | Timeout |
| --- | --- | --- | --- | --- | --- | --- |
| Patina similarity | 80 | 18.2 / 39.1 | 1206 / 2866 | 0 | 0 | 0 |
| Patina non-rigid | 80 | 32.2 / 83.3 | 1275 / 3005 | 0 | 0 | 0 |
| VALIS default rigid | 80 | 120.3 / 264.6 | 2581 / 15420 | 5 | 2 | 0 |
| VALIS default non-rigid | 80 | 120.3 / 264.6 | 2581 / 15420 | 5 | 2 | 0 |

## 7. Notes on VALIS `register_micro` (upstream `valis-wsi 1.2.0` bug)

Diagnostic testing of `valis-wsi 1.2.0` `Valis.register_micro(max_non_rigid_registration_dim_px=4096)` uncovered an upstream bug in `valis/registration.py:4058`: inside `prep_images_for_large_non_rigid_registration(updating_non_rigid=True)`, the post-normalization warp loop passes the stale loop variable `dxdy` from the previous `for slide_obj` loop rather than `slide_obj.bk_dxdy`. Depending on loop order this either cancels the non-rigid warp back to exact rigid (`A01`: 1.12 → 41.81 µm) or doubles the warp (`A03`: 0.84 → 40.18 µm, p95 area change 2.15% → 4.38%, 4,373 MB RSS, 265 s). Single-pass `Valis(..., max_non_rigid_registration_dim_px=4096)` avoids this bug (`A03`: 0.25 µm, 0.0% fold, 3,921 MB RSS, 216 s) and is supported via `run_v2.py valis-highres`.
