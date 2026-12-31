# Registration benchmark v2: real neighbouring sections

**Proposal (revised).** Written 2026-12-31. Builds on the v1 synthetic
benchmark ([92 pairs](../../e2e/registration-benchmark/README.md)), the
[registration reasoning](registration.md), and the
[method evidence rules](method-evidence.md).

The benchmark's job is to show **how Patina's alignment method behaves in each
clinical and lab setting** — where it works, where it does not, and when a
reader can trust the error Patina states — not to run a contest against VALIS.
The 88 old IDC slides stay strictly in `dev` as a synthetic harness check and
are never counted as evidence on real tissue.

## The main figure

One row per setting, with real sections at the top and synthetic `dev` kinds
clearly set apart underneath. Every Patina pair is a dot on the log-µm error
axis, marked by whether Patina stated an error and whether that error held;
refused and crashed pairs sit in the right-hand strip so nothing is dropped.
Human inter-annotator error is drawn **per row** where known (1.1 µm on
consecutive sections; 0.57 µm on same-section restained). VALIS appears only
as a light reference mark in each row (no win counts, no "times slower").

![Registration benchmark figure sketch: one row per setting, with planned real-section rows and synthetic dev results clearly separated.](../../e2e/registration-benchmark/results/v2_dev/figure.svg)

**Caption:** *Per-pair median target registration error (TRE, µm, log scale)
grouped by setting. Solid teal dots are pairs Patina marked `verified` where
its stated error held (`stated ≥ true`); red rings are `verified` pairs where
the stated error missed or exceeded the pre-set 25 µm usable limit; open blue
circles are `not_verified` pairs (kept warps without a stated error). Light
grey triangles show VALIS 1.2.0 default as a reference mark. Refused and
crashed pairs are counted at the right of each row. Where it works: plain
copies, smooth bends, stain shift, and blur all stay below 5 µm median. Where
it doesn't: torn slides can still leave 10% of the tissue 20–75 µm off (and
the rigid step verifies torn slides while one half is far off), and kept
non-rigid warps state no error (`0/28`). What to do then: check torn or
unverified warps by eye before transferring cell-level annotations; real
neighbouring sections remain untested until the HyReCo pilot runs.*

## Datasets and what each can show

Accepting any dataset's terms, signing in, and starting large downloads are
decided one dataset at a time by the project owner. No slide images are
committed to git; only manifests, scripts, small CC-licensed swipe examples,
and plain data tables (`settings.csv`, `pairs.csv`, `run.json`) are tracked.

1. **First run (pilot with local landmarks): HyReCo**
   ([Lotz et al. 2023](https://pmc.ncbi.nlm.nih.gov/articles/PMC10704256/),
   [IEEE DataPort](https://ieee-dataport.org/open-access/hyreco-hybrid-re-stained-and-consecutive-histological-serial-sections)).
   - **Two settings from the start (both shown as rows):**
     - **Consecutive sections across stains (Subset A):** 9 cases of human
       tongue with small oral tumours (Radboud UMC, 4 µm sections, 0.24 µm/px;
       Lotz et al. 2023 §3.1) giving **27 consecutive H&E ↔ IHC pairs** (CD8,
       CD45RO, Ki-67). Human inter-annotator floor: **1.1 µm** (drawn on this
       row).
     - **Same section restained (Subset A + B):** **9 H&E ↔ PHH3 pairs** in
       Subset A (690 landmarks across the 5 stains) plus **54 H&E ↔ PHH3
       pairs** in Subset B (2,357 landmark pairs = 4,714 points). Human
       inter-annotator floor: **0.57 µm** (drawn on this row). *(Note: §3.1
       enumerates 27 + 9 + 54 = 90 pairs and 5,404 landmarks; the paper's
       abstract prints "86 slide pairs, 5404 landmarks".)*
   - **Access friction:** requires IEEE DataPort sign-in; the three archives
     are 233, 274, and 233 GB (Subset A alone is one archive); the page title
     states CC BY-SA 4.0 while its licence field lists CC BY 4.0 (Lotz et al.
     2023 states CC BY-SA 4.0).
   - **What it cannot show:** Only **9 patients** of one oral tissue in the
     consecutive setting — below the 15-patient threshold per organ, so it
     shows as an early score rather than a multi-patient claim about one
     clinical cancer.
2. **Multi-patient single-cancer follow-up: ACROBAT validation**
   ([Weitz et al. 2023](https://pmc.ncbi.nlm.nih.gov/articles/PMC10449765/)
   dataset; [Weitz et al. 2024](https://doi.org/10.1016/j.media.2024.103257)
   challenge results, *Med. Image Anal.* 97:103257; SND study `2022-190`).
   - **What it is:** **100 breast cancer patients** (`valid.zip`, 21.8 GB;
     routine H&E ↔ ER/PGR/HER2/Ki-67 at 0.92 µm/px — clears the 15-patient
     threshold for one organ/cancer). Human inter-annotator
     distance between annotators (DBA, Weitz et al. 2024 §3 / Table 2):
     **31.1 µm** median across all landmarks (`[30.6, 31.6] µm`) and
     **67.0 µm** median 90th-percentile DBA across WSIs (`[62.2, …] µm`).
   - **Evaluator check (settled):** Only IHC source landmarks are released
     publicly; target H&E landmarks are scored via
     `acrobat.grand-challenge.org`. Inspecting the public evaluator
     ([`rantalainenGroup/ACROBAT/evaluation.py`](https://github.com/rantalainenGroup/ACROBAT/blob/main/evaluation.py#L97-L98))
     confirms `metrics.json` returns **per-case 90th percentiles** (`p90-0` ..
     `p90-99`) along with aggregate `medianp90s`, `meanp90s`, and
     `meanofmeans`, **not** per-case medians. ACROBAT can therefore populate a
     100-patient breast cancer row on **p90** (not median TRE) if validation
     submissions remain open.
3. **Optional multi-tissue local check: ANHIR public training set** (192
   consecutive pairs after excluding 38 mammary-gland pairs with mismatched
   pixel sizes; CC BY-NC-SA, sign-in required; 8 mixed tissues, macro-averaged
   per tissue).

## Tools, settings, and harness rules

Both tools run on one machine with provenance stored in every per-pair record
(Patina commit, run date, OS, CPU, RAM/swap, exact library versions):

- **Patina (current `main`):** shipped `similarity` and `non_rigid` defaults.
- **VALIS (`valis-wsi 1.2.0`, reference):** shipped default `reg.register()`
  plus single-pass `max_non_rigid_registration_dim_px=4096` (and
  `register_micro()` once upstream fixes the stale `dxdy` loop variable at
  `valis/registration.py:4058`).
- **Same step vs. same step:** rigid with rigid; non-rigid with non-rigid.
- **Clean offline scoring & fair timing:** score saved transforms offline
  outside the alignment binary (`examples/register.rs:66` reads `landmarks.csv`
  only after `register()` finishes; offline scoring is cleaner). Record
  **registration-only seconds** (`reg_seconds`) separately from subprocess wall
  time and **max single-process RSS** (`os.wait4` `ru_maxrss`), and repeat a
  small subset (3×) to measure run-to-run variance.
- **Distortion:** Jacobian folding (`det J <= 0`), p95 area change
  (`|det J - 1|`), and p95 shear on a canonical **16 µm physical grid** inside
  the fixed tissue mask via $T_{\text{rigid}}(T_{\text{nr}}^{-1}(q))$.
- **Hand-over bundle:** each benchmark run emits plain files (`settings.csv`
  with pre-set usable limit, tuning disclosure, and untested gap rows;
  `pairs.csv` with `organ`, `cancer`, `label_source`, `verified` /
  `not_verified` / `refused` / `crashed`, landmark counts, and
  verified-beyond-usable counts; `run.json`; and rule-selected median +
  worst-tenth swipe crops in `examples/`).

## What counts as a failure

- **Crash, OOM, timeout, or refusal on a valid matching pair:** counted at the
  right of its row and imputed as worst-case in pooled ranks, never dropped.
- **Unusable alignment:** median TRE above the setting's pre-set usable limit
  (25 µm on synthetic `dev`; to be fixed per real setting before running), or a
  non-rigid warp that worsens rigid TRE by > 5% or folds > 1% of tissue on the
  16 µm grid.
- **Unwarned misses & stated-error calibration:** Patina's stated error is a
  95% statistical upper bound, so occasional pairs will fall outside it —
  report how often `stated ≥ true` held against the 95% target rather than
  treating one miss as a failure. Count **verified beyond the usable limit**
  (and any **verified** result on a non-matching pair) separately as the
  primary safety numbers.

## Later

Deferred until the real neighbouring-section pilot above is agreed and scored:

- Fresh untouched IDC refusal suite (400 unique-patient pairs across 4
  subtypes) and chirality/flip checks.
- Synthetic stress suites: ROI-to-WSI partial overlap, multi-fragment slides
  with per-fragment scoring, tissue folds, and lab artifacts.
- Cross-modality spatial omics (same-section Xenium H&E from STHELAR;
  excluding HEST-1k because it aligns with VALIS) and distant serial-section
  gray-zone refusals (CRC1 / 3D-CODA).
- Native scanner/DICOM pyramid conformance, GPU baselines (`DeeperHistReg`),
  multi-cycle mIF drift, 3D stack reconstruction, and browser/WASM runs.
