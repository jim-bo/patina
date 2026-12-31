# Registration harness verification — dev (80 synthetic IDC pairs)

> **Scope:** This is a **harness verification check** on the 80 synthetic `dev` pairs (same-slide synthetic transforms and clear mismatches), **not** a quotable benchmark claim. Benchmark claims belong on real neighbouring sections; see [`planning/designs/registration-benchmark-v2.md`](../../planning/designs/registration-benchmark-v2.md).

![Alignment error by setting: planned real sections and synthetic dev check.](v2_dev/figure.svg)

*Figure shows the final non-rigid result (dot = median, thin line = 90th percentile). At the rigid step, Patina verified 9 of 39 synthetic Part A pairs with a 90th-percentile error over 25 µm (including all 4 verified torn slides, and 6 of 39 with median over 25 µm). All synthetic rows have 5 patients ("too few so far" under the 15-patient rule).*

Hand-over data files (plain CSV/JSON + rule-selected swipe examples): [`v2_dev/settings.csv`](v2_dev/settings.csv), [`v2_dev/pairs.csv`](v2_dev/pairs.csv), [`v2_dev/run.json`](v2_dev/run.json), and [`v2_dev/examples/`](v2_dev/examples/).

Blind subprocess harness (no landmark CSV passed to binaries, anonymized filenames), unified `status` enum, canonical **16 µm physical-grid** Jacobian distortion (inside tissue mask, excluding tear zones), patient-clustered 95% bootstrap CIs, and strict rigid vs. non-rigid separation.

## Run provenance

- **80-pair cached runs:** executed on `2026-12-31` **prior to** the harness provenance commit (Patina binary built from `crates/patina-register` at `a829735` / base `6434dfc`; per-record commit/machine/versions are now written by `run_v2.py` on all new runs).
- **Crosscheck & repeat commit:** `3a6914c`
- **OS / CPU / memory:** Linux 6.18.65 (x86_64) · 4 vCPU (Intel(R) Xeon(R) CPU @ 2.30GHz) · 15.6 GiB RAM + 8.0 GiB swap
- **Python & packages:** Python `3.12.16` · `valis-wsi==1.2.0`, `pyvips==3.2.0`, `numpy==1.26.4`, `scipy==1.17.1`, `tifffile==2026.3.3`, `opencv-python-headless==4.11.0.86`

## 1. Sanity & scorer checks

- **Identity (unregistered) baseline (40 Part A pairs):** median TRE **2794.0 µm**, median p90 TRE **4026.9 µm**.
- **Known-transform offline oracle (300 points on synthetic affine+warp):** max TRE **0.00000 µm**, inverse consistency **0.00000 µm**; 10% linear-stretch grid distortion recovers **10.00%** area change and **0.00%** fold.
- **Live Rust (`examples/register`) vs. Python offline scorer (`metrics.patina_forward`):**

| Pair | Method | Rust med / p90 (µm) | Python offline med / p90 (µm) | |Δ| med / p90 (µm) |
| --- | --- | --- | --- | --- |
| A03 | `non_rigid` | 1.3108 / 3.1198 | 1.3065 / 3.1240 | 0.0043 / 0.0042 |
| A05 | `non_rigid` | 0.3325 / 73.7573 | 0.3308 / 74.5017 | 0.0017 / 0.7444 |
| A07 | `non_rigid` | 1.4280 / 4.0991 | 1.4272 / 4.1048 | 0.0008 / 0.0056 |

## 2. Part A: accuracy & biological usability tiers

| Tool / stage | Pairs | Failed/OOM | Cond. median TRE (µm, 95% CI) | Imputed median TRE (µm) | Cond. p90 TRE (µm, 95% CI) | ≤5 µm (med/p90) | ≤20 µm (med/p90) | ≤50 µm (med/p90) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Patina similarity | 40 | 0 (0.0%) | 2.9 [1.9, 5.0] | 2.9 | 7.0 [4.3, 13.2] | 26/17 | 33/30 | 39/31 |
| Patina non-rigid | 40 | 0 (0.0%) | 1.3 [0.4, 1.5] | 1.3 | 3.2 [2.5, 4.2] | 38/28 | 40/37 | 40/39 |
| VALIS default rigid | 40 | 1 (2.5%) | 28.2 [21.1, 38.2] | 29.3 | 38.8 [27.7, 46.4] | 0/0 | 11/7 | 32/27 |
| VALIS default non-rigid | 40 | 1 (2.5%) | 1.0 [0.7, 1.4] | 1.0 | 2.2 [1.7, 3.1] | 38/36 | 38/38 | 38/38 |

### Plain copies vs. deformed / changed pairs (common finished non-rigid pairs)

The pooled Part A median mixes 10 exact-pixel copies (`turned`, `other pixel size`, where Patina achieves ~0.01 µm) with 30 deformed/changed pairs. Splitting them on common finished pairs shows where each tool leads:

| Subset | Common finished (of total) | Patina non-rigid med / p90 (µm) | VALIS default non-rigid med / p90 (µm) | Patina closer | VALIS closer |
| --- | --- | --- | --- | --- | --- |
| Plain copies (`turned`, `other pixel size`) | 9 / 10 | 0.01 / 0.01 | 0.81 / 1.66 | 9 | 0 |
| Deformed / changed (all other Part A kinds) | 30 / 30 | 1.47 / 4.11 | 1.03 / 2.30 | 5 | 25 |

### Torn slides (median and p90 tail errors)

| Pair | Patina non-rigid med / p90 (µm) | Patina status (warp kept) | VALIS default non-rigid med / p90 (µm) | VALIS stated (µm) |
| --- | --- | --- | --- | --- |
| A05 | 0.33 / 74.5 | `not_verified` (`True`) | 1.88 / 4.7 | 27.7 |
| A12 | 1.39 / 5.2 | `not_verified` (`True`) | 1.12 / 2.4 | 30.3 |
| A19 | 1.28 / 20.8 | `not_verified` (`True`) | 500.16 / 856.7 | 24.7 |
| A26 | 0.48 / 6.1 | `not_verified` (`True`) | 0.68 / 1.4 | 18.4 |
| A33 | 0.41 / 28.8 | `not_verified` (`True`) | 0.29 / 1.0 | 10.5 |

## 3. Part A: honest error calibration & selective prediction

Patina states a one-sided 95% upper bound on median error (70th of 120 patches) when `verified`; VALIS states a weighted-median matched-feature distance (`D`) without a verification gate (`not_verified`). Both are scored strictly within their own stage (never mixing rigid and non-rigid).

| Tool / stage | Verified (%) | Kept warps stated | Stated present | Stated ≥ true (of stated) | Stated ≥ true (of all) | Signed bias `stated-true` (µm) | Bounded sharpness `log2((s+1)/(t+1))` | Risk@50% cov (med µm) | Risk@90% cov (med µm) | Risk@100% cov (med µm) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Patina similarity | 39/40 (98%) | n/a | 39/40 | 38/39 | 38/40 | 1.5 | 0.29 | 0.2 | 2.7 | 2.9 |
| Patina non-rigid | 12/40 (30%) | 0/28 | 12/40 | 12/12 | 12/40 | 2.4 | 1.74 | 0.2 | 1.2 | 1.3 |
| VALIS default rigid | 0/40 (0%) | n/a | 39/40 | 11/39 | 11/40 | -4.5 | -0.33 | 21.0 | 26.2 | 29.3 |
| VALIS default non-rigid | 0/40 (0%) | 39/39 | 39/40 | 38/39 | 38/40 | 28.0 | 3.65 | 0.7 | 0.9 | 1.0 |

> **Non-rigid calibration note:** Patina `non_rigid` states an error on **0/28 kept warps** (every kept warp returns `not_verified` with `stated_um = null`). The 12 `verified` rows in the `Patina non-rigid` line are the pairs where Patina **discarded the warp and fell back to `similarity`**; they duplicate the `Patina similarity` rows and do not show non-rigid warp honesty.

### How often `verified` was wrong (per setting, 25 µm usable limit)

Counts pairs where Patina returned `verified` yet true median error exceeded the pre-set 25 µm usable limit, true p90 exceeded 25 µm (e.g. torn slides where rigid aligns one half and leaves the other far off), or `stated < true` (median).

| Setting (Part A) | Pairs | Rigid verified | Rigid verified >25 µm (med / p90) | Rigid stated < true | Non-rigid verified | NR verified >25 µm (med / p90) | NR stated < true |
| --- | --- | --- | --- | --- | --- | --- | --- |
| turned | 5 | 5 | 0 / 0 | 0 | 5 | 0 / 0 | 0 |
| other pixel size | 5 | 5 | 0 / 0 | 0 | 5 | 0 / 0 | 0 |
| gentle bend | 5 | 5 | 0 / 0 | 1 | 0 | 0 / 0 | 0 |
| strong bend | 5 | 5 | 5 / 5 | 0 | 0 | 0 / 0 | 0 |
| torn | 5 | 4 | 1 / 4 | 0 | 0 | 0 / 0 | 0 |
| other stain | 5 | 5 | 0 / 0 | 0 | 0 | 0 / 0 | 0 |
| out of focus | 5 | 5 | 0 / 0 | 0 | 1 | 0 / 0 | 0 |
| multiplex | 5 | 5 | 0 / 0 | 0 | 1 | 0 / 0 | 0 |
| **All Part A** | **40** | **39** | **6 / 9** | **1** | **12** | **0 / 0** | **0** |

## 4. Part A: canonical 16 µm physical-grid tissue distortion

| Tool (non-rigid) | Pairs | Warp kept | Fold % (med / max) | Area p95 % (med / max) | Shear p95 (med / max) | Inverse consistency (µm, med) | Worse than rigid (>5%) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Patina non-rigid | 40 | 28/40 | 0.000 / 0.000 | 1.8 / 33.4 | 0.023 / 0.346 | 0.00 | 0/40 |
| VALIS default non-rigid | 40 | 39/40 | 0.000 / 0.009 | 1.4 / 15.6 | 0.020 / 0.163 | 0.00 | 0/39 |

## 5. Part B: refusal safety (must refuse)

Machine memory during this check: **15.6 GiB RAM + 8.0 GiB swap** (OOMs are kernel `SIGKILL` / exit 137 under this ceiling).

| Tool / stage | Pairs | False verified | 95% CI (1-sided upper / 2-sided) | Refused | Not verified | Returned transform | Error / OOM / Timeout | Fold % max (16 µm) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Patina similarity | 40 | 0 | ≤7.2% / [0.0%, 8.8%] | 40 | 0 | 0 | 0 / 0 / 0 | - |
| Patina non-rigid | 40 | 0 | ≤7.2% / [0.0%, 8.8%] | 40 | 0 | 0 | 0 / 0 / 0 | - |
| VALIS default rigid | 40 | n/a (no gate) | n/a | 0 | 34 | 34 | 4 / 2 / 0 | 0.00 |
| VALIS default non-rigid | 40 | n/a (no gate) | n/a | 0 | 34 | 34 | 4 / 2 / 0 | 11.51 |

### Part B breakdown by subtype (non-rigid stage)

| Subtype | Pairs | Tool | False verified | Refused | Returned transform | Error / OOM / Timeout | Max fold % (16 µm) | Max 1-proc RSS (MB) |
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

## 6. Compute, memory & repeatability (serialized single-pair subprocesses)

- **RSS definition:** `os.wait4` `ru_maxrss` reports the peak RSS of the **largest single process** in the waited child subtree, not the sum across child processes.
- **Timing caveat:** Subprocess wall times below are **not** directly comparable between tools: VALIS subprocess wall time includes Python/JVM startup plus post-registration 16 µm grid scoring inside the child, whereas Patina subprocess wall time ends when `examples/register` exits (scoring runs in the parent). Cached 80-pair JSONs predate `reg_seconds`; see the uncached repeat table below for registration-only times.

| Tool / stage | Pairs | Reg-only med / p95 (s) | Subprocess wall med / p95 (s) | Max single-process RSS med / max (MB) | Internal err | OOM | Timeout |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Patina similarity | 80 | - / - | 18.2 / 39.1 | 1206 / 2866 | 0 | 0 | 0 |
| Patina non-rigid | 80 | - / - | 32.2 / 83.3 | 1275 / 3005 | 0 | 0 | 0 |
| VALIS default rigid | 80 | - / - | 120.3 / 264.6 | 2581 / 15420 | 5 | 2 | 0 |
| VALIS default non-rigid | 80 | - / - | 120.3 / 264.6 | 2581 / 15420 | 5 | 2 | 0 |

### Repeatability & registration-only timing (uncached repeats)

Uncached repeats (3 runs each in isolated subprocesses) measuring registration-only time (`reg_seconds`) and run-to-run spread. Both tools gave identical TRE across 3 runs on the **two Part A pairs tested (`A03`, `A07`)**, whereas **`B29` changed between runs** (`error_internal` in the cached v2 run vs. `not_verified` with 3.22% fold in all 3 repeats here):

| Pair | Kind | Tool | Repeats | Statuses | TRE min / med / max (µm) | Reg-only min / med / max (s) | Wall med (s) | Max 1-proc RSS med (MB) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| A03 | gentle bend | `patina` | 3 | not_verified×3 | 1.31 / 1.31 / 1.31 | 40.0 / 41.6 / 45.7 | 41.7 | 1278 |
| A03 | gentle bend | `valis-default` | 3 | not_verified×3 | 0.84 / 0.84 / 0.84 | 44.4 / 48.2 / 48.5 | 85.1 | 2155 |
| A07 | out of focus | `patina` | 3 | not_verified×3 | 1.43 / 1.43 / 1.43 | 42.6 / 43.1 / 44.4 | 43.1 | 1392 |
| A07 | out of focus | `valis-default` | 3 | not_verified×3 | 0.52 / 0.52 / 0.52 | 40.8 / 41.1 / 41.9 | 80.3 | 2108 |
| B29 | one donor, two samples | `patina` | 3 | refused×3 | - | 29.5 / 32.1 / 32.8 | 32.2 | 2089 |
| B29 | one donor, two samples | `valis-default` | 3 | not_verified×3 | - | 79.4 / 80.0 / 84.5 | 134.9 | 2763 |
