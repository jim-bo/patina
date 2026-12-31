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
warps by eye; all synthetic rows have 5 patients ("too few so far"), ACROBAT
validation (`valid.zip`) is the first real run now approved, and HyReCo waits.*

## Reporting rules (organ, cancer, and sample size)

1. **Per-pair metadata:** record `organ` (plain words), `cancer` (exact source
   type, `"normal"`, or blank if unknown), `label_source`, `stain_fixed`,
   `stain_moving`, and `patient_id` for every pair in `pairs.csv`.
2. **15 patients before a score:** require **≥ 15 distinct patients** of one
   organ and cancer, in one setting and one dataset (never add patients across
   datasets). Below 15 — or where the source does not name patients — mark the
   row **"too few so far"** with its patient count (matching the nuclei
   benchmark).
3. **95% range beside every share:** show a patient-level 95% confidence range
   beside every usable, refused, and wrong-without-warning share (15 of 15
   usable still fits a true rate down to ~78%).
4. **Compare only within one dataset:** never compare organs or cancers across
   different datasets, because different people placed the landmarks.

## Planned datasets, coverage, and gaps

Accepting terms, signing in, and downloading archives are the owner's decision.
No slide images go into git (only manifests, scripts, plain CSV/JSON tables,
and rule-selected CC-licensed swipe crops).

| Setting | Organ & cancer | Dataset & licence | Patients | Status / usable limit |
| --- | --- | --- | --- | --- |
| Routine H&E ↔ IHC (p90) | Breast — primary breast cancer | **ACROBAT valid** ([SND 2022-190-1](https://researchdata.se/en/catalogue/dataset/2022-190-1), **CC BY 4.0** open access, 21.8 GB) | **100** | **First run.** Usable limit **100 µm p90** (above 67.0 µm human p90 floor): good for region-level tumour/margin/ROI transfer, not single-cell matching. |
| Consecutive H&E ↔ IHC | Oral tongue — small oral tumour | **HyReCo Subset A** ([PMC10704256](https://pmc.ncbi.nlm.nih.gov/articles/PMC10704256/), CC BY-SA 4.0 / field CC BY 4.0, 233 GB, IEEE sign-in) | **9** | **Second (early check).** "Too few so far" (9 patients, 27 pairs); human floor 1.1 µm. |
| Same section restained | Oral tongue — small oral tumour | **HyReCo Subset A + B** (9 + 54 H&E ↔ PHH3 pairs) | 9 + unreported | **Second (early check).** Subset B does not report patient count → "too few so far"; human floor 0.57 µm. |
| Consecutive H&E ↔ IHC | Colorectal, lung, prostate, kidney, normal | *Untested gap* (ANHIR has 8 mixed tissues, CC BY-NC-SA) | 0 | Shown as empty gap rows until open multi-patient sets are added. |
| Same-section H&E ↔ mIF, ROI-to-WSI, distant serial refuse | Multiple | *Untested gaps* (STHELAR, CRC1/3D-CODA — deferred) | 0 | Shown as empty gap rows. |

- **Why ACROBAT comes first:** 100 patients of one organ and cancer in 21.8 GB
  under **CC BY 4.0** open access — it clears the 15-patient bar immediately,
  whereas HyReCo's 233 GB archive yields "too few so far" (9 patients in Subset
  A; Subset B patient count unreported; note Lotz et al. 2023 §3.1 enumerates
  27 + 9 + 54 = 90 pairs and 5,404 landmarks while its abstract prints "86
  slide pairs").
- **ACROBAT evaluator & human floor (verified):** Human annotator distance in
  Weitz et al. 2024 (*Med. Image Anal.* 97:103257, §3 / Table 2) is **31.1 µm**
  median (`[30.6, 31.6] µm`) and **67.0 µm** median p90 (`[62.2, …] µm`). Only
  IHC source points (`validation_points_public_1_of_1.csv`) are downloadable;
  target H&E points are scored via `acrobat.grand-challenge.org` (site update
  July 2026 confirms validation submissions remain active). An entry uploads a
  single CSV (`point_id, he_x, he_y`); [`evaluation.py`](https://github.com/rantalainenGroup/ACROBAT/blob/main/evaluation.py#L97-L98)
  returns per-case 90th percentiles (`p90-0` .. `p90-99`) plus aggregate
  `medianp90s`, `meanp90s`, and `meanofmeans` (no per-case medians). Check SHA1
  sums on SND downloads (organisers also mirror `validation_pyramid_1_of_1.zip`
  on CSC).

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
