# Registration benchmark v2: real neighbouring sections

**Proposal (revised).** Written 2026-12-31. Builds on the v1 synthetic
benchmark ([92 pairs](../../e2e/registration-benchmark/README.md)), the
[registration reasoning](registration.md), and the
[method evidence rules](method-evidence.md).

The benchmark shows **how Patina's alignment method behaves by setting, organ,
and cancer** — where it works, where it does not, and when to trust the error
Patina states — not whether it beats VALIS. The dataset is where a score comes
from, never the heading. The 88 old IDC slides stay in `dev` as a synthetic
harness check and never count as real-tissue evidence.

## The main figure

One row per setting, organ, and cancer, with real sections at the top and
synthetic `dev` checks set apart underneath. Each Patina pair is a dot at its
median error with a thin line out to its 90th-percentile error, marked by
whether Patina stated an error and whether that held; refused and crashed pairs
sit on the right. Human inter-annotator error is drawn per row where known.
VALIS 1.2.0 appears only as a light reference mark (no win counts, no "times
slower").

![Alignment error by setting: planned real sections and synthetic dev check.](../../e2e/registration-benchmark/results/v2_dev/figure.svg)

**Caption:** *Final (non-rigid) error per pair (µm, log scale): dot = median,
thin tail line = 90th percentile. Solid teal dots are verified pairs whose
stated error held; red rings are verified pairs that missed or exceeded the
usable limit; open blue circles are unverified pairs (warp kept, no error
stated). Light grey triangles mark VALIS 1.2.0 default for reference. Right
column counts refused and crashed pairs. **Important on the rigid step:** on
these 40 synthetic pairs, Patina's rigid step verified 9 of 39 pairs whose
90th-percentile error exceeded 25 µm (including all 4 verified torn slides, and
6 of 39 with median over 25 µm), whereas the final non-rigid result had 0
verified over 25 µm (0 of 28 kept warps state an error). Where it works: plain
copies, smooth bends, stain shift, and blur stay under 5 µm median. Where it
doesn't: torn slides leave 10% of the tissue 5 to 75 µm off (over 25 µm in 2 of
5), and kept warps give no stated error. What to do: inspect torn or unverified
warps by eye; all synthetic rows have 5 patients ("too few so far"). Among real
sets, **ANHIR colon cancer** (20 tissue sets, 84 open pairs, scored locally) is
the first set with a measured error, **ACROBAT breast** (100 patients) measures
how often it aligns with no error measured (nothing uploaded to the challenge
site), and **HyReCo** waits.*

## Reporting rules (organ, cancer, and sample size)

1. **Per-pair metadata:** record `organ` (plain words), `cancer` (exact source
   type, `"normal"`, or blank if unknown), `label_source`, `stain_fixed`,
   `stain_moving`, and `patient_id` (or `tissue_set_id` when patients are not
   stated) for every pair in `pairs.csv`.
2. **15 patients (or tissue sets) before a score:** require **≥ 15 distinct
   patients** (or tissue sets, where patients are not stated — never call
   unlabelled tissue sets "patients") of one organ and cancer, in one setting
   and one dataset (never add across datasets). Below 15 — or where the source
   does not state patient/set count — mark the row **"too few so far"** with
   its count (matching the nuclei benchmark).
3. **95% range beside every share:** show a patient-level (or tissue-set-level)
   95% confidence range beside every usable, refused, and wrong-without-warning
   share (15 of 15 usable still fits a true rate down to ~78%).
4. **Compare only within one dataset:** never compare organs or cancers across
   different datasets, because different people placed the landmarks.

## Planned datasets, coverage, and gaps

Accepting terms, signing in, and downloading archives are the owner's decision.
No slide images or challenge landmark files go into git (only manifests,
scripts, plain CSV/JSON tables, and approved CC-licensed crops; ask before
putting any ANHIR slide picture in the repository).

| Setting | Organ & cancer | Dataset & licence | Units | Status / usable limit |
| --- | --- | --- | --- | --- |
| Nearby sections, IHC to IHC (no H&E in open pairs) | Colon — colon cancer | **ANHIR COAD** ([Borovec et al. 2020](https://doi.org/10.1109/TMI.2020.2986331), **CC BY-NC-SA**, 0.468 µm/px full scale / 1.872 µm/px at `scale-25pc`, 84 open IHC-to-IHC pairs; 153 hidden incl. all 66 H&E pairs excluded) | **20 tissue sets, patients not stated** | **Patina run done (frozen defaults; says nothing about H&E to IHC).** `29` verified (`11` sets, too few so far: `68.1 µm` med, `190.7 µm` p90; `stated ≥ true` on `9/29`), `46` not verified (`18` sets: `131.8 µm` med, 95% CI `98.3–171.6 µm`), `9` refused (`5` sets), `0` failed; `non_rigid` kept `0/84` warps (`104.4 µm` non-refused set med vs `1,930.1 µm` before alignment). Full tables in `e2e/registration-benchmark/results/anhir_coad_patina.md`. |
| Routine H&E ↔ IHC (operational check only) | Breast — primary breast cancer | **ACROBAT valid** ([SND 2022-190-1](https://researchdata.se/en/catalogue/dataset/2022-190-1), **CC BY 4.0** open access, 21.8 GB) | **100 patients** | **Operational run done — no error measured** (nothing uploaded to ACROBAT site; H&E landmarks private). Patina `non_rigid`: `24` verified, `51` not verified, `25` refused, `0` errors, `0.00%` fold (`similarity`: `28` verified with stated error `32–260 µm`, 14 over `80 µm` — Patina's own estimate, not measured error; `47` not verified, `25` refused). Refusals by scanner: `24/81` (95% CI `20.0%–40.8%`) on XR and `1/19` (95% CI `0.1%–26.0%`) on S360. VALIS paused at `40/100`. |
| Consecutive H&E ↔ IHC | Oral tongue — small oral tumour | **HyReCo Subset A** ([PMC10704256](https://pmc.ncbi.nlm.nih.gov/articles/PMC10704256/), CC BY-SA 4.0 / field CC BY 4.0, 233 GB, IEEE sign-in) | **9 patients** | **Later.** "Too few so far" (9 patients, 27 pairs); human floor 1.1 µm. |
| Same section restained | Oral tongue — small oral tumour | **HyReCo Subset A + B** (9 + 54 H&E ↔ PHH3 pairs) | 9 + unreported | **Later.** Subset B does not report patient count → "too few so far"; human floor 0.57 µm. |
| Consecutive H&E ↔ IHC | Lung, prostate, kidney, normal | *Untested gap* | 0 | Shown as empty gap rows until open multi-patient sets are added. |
| Same-section H&E ↔ mIF, ROI-to-WSI, distant serial refuse | Multiple | *Untested gaps* (STHELAR, CRC1/3D-CODA — deferred) | 0 | Shown as empty gap rows. |

- **ANHIR colon cancer (`COAD`) pre-run checks & rules:** before running any
  alignment once the owner supplies the files, check and report: (1) how many
  of the 20 tissue sets have ≥ 1 open pair and how many open pairs include H&E
  vs IHC-to-IHC (name the setting after what is really in it); (2) whether
  source documentation states the 20 sets are 20 patients (otherwise write
  `"20 tissue sets, patients not stated"`); and (3) draw one open pair's
  landmarks on the images at the scale used and inspect by eye. Freeze Patina's
  settings before looking at any score (never tune on these pairs), run Patina
  `similarity` and `non_rigid` on all open pairs reporting median and p90 error
  in µm at `0.468 µm/px` (scale-corrected) next to error before alignment, keep
  refused/failed/timed-out pairs in the count, aggregate & compute 95% CIs by
  tissue set, and note beside VALIS numbers that **VALIS's authors had the
  ANHIR images while developing it**.
- **ACROBAT validation (operational check only):** nothing is uploaded to
  `acrobat.grand-challenge.org`; since target H&E landmarks are held back by
  the site, ACROBAT reports how often Patina aligns, verifies, refuses, or
  warps on real clinical breast resections (plus tissue folding, runtime, and
  memory), and **never** claims measured landmark accuracy in µm. Full
  operational tables live in `e2e/registration-benchmark/results/acrobat_operational.md`.

## Harness rules & what counts as a failure

- **Tools & same-step comparisons:** Patina `main` defaults (`similarity` and
  `non_rigid`) and VALIS 1.2.0 default (plus single-pass `4096 px`; skip
  `register_micro()` until upstream fixes `valis/registration.py:4058`). Rigid
  compared with rigid, non-rigid with non-rigid.
- **Provenance, scoring, timing, distortion:** every pair record stores Patina
  commit, run date, machine, and package versions. Transforms are scored
  offline outside `examples/register` (`register.rs:66` reads landmarks only
  after `register()`; offline scoring is cleaner). Record registration-only
  seconds (`reg_seconds`), subprocess wall time, max single-process RSS
  (`os.wait4` `ru_maxrss`), 3× repeatability on a subset, and 16 µm canonical
  tissue-mask Jacobian distortion ($T_{\text{rigid}}(T_{\text{nr}}^{-1}(q))$).
- **Failures & calibration:** crashes, OOMs, timeouts, and refusals on matching
  pairs stay in the denominator (worst-case imputed). A pair is unusable above
  its pre-set limit, if non-rigid worsens rigid by > 5%, or folds > 1% of
  tissue. Patina's stated error is a 95% statistical upper bound — report how
  often `stated ≥ true` held against 95%, and count **verified over the usable
  limit** (and any **verified** mismatch) separately as the main safety figures.

## Later

Fresh 400-pair untouched IDC refusal set (unique patients), ROI-to-WSI and
multi-fragment stress tests, same-section spatial omics (STHELAR; excluding
HEST-1k because it uses VALIS), distant serial refusals, DICOM pyramid checks,
GPU baselines, and browser/WASM runs.
