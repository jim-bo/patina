# Registration benchmark v2: real neighbouring sections

**Proposal (revised).** Written 2026-12-31. Builds on the v1 synthetic
benchmark ([92 pairs](../../e2e/registration-benchmark/README.md)), the
[registration reasoning](registration.md), and the
[method evidence rules](method-evidence.md).

The v1 benchmark compared slides against modified copies of themselves. Because
both images shared the same nuclei, it could not show how Patina and VALIS
behave on real neighbouring sections cut 4–5 µm apart across stains. Those 88
old IDC slides stay strictly in `dev` as a harness check and are never counted
as new evidence.

## The main figure

```text
  Median landmark error on real neighbouring sections (µm, log scale)
  Patina (●) beside VALIS (▲), paired per slide; rigid vs rigid, non-rigid vs non-rigid

  500 ┼                                                       │  Failed / Refused / OOM
      │                                                       │  (never dropped)
   50 ┼ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ┼  tissue-region (50 µm)
      │                                           ▲           │
   20 ┼ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ┼  cell-contact (20 µm)
      │                             ●  ▲     ●                │
    5 ┼ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ┼  subcellular (5 µm)
      │             ● ▲      ● ▲                              │
  1.1 ┼ ═════════════════════════════════════════════════════ ┼  human inter-annotator floor
      │       ● ▲                                             │
  0.5 ┼───┬──────┬──────┬──────┬──────┬──────┬──────┬─────────┼──────┬────────┬───────
        pair1  pair2  pair3  pair4  ...    pairN               refused error   OOM
                                                                (n=…)  (n=…)   (n=…)

  Footer row (rigid & non-rigid separately): median [95% patient-clustered CI],
  p90, pairs stating an error + median (stated − true), 16 µm fold %, reg-only s, max RSS.
```

**Caption:** *Per-pair median target registration error (TRE, µm, log scale) on
real neighbouring H&E ↔ IHC sections, comparing Patina (`●`) beside VALIS (`▲`)
at the same registration step (rigid with rigid, non-rigid with non-rigid) on
one machine. Pairs are ordered by error. The solid horizontal line marks the
dataset's human inter-annotator landmark distance; dashed lines mark 5 µm
(subcellular), 20 µm (cell-contact), and 50 µm (tissue-region) reference bands.
Refused, errored, and out-of-memory pairs are plotted in the right-hand strip
and imputed as worst-case in pooled ranks rather than dropped.*

## Datasets and what each can show

Accepting any dataset's terms is decided one dataset at a time by the project
owner. No slide images are committed to git; only manifests, checksums, scripts,
and result tables are tracked here.

1. **First run (pilot with local landmarks): HyReCo Subset A**
   ([Lotz et al. 2023](https://pmc.ncbi.nlm.nih.gov/articles/PMC10704256/),
   [IEEE DataPort](https://ieee-dataport.org/open-access/hyreco-hybrid-re-stained-and-consecutive-histological-serial-sections)).
   - **What it is:** 9 cases of human tongue with small oral tumours (Radboud
     UMC, 4 µm sections, 0.24 µm/px; Lotz et al. 2023 §3.1): 27 consecutive
     H&E ↔ IHC pairs (CD8, CD45RO, Ki-67) plus 9 bleached/restained H&E ↔ PHH3
     pairs, scored separately. Human inter-annotator floor: **1.1 µm**
     (consecutive) and **0.57 µm** (restained).
   - **Access friction:** requires IEEE DataPort sign-in; the three archives are
     large (233, 274, and 233 GB — only Subset A is needed for the consecutive
     pilot); the page title states CC BY-SA 4.0 while its licence field lists
     CC BY 4.0 (Lotz et al. 2023 states CC BY-SA 4.0).
   - **What it cannot show:** Only **9 patients** of one oral tissue (the other
     54 Subset B pairs are same-section restained, which is easier). It gives a
     first head-to-head on real consecutive cross-stain slides, **not** a
     multi-patient claim about one clinical cancer.
2. **Multi-patient single-cancer follow-up: ACROBAT validation**
   ([Weitz et al. 2023](https://pmc.ncbi.nlm.nih.gov/articles/PMC10449765/),
   SND study `2022-190`).
   - **What it is:** **100 breast cancer patients** (`valid.zip`, 21.8 GB;
     non-consecutive routine H&E ↔ ER/PGR/HER2/Ki-67 at 0.92 µm/px). Human
     annotator median landmark DBA **21.3 µm**, median p90 DBA **67.0 µm**.
   - **Landmark check:** Only IHC source landmarks are released publicly; target
     H&E landmarks are **not** downloadable and must be scored via
     `acrobat.grand-challenge.org`. That gives a 100-patient breast-cancer
     scorecard if the challenge evaluator accepts validation submissions, though
     per-pair plots depend on whether the evaluator returns per-case scores.
3. **Optional multi-tissue local check: ANHIR public training set** (192
   consecutive pairs after excluding 38 mammary-gland pairs with mismatched
   pixel sizes; CC BY-NC-SA, sign-in required; 8 mixed human/mouse tissues,
   37% COAD — macro-averaged per tissue, official rTRE kept separate from µm).

## Tools, settings, and harness rules

Both tools run in the same session on one machine (recording Patina git commit,
CPU, RAM/swap, OS, and exact library versions):

- **Patina (current `main`):** shipped `similarity` and `non_rigid` defaults.
- **VALIS (`valis-wsi 1.2.0`):** shipped default `reg.register()` plus
  high-resolution single-pass `max_non_rigid_registration_dim_px=4096` (and
  `register_micro()` once an upstream `valis-wsi` version fixes the stale
  `dxdy` loop variable at `valis/registration.py:4058`).
- **Same step vs. same step:** rigid compared with rigid; non-rigid compared
  with non-rigid. Report how many pairs state an error (distinguishing kept
  warps from discarded warps) and median `stated − true` (µm).
- **Clean offline scoring & fair timing:** score saved transforms offline
  outside the alignment binary (in v1, `examples/register.rs:66` read the
  landmarks CSV only after `register()` finished; scoring offline is cleaner).
  Compare **registration-only seconds** (`reg_seconds`) alongside full
  subprocess wall time and max single-process RSS (`os.wait4` `ru_maxrss`), and
  repeat a small subset (3×) to measure VALIS run-to-run spread.
- **Distortion:** compute Jacobian folding (`det J <= 0`), p95 local area
  change (`|det J - 1|`), and p95 shear on a canonical **16 µm physical grid**
  inside the fixed tissue mask via $T_{\text{rigid}}(T_{\text{nr}}^{-1}(q))$.

## What counts as a failure

- **Crash / OOM / timeout / refusal on a valid matching pair:** plotted in the
  failure strip and counted in the denominator (worst-case imputed in pooled
  ranks, never dropped).
- **Unusable alignment:** median TRE > 50 µm (or p90 > 100 µm on consecutive
  sections), or a non-rigid warp that worsens rigid TRE by > 5% or folds > 1%
  of tissue on the 16 µm grid.
- **Dishonest error reporting:** a `verified` alignment with `stated < true`,
  or any `verified` alignment on a non-matching pair.

## Later

Deferred until the real neighbouring-section pilot above is agreed and scored:

- Fresh untouched IDC refusal suite (400 unique-patient pairs across 4 subtypes)
  and chirality/flip detection (`T1-E`).
- Synthetic stress suites: ROI-to-WSI partial overlap, multi-fragment slides
  with per-fragment scoring, tissue folds, and lab artifacts (pen marks,
  bubbles, local defocus).
- Cross-modality spatial omics (same-section Xenium H&E from STHELAR with
  downstream 20 µm contact concordance; excluding HEST-1k because it aligns
  with VALIS) and distant serial-section gray-zone refusals (CRC1 / 3D-CODA).
- Native scanner/DICOM pyramid conformance, GPU baselines (`DeeperHistReg`),
  multi-cycle mIF drift, 3D stack reconstruction, and browser/WASM runs.
