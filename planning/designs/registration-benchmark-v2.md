# Registration benchmark v2: design proposal (v2.1)

**Proposal (v2.1 — revised after critical review).** Written 2026-12-30. Builds
on the v1 benchmark ([92 pairs](../../e2e/registration-benchmark/README.md)),
the [registration reasoning](registration.md), the
[VALIS 1.2.0 comparison](../../e2e/registration-benchmark/results/valis.md),
and the [method evidence rules](method-evidence.md).

## Why v2

The v1 benchmark caught false zeroes, drove rigid error down from 9.8 µm to
2.8 µm, verified selective bending, and showed that Patina refuses 40 of 40
mismatched IDC pairs where VALIS 1.2.0 returned a warp on 35 of 40 and
errored/OOMed on 5.

It cannot certify real-world accuracy or guide the next round of work, for
eight reasons:

1. **No real serial sections in Part A.** Every Part A pair compares a slide
   with a warped copy of itself, so the same nuclei exist in both images. Both
   Patina (1.3 µm) and VALIS (1.0 µm) look sub-cellular there, whereas real
   4–5 µm consecutive sections have different nuclei, shifting glands, folds,
   and knife chatter, where typical landmark errors are 5–50+ µm.
2. **No untouched held-out test set.** The same session wrote the check, the
   pairs, and the scoring; Patina's bend-gating rule was designed on 21 of the
   52 matching pairs, the check was tuned on the ORION slide in Part A2, and
   `make.py` reuses Part A `he` slides inside Part B (`mirrored`, `round cores`).
3. **Apples-to-oranges honesty reporting and unverified non-rigid warps.**
   Patina's v1 honesty score (`38 of 40` on Part A) is **`similarity` (rigid)
   only**. In `results/pairs.csv`, **100% of Patina's kept non-rigid warps**
   (28 of 40 Part A pairs; 10 of 12 Part A2 pairs) are `not_verified` with no
   `stated_um`. Comparing Patina's rigid upper-bound order statistic (70th of
   120 patches) against VALIS's non-rigid weighted-median matched-feature
   distance (`non_rigid_D`) mixes both stages and estimands.
4. **Harness and metadata leakage in v1.** `score.py` passes the ground-truth
   answer CSV path directly to Patina on Parts A/A2 (and omits it on Part B),
   filenames (`A01-fixed.ome.tif`, `B01-fixed.ome.tif`) reveal suite
   membership, and `make.py` writes exact `PhysicalSizeX/Y = um * move.scale`
   into the moving OME-TIFF header on `"other pixel size"` pairs.
5. **Synthetic cross-stain is too easy.** `other_stain()` remaps H&E optical
   density into blue/brown pixel-by-pixel, keeping every morphological edge.
   Real H&E ↔ IHC (sparse brown markers like CD8, Ki-67, ER/PR/HER2, PHH3 on
   pale hematoxylin) and H&E ↔ mIF/spatial omics are much harder.
6. **Narrow cancer and specimen coverage.** `sources.json` already covers 21
   normal GTEx organs (including normal kidney and prostate), but only 7 CPTAC
   solid tumors (2 slides each in Part A) and 100% colorectal HTAN-HMS
   multiplex. Missing: major cancer types (CNS/brain, melanoma, hematologic /
   lymph node, renal/liver/prostate cancers, sarcoma) and hard specimen types
   (needle core biopsies, multi-fragment biopsy slides, TMAs, frozen sections,
   sparse/low-cellularity or adipose tissue).
7. **Uniform synthetic scanner format and missing edge cases.** `make.py`
   flattens all slides into single-level ~2.0 µm/px brightfield or ~2.6 µm/px
   multiplex OME-TIFFs. It does not test real cross-scanner pairs, native
   0.25–0.5 µm/px pyramids, ICC color shifts, DICOM WSI edge cases, partial
   overlap / ROI-to-WSI, multi-fragment independent motion, tissue folds, lab
   artifacts (pen marks, coverslip edges, bubbles, local defocus stripes), or
   gray-zone refusals (distant serial sections 50–200 µm apart, same-tumor
   different TMA cores).
8. **Incomplete scorecard, incomparable distortion, and low refusal power.**
   0/40 false verifications only bounds the true rate to ≤ 7.2% (one-sided 95%
   Clopper-Pearson; 8.8% two-sided). We also lack patient-clustered confidence
   intervals, tail error (p90 TRE), bounded error calibration + risk–coverage
   curves, subprocess peak RSS (VALIS OOMed a 23 GB VM on `B06`/`B34`),
   survivorship-bias-free failure handling, and a unified physical grid for
   comparing Patina's and VALIS's Jacobian distortion (`valis_bench.py`
   already implements `patina_distortion()`, but compares native grids at
   different spacings and lacked saved Patina warp JSONs).

## Design principles

- **Three-way holdout governance (`dev` / `locked test` / `super hold-out`).**
  - All 88 v1 IDC slides stay strictly in **`dev`** (never counted as
    `fresh = "yes"` because they were already inspected during v1).
  - **`locked test`** is drawn from fresh, untouched patients, split by
    **patient + tissue block + institution + scanner** with zero patient
    overlap across matching and refusal suites. Every evaluation on
    `locked test` is logged in a versioned audit trail with a fixed reuse
    budget (only release candidates or pre-registered milestones, never
    iterative debugging) to limit adaptive holdout overfitting.
  - A small, separately stored **`super hold-out`** is reserved for annual /
    major-version external audits.
  - Where multi-center cohorts exist, report **per-site / internal-external
    cross-validation (IECV)** results alongside pooled numbers so hospital or
    scanner signatures cannot hide failures.
- **Pre-registration completeness.** Before running on `locked test`, commit
  the exact manifest, patient/site split keys, prior-exposure disclosure for
  both Patina and every external baseline (including whether any baseline or
  optional pretrained model saw ANHIR/ACROBAT), endpoint hierarchy,
  pass/fail thresholds, multiplicity rule (Holm across co-primary endpoints),
  and crash/outlier handling rules.
- **Blind harness isolation and control runs.**
  - Run every tool in an isolated subprocess with anonymized pair IDs
    (`pair_0042_fixed`, `pair_0042_moving`), **never** passing ground-truth
    landmark CSVs or suite labels to the alignment binary; score transforms
    offline after the tool exits.
  - Include three mandatory sanity controls on every tier: **identity
    (unregistered)** baseline, **oracle** (ground-truth transform verified to
    score ~0 µm), and **human inter-annotator error floor** on every
    human-landmark dataset.
- **Keep synthetic, restained, consecutive, and cross-modality sets apart.**
  Never average synthetic self-copy TRE with real serial-section landmark TRE,
  and never average diagonal-normalized `rTRE` with physical `µm` TRE.

## Benchmark architecture (three tiers)

### Tier 1 — Synthetic ablations & refusal stress test (exact ground truth)

Fast, exact-answer regression and stress suites. All v1 88 slides live in
`dev`; `locked test` is drawn from **newly sampled, untouched IDC patients**
with **disjoint patients** between matching (`T1-A/B/C`) and refusal (`T1-D`)
suites.

| Suite | Pairs (`dev` / `locked test`) | What it tests & key contract |
| --- | --- | --- |
| **T1-A: Single-tissue transforms** | 40 (v1) / 60 (fresh) | Turn, pixel-size scaling, gentle/strong bend, tear (with tear-zone ignore mask), stain remap, blur, multiplex — expanded to include renal, liver, prostate, CNS, and melanoma tumors. Includes a **metadata-blind** scale subset (stripped `PhysicalSizeX/Y`) and a **perturbed/anisotropic MPP** subset. |
| **T1-B: Partial overlap & ROI-to-WSI** | 12 / 24 | 15–35% FOV crop (Xenium/Visium/CODEX ROI size) aligned to full WSI; 30% missing-tissue excision. Sized as a targeted stress/regression suite (reported with cluster CIs, not over-interpreted per tiny sub-cell). |
| **T1-C: Multi-fragment & lab artifacts** | 12 / 24 | (a) 3–6 independent tissue chips with separate rigid motions — scored under a **per-fragment contract** (fragment-matching F1 + per-fragment median/p90 TRE; global-only tools scored honestly on how many fragments fail); (b) tissue folds (with fold-zone ignore masks for Jacobian checks); (c) pen marks, coverslip edges, bubbles, ink, and local out-of-focus bands. |
| **T1-D: Refusal suite (must refuse)** | 60 / 400 (stratified) | Disjoint from `T1-A/B/C` patients, **capped at ≤ 1 pair per unique patient within each subtype** so pairs are genuinely independent (no pseudo-replication from reusing 80 slides). Four separately powered subtypes (`n = 100` unique-patient pairs each in `locked test`, so `0/100` bounds each subtype to ≤ 2.95% one-sided / 3.62% two-sided 95% Clopper-Pearson, and `0/400` overall bounds pooled rate to ≤ 0.75% one-sided / 0.92% two-sided): (1) two people, same organ & same cancer; (2) unrelated TMA/round cores & same-tumor different cores; (3) two samples from one donor; (4) H&E vs unrelated multiplex. |
| **T1-E: Chirality / flip detection** | 10 / 40 | Mirrored slides (synthetic water-bath flips). Separated from `T1-D` so tools that detect and report a mirror flip (or offer flip-recovery) are scored on **chirality detection accuracy** rather than penalized as unalignable refusals; tools without flip handling must still refuse rather than emit a false `verified`. |

### Tier 2 — Public human-landmark serial-section & cross-stain datasets

The credibility anchor: real consecutive, non-consecutive, and restained
slides with human-placed landmarks. Every table displays the dataset's
**human inter-annotator error floor** next to tool scores.

| Dataset | Tissue / stain / resolution | Sectioning & size | Observer floor & known caveats | Licence & storage policy |
| --- | --- | --- | --- | --- |
| **HyReCo** *(Phase 2 pilot — first)* | Human tongue with small oral tumours (Radboud UMC); H&E, CD8, CD45RO, Ki-67, and bleached/restained PHH3; **0.24 µm/px** | 4 µm sections: Subset A = 9 consecutive sets + restained PHH3 (690 landmarks); Subset B = 54 restained H&E–PHH3 pairs (2,357 landmarks) | Inter-observer error **0.57 µm** (restained) / **1.1 µm** (consecutive). Single-center oral/tongue tissue — does not cover breast/melanoma/lymph node. Score restained and consecutive subsets **separately**. | **CC BY-SA 4.0** (open; re-hostable in Drive cache with attribution) |
| **ACROBAT** | Clinical breast cancer; routine H&E ↔ IHC (ER, PR, HER2, Ki-67); published max level **0.92 µm/px** (not native ~0.23 µm/px) | 1,153 patients: 750 train (no landmarks), **100 val** (200 WSIs), **303 test** (297 filtered pairs, 13,130 test landmarks). **Non-consecutive** same-block sections (unrecorded z-spacing). | Annotator median p90 DBA **67.0 µm** (landmark median 21.27 µm); pairs with DBA > 115 µm were dropped; slide age increases TRE (~2× at 4 yrs). Report both **median TRE** and official **p90 TRE**, stratified by slide age if available. | **SND 2022-190** (access terms required; OK in **private owner-only Drive**; do not publicly share/redistribute — commit fetch script + SHA-256 only) |
| **ANHIR** | 8 tissues (lung, breast, kidney, colon, stomach, mice + human); 18 stains (H&E, IHC, PAS, Masson's trichrome) | 49 sets: 230 public train pairs / 251 private test pairs (challenge server) | Inter-annotator distance ~0.05% diagonal. **61% of test (153/251) and 37% of train (84/230) are COAD** → always report **macro-averaged per-tissue score** alongside pooled. 47% of train are pre-public training-only subsets; **exclude/flag the 38 mammary-gland pairs** with corrupted pixel sizes. Report official **rTRE** separately from µm TRE. Note private test server limits routine CI re-runs. | **Challenge registration terms** (OK in **private owner-only Drive**; do not publicly share/redistribute — commit fetch script + SHA-256 only) |

### Tier 3 — Real cross-modality, spatial omics, scanner & gray-zone pairs

Covers Patina's actual spatial/clinical workflows that brightfield landmark
challenges miss, using only concrete, provenance-verified datasets:

| Suite | Concrete sources & licence check | What it tests & evaluation protocol |
| --- | --- | --- |
| **T3-A: Same-section H&E ↔ mIF** | **PhenoCycler** (`doi:10.5281/zenodo.15757766`, CC BY 4.0) + **ORION CRC** (non-redistributable / no stated licence — local only; note author alignment uses **ASHLAR + PALOM** translation-only floor) + additional CC-licensed CyCIF/mIF organs as available | Brightfield-to-fluorescence alignment. Never treat author/ASHLAR alignments as sub-micron ground truth: evaluate via **known-move self-consistency** plus **independent manual landmarks** placed by ≥ 2 annotators (reporting inter-annotator DBA). |
| **T3-B: Same-section H&E ↔ Spatial omics** | **STHELAR** (31 public 10x Xenium **same-section** post-Xenium H&E slides across 16 tissues, CC BY 4.0 source slides; note 4 bone/marrow/brain slides require whole-slide handling) + **Visium HD** (5 CRC patients / 8 blocks, 6.5×6.5 mm capture area — *verify licence before caching*). **Explicitly exclude HEST-1k alignments as ground truth** (CC BY-NC-SA 4.0 non-commercial, and HEST-1k aligns Xenium DAPI↔H&E using **VALIS**, which is circular!). | Landmark TRE + ROI-to-WSI crop stress test + **downstream biological concordance**: cell-type transfer F1 across modalities, **20 µm PD-1:PD-L1 / tumor-immune contact recovery F1**, and tumor–stroma interface Dice (because generic landmark medians poorly predict small-immune-cell contact errors). |
| **T3-C: Native pyramid, DICOM & same-glass rescans** | Public DICOM WSI Connectathon / IDC multi-scanner specimens (`TILED_FULL`, non-2× pyramids, JPEG/JPEG 2000, ICC profiles) + **same-glass physical rescans** (to isolate scanner/color/ICC/compression shift from serial-section biology — requires sourcing or collecting an open rescan set; flagged as external data dependency, since CHIME and Ardon 2025 are private) | Native format reading (0.25–0.5 µm/px), pyramid-level selection, ICC profile correctness, missing/anisotropic MPP handling, and real full-res peak RSS / runtime. |
| **T3-D: Real gray-zone refusals** | **CRC1 3D CyCIF/H&E stack** (106 serial sections) and **3D-CODA pancreas serial blocks** (`doi:10.5281/zenodo.15337577`) paired at **50–200 µm z-separation** (where sparse nerves/vessels decorrelate >50% within 24 µm) + real same-block different TMA cores | Distinguishing "alignable adjacent section" from "same patient/block, too distant or different core to verify". |

**Explicitly deferred (Phase 4 / separate design):** multi-cycle mIF drift
(10–20 rounds, sequential vs star-to-cycle-1), full 3D stack groupwise
reconstruction, and browser/WASM benchmarking (no WASM runner exists yet; do
not claim WASM coverage until a dedicated runner is built).

## Scorecard, endpoints & metrics

### Endpoint hierarchy & pre-registered thresholds

To avoid cherry-picking across dozens of numbers, every `locked test` run is
judged on a pre-registered hierarchy (with **Holm multiplicity adjustment**
across co-primary endpoints):

- **Co-primary endpoints:**
  1. **Refusal safety (T1-D `locked test`):** 0 false `verified` calls per
     subtype (one-sided 95% upper bound ≤ 3.0% per subtype, ≤ 0.8% pooled) and
     ≤ 5% false-refusal (`refused` / crashed) on matching Tier 1/2 pairs.
  2. **Honest error calibration (rigid & non-rigid separately):** ≥ 90%
     coverage (`stated >= true` among `verified` pairs, evaluated separately
     for rigid and non-rigid — **no mixing stages**), paired with selective
     coverage (% `verified`) and bounded sharpness.
  3. **Task-grounded accuracy (Tier 2 real serial/restained):** median and p90
     TRE (with patient-clustered 95% bootstrap CI) stratified by biological
     accuracy tier, compared via paired Wilcoxon signed-rank test against
     baselines.
- **Secondary endpoints:** tissue distortion on a canonical physical grid,
  downstream spatial concordance (T3-B), conditional calibration by cellularity
  and specimen type, runtime, peak RSS, and crash/OOM/timeout rate.
- **Exploratory endpoints:** T1-B/C/E ablations, per-organ/per-cancer slices,
  T3-C scanner/DICOM edge cases, T3-D gray-zone refusal curves.

### Standardized per-pair schema & metrics

Every tool emits one validated JSON record per pair using an unambiguous
**`status` enum** (`verified`, `not_verified`, `refused`, `error_internal`,
`oom`, `timeout` — ending the v1 collision where Patina's `failed` meant
refusal while VALIS's `failed` meant crash/OOM).

| Dimension | Metrics & exact definitions | Notes & anti-gaming rules |
| --- | --- | --- |
| **Accuracy (rigid & non-rigid separately)** | Median TRE (µm), p90 TRE (µm), max TRE (µm), and (on ANHIR) `rTRE`. **Biological usability tiers** (reported at *both* median and p90): **subcellular** (≤ 5 µm), **cell-neighborhood / 20 µm contact** (≤ 20 µm), **tissue-region** (≤ 50 µm). | **No survivorship bias:** never silently drop `error_internal` / `oom` / `timeout` pairs from aggregate medians. Always report failure rate + conditional median/p90 + worst-case imputed score (assigning `∞` / image diagonal to failed pairs for paired rank tests). Every aggregate carries a **patient/cluster-bootstrap 95% CI**. |
| **Honest error reporting & selective prediction** | Reported **separately for rigid and non-rigid**, respecting each tool's estimand: empirical coverage (`% stated >= true` for point-bound tools), **signed bias** `median(stated - true)` (µm), **bounded sharpness** `median(log2((stated + 1 µm) / (true + 1 µm)))` (prevents `÷ 0` blowup on synthetic `0.0 µm` pairs), **risk–coverage curve** (error vs `% verified`), and **conditional coverage / false-refusal rate** stratified by cellularity (`<500` vs `≥500` cells) and specimen type. | Explicitly surfaces Patina's v1 non-rigid `not_verified` rate (70% on Part A) instead of hiding it behind rigid numbers. Tracks whether selective refusal silently drops sparse/hard specimens. |
| **Refusal & chirality** | False-verify rate on `T1-D` (per subtype and pooled, with **both one-sided and two-sided** 95% Clopper-Pearson CIs, or cluster-bootstrap if any donor repeats); breakdown of `refused` vs `not_verified` vs `error_internal`/`oom`/`timeout`; chirality accuracy on `T1-E`. | A crash/OOM on a mismatch counts as a **crash**, never as a clean refusal. |
| **Tissue distortion** | Resample every tool's backward displacement field onto a **canonical 16 µm physical grid** inside the valid tissue mask, **excluding tear and fold ignore masks** on T1-A/C: `fold_pct` (`% det J <= 0`), `area_p95_pct` (`p95 |det J - 1| × 100`), `max_shear` (`p95` singular-value ratio `σ_max / σ_min - 1`), inverse-consistency error (µm, where forward & backward warps exist), and non-rigid regression rate (`% pairs where non-rigid TRE > 1.05 × rigid TRE` over **all** attempted pairs). | Ends cross-tool grid-spacing apples-to-oranges (`valis_bench.py` native pixel spacing vs Patina coarse grid) and avoids penalizing necessary discontinuities over cuts/folds. |
| **Compute & reliability** | Serialized single-pair **wall-clock seconds** (median & p95, separating cold JVM startup from per-pair steady-state where applicable), **process-tree peak RSS (MB)** (measured via cgroup / `/usr/bin/time -v` across child processes & JVM), and `error_internal` / `oom` / `timeout` rates. | Enforces identical per-pair memory cap (e.g., 16 GB cgroup) and timeout (e.g., 600 s) in a fault-isolated subprocess so OOM kills never abort a batch. |

## Baselines & fairness rules

- **Two labeled configurations per external tool** (following `method-evidence.md`):
  1. **Shipped defaults** (out-of-the-box API, e.g., VALIS `reg.register()`).
  2. **Authors' recommended / published config** (e.g., **VALIS with `micro_registration`** and published preprocessing for brightfield/ACROBAT; **SimpleITK/elastix** with a pinned, versioned parameter file from the literature rather than an unspecified recipe).
- **Separate CPU-only vs GPU hardware tiers:** Patina, VALIS, and
  SimpleITK/elastix run on the **CPU-only** tier; **DeeperHistReg** (benchmarked
  on NVIDIA A6000 and limited to OpenSlide brightfield) runs on a labeled
  **GPU** tier (with optional CPU row if supported), recording exact CPU/GPU
  model, RAM, thread count, container digest, and software versions.
- **Document structural differences honestly:** note where a tool does not
  support a modality (e.g., DeeperHistReg lacks Bio-Formats/multiplex) or where
  pairwise benchmarking omits a tool's multi-slide neighbor-filtering feature
  (VALIS stacks).
- **Evidence integration:** Summary tables feed
  [`evidence/methods/alignment.toml`](../../evidence/methods/alignment.toml)
  with strict `fresh` tags: `fresh = "no"` for all v1 IDC pairs (`dev`) and any
  dataset seen during a baseline's training/tuning; `fresh = "yes"` **only**
  for untouched `locked test` cohorts. Also resolve the minor `2.7` vs `2.8 µm`
  rounding drift between v1 `summary.md` and `valis.md` by computing both from
  one canonical CSV generator.

## Storage, licensing & reproducibility

- **Repository (`jim-bo/patina`):** Harness code, strict JSON schema +
  validator, manifests, patient/site split files, fetch scripts, pinned
  URLs/DOIs, SHA-256 checksums, container digests, unit tests, and committed
  CSV/Markdown results. **No images in git.**
- **Owner's private Drive cache (`patina-test-data/`):** Personal, owner-only
  storage can cache *any* dataset the owner has personally obtained under its
  terms—both open datasets and access-gated ones (`ACROBAT`, `ANHIR`,
  `ORION CRC01`, `Visium HD`), plus raw tool outputs (JSONs + standardized
  16 µm physical displacement grids for offline rescoring). Keep two clean
  subfolders so permissions never accidentally bleed:
  - `open/` — freely redistributable sets (IDC CC BY 4.0, HyReCo CC BY-SA 4.0,
    PhenoCycler Zenodo CC BY 4.0, STHELAR source slides CC BY 4.0) that can be
    shared with external contributors or public CI if desired.
  - `private/` — strictly owner-only (never link-shared or redistributed):
    access-gated or unlicensed sets (`ACROBAT`, `ANHIR`, `ORION CRC01`,
    `Visium HD`). External contributors reproduce these locally via fetch
    scripts + SHA-256 under their own registrations.
  - *(Note: **HEST-1k** is still excluded as ground truth for a **scientific**
    reason—it aligns Xenium DAPI↔H&E with VALIS—in addition to its
    CC BY-NC-SA 4.0 non-commercial clause.)*

## Phased rollout

1. **Phase 1 — Harness integrity, metrics parity & untouched Tier 1 `locked test` (highest leverage, lowest cost):**
   - Fix `score.py` blind isolation (remove `answer.csv` CLI arg, anonymize
     filenames), add metadata-blind scale option in `make.py`, and add
     subprocess fault isolation + cgroup/rusage child-process peak RSS +
     serialized timing.
   - Adopt the unified `status` enum, canonical 16 µm physical-grid Jacobian
     distortion (for both Patina and VALIS), separate rigid vs non-rigid
     honesty + risk–coverage curves + bounded sharpness, survivorship-safe
     aggregates, patient-clustered bootstrap CIs, and identity/oracle controls.
   - Freeze all 88 v1 IDC slides as `dev`; sample a **fresh, untouched IDC
     patient cohort** for `T1-A` (60 pairs), `T1-D` (400 unique-patient pairs
     across 4 subtypes), and `T1-E` (40 chirality pairs).
   - Add a **VALIS + `micro_registration`** row alongside default VALIS.
2. **Phase 2 — Open human-landmark pilot, then broader Tier 2:**
   - Start end-to-end with **HyReCo** (open CC BY-SA 4.0, 0.24 µm/px, both
     restained and 4 µm consecutive with 0.57 / 1.1 µm observer floors) to
     validate the full landmark pipeline and non-rigid verification on real
     sections without access-term friction.
   - Add **ACROBAT** (val + test via SND fetch script, reporting median & p90
     TRE vs 67.0 µm annotator p90 DBA) and **ANHIR** (public train
     macro-averaged by tissue, excluding corrupted mammary pixel sizes,
     reporting rTRE separately; optional private test submission).
   - Add pinned **SimpleITK/elastix** (CPU) and **DeeperHistReg** (GPU tier).
3. **Phase 3 — Hard synthetic, spatial omics & scanner realism:**
   - Implement `T1-B` (ROI-to-WSI) and `T1-C` (multi-fragment per-fragment
     contract, folds with ignore masks, realistic lab artifacts).
   - Implement `T3-B` on **STHELAR** (same-section Xenium H&E, CC BY 4.0) with
     downstream biological concordance (cell-type transfer F1, 20 µm contact
     recovery, interface Dice), plus `T3-D` distant serial sections (`CRC1` /
     3D-CODA) and `T3-C` DICOM conformance / same-glass rescans (once an open
     rescan source is secured).
4. **Phase 4 (deferred / separate design):** Multi-cycle mIF cumulative drift,
   3D stack groupwise registration, and a dedicated browser/WASM runner.

## Summary of changes from v2.0 to v2.1

- Corrected factual errors on **HyReCo** (human tongue oral tumours, CD45RO,
  4 µm, CC BY-SA 4.0 — promoted to Phase 2 pilot), **ACROBAT** (removed
  duplicate PR/PGR, fixed patient/split/landmark counts, non-consecutive
  sectioning, 0.92 µm/px cap, 67.0 µm p90 DBA floor), **ANHIR** (61% COAD skew
  → macro-averaging, mammary pixel-size bug, rTRE vs µm), **Xenium/STHELAR**
  (same-section, not serial; explicitly banned HEST-1k for CC BY-NC-SA + VALIS
  circularity), and normal vs tumor coverage in `sources.json`.
- Surfaced v1's hidden **70% `not_verified` non-rigid rate** in Patina, fixed
  apples-to-oranges rigid-vs-non-rigid honesty comparisons, and added blind
  harness isolation (`score.py` `answer.csv` + filename + `PhysicalSizeX`
  leakage fixes).
- Replaced pseudo-replicated `0/300` refusal claims and v1 `dev`/`test`
  re-splitting with a **fresh untouched IDC `locked test` cohort**,
  per-subtype unique-patient `T1-D` sizing (`4 × 100`), separate `T1-E`
  chirality suite, holdout reuse budget + `super hold-out`, and site/scanner
  split + IECV reporting.
- Split external Drive storage into `open/` (redistributable) and `private/`
  (owner-only) so access-gated datasets (`ACROBAT`, `ANHIR`, `ORION CRC01`,
  `Visium HD`) can be cached in your personal Drive without ever being
  redistributed.
- Standardized the **scorecard**: pre-registered endpoint hierarchy + Holm
  multiplicity, biological accuracy tiers (5 / 20 / 50 µm at median & p90),
  patient-clustered bootstrap CIs, survivorship-safe failure handling,
  unambiguous `status` enum, canonical 16 µm physical-grid Jacobian distortion
  with tear/fold ignore masks, bounded sharpness + risk–coverage +
  cellularity-stratified refusal, process-tree peak RSS, two-config baselines
  (including VALIS `micro_registration`), CPU vs GPU tiers, and explicit
  Phase 4 deferral for multi-cycle/3D/WASM.
