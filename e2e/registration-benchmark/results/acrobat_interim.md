# ACROBAT validation benchmark (breast — primary breast cancer)

- **Organ & cancer:** Breast — primary breast cancer (female surgical resections, routine diagnostic H&E to IHC: ER, PGR, HER2, Ki-67).
- **Source & licence:** SND 2022-190-1 (`doi:10.48723/w728-p041`), `valid.zip` (`100` distinct patients, CC BY 4.0 open access).
- **Usable limit & human floor:** `100 µm` 90th-percentile error (region-level tumour/margin/ROI transfer; above `67.0 µm` human annotator p90 floor from Weitz et al. 2024).
- **Sample-size rule:** strata with fewer than `15` distinct patients are marked `"too few so far"`.
- **Status note on VALIS:** VALIS has no pass/fail verification check of its own, so every alignment it returns is counted under `Unverified (no self-check)` ("returned an alignment, no check of its own"), not as a failure.
- **Pairs without an alignment:** refused or failed pairs are scored with their unaligned IHC position (scaled between pixel sizes) across both tools, and the exact aligned count (`aligned / 100`) is shown alongside every score.

## 1. Overall summary (100 primary breast cancer patients)

| Method | N | Aligned | Verified | Unverified (no self-check) | Refused | Error | Timeout | Warp kept | Med p90 (µm, 95% CI) | Usable ≤100 µm p90 (95% CI) | Verified >100 µm | Med fold% / max | Med reg s | Med / max RSS (MB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---|---:|---|---:|---|
| Patina similarity | 100 | 75/100 | 28 | 47 | 25 | 0 | 0 | 0 | pending Grand Challenge score | pending | pending | 0.00% / 0.00% | 10.5 | 816 / 857 |
| Patina non-rigid | 100 | 75/100 | 24 | 51 | 25 | 0 | 0 | 4 | pending Grand Challenge score | pending | pending | 0.00% / 0.00% | 32.4 | 819 / 856 |
| VALIS default rigid | 33 | 30/33 | 0 | 30 | 0 | 2 | 1 | 0 | pending Grand Challenge score | pending | pending | 0.00% / 0.00% | 67.2 | 2873 / 15217 |
| VALIS default non-rigid | 33 | 30/33 | 0 | 30 | 0 | 2 | 1 | 30 | pending Grand Challenge score | pending | pending | 0.21% / 4.08% | 67.2 | 2873 / 15217 |

## 2. Breakdown by IHC stain (within ACROBAT breast cancer)

| Method | Stratum | Patients | Status note | Verified | Unverified | Refused | Failed | Med p90 (µm) | Usable ≤100 µm | Med fold% |
|---|---|---:|---|---:|---:|---:|---:|---|---|---:|
| Patina similarity | ER | 29 | ok | 5 | 17 | 7 | 0 | pending | pending | 0.00% |
| Patina similarity | HER2 | 14 | too few so far | 6 | 4 | 4 | 0 | pending | pending | 0.00% |
| Patina similarity | KI67 | 29 | ok | 11 | 10 | 8 | 0 | pending | pending | 0.00% |
| Patina similarity | PGR | 28 | ok | 6 | 16 | 6 | 0 | pending | pending | 0.00% |
| Patina non-rigid | ER | 29 | ok | 5 | 17 | 7 | 0 | pending | pending | 0.00% |
| Patina non-rigid | HER2 | 14 | too few so far | 4 | 6 | 4 | 0 | pending | pending | 0.00% |
| Patina non-rigid | KI67 | 29 | ok | 11 | 10 | 8 | 0 | pending | pending | 0.00% |
| Patina non-rigid | PGR | 28 | ok | 4 | 18 | 6 | 0 | pending | pending | 0.00% |
| VALIS default rigid | ER | 9 | too few so far | 0 | 9 | 0 | 0 | pending | pending | 0.00% |
| VALIS default rigid | HER2 | 3 | too few so far | 0 | 2 | 0 | 1 | pending | pending | 0.00% |
| VALIS default rigid | KI67 | 13 | too few so far | 0 | 12 | 0 | 1 | pending | pending | 0.00% |
| VALIS default rigid | PGR | 8 | too few so far | 0 | 7 | 0 | 1 | pending | pending | 0.00% |
| VALIS default non-rigid | ER | 9 | too few so far | 0 | 9 | 0 | 0 | pending | pending | 0.16% |
| VALIS default non-rigid | HER2 | 3 | too few so far | 0 | 2 | 0 | 1 | pending | pending | 2.97% |
| VALIS default non-rigid | KI67 | 13 | too few so far | 0 | 12 | 0 | 1 | pending | pending | 0.16% |
| VALIS default non-rigid | PGR | 8 | too few so far | 0 | 7 | 0 | 1 | pending | pending | 0.15% |

## 3. Breakdown by scanner model (Hamamatsu NanoZoomer)

| Method | Stratum | Patients | Status note | Verified | Unverified | Refused | Failed | Med p90 (µm) | Usable ≤100 µm | Med fold% |
|---|---|---:|---|---:|---:|---:|---:|---|---|---:|
| Patina similarity | C12000-02 | 23 | ok | 8 | 9 | 6 | 0 | pending | pending | 0.00% |
| Patina similarity | C12000-22 | 58 | ok | 11 | 29 | 18 | 0 | pending | pending | 0.00% |
| Patina similarity | C13220 | 19 | ok | 9 | 9 | 1 | 0 | pending | pending | 0.00% |
| Patina non-rigid | C12000-02 | 23 | ok | 7 | 10 | 6 | 0 | pending | pending | 0.00% |
| Patina non-rigid | C12000-22 | 58 | ok | 9 | 31 | 18 | 0 | pending | pending | 0.00% |
| Patina non-rigid | C13220 | 19 | ok | 8 | 10 | 1 | 0 | pending | pending | 0.00% |
| VALIS default rigid | C12000-02 | 5 | too few so far | 0 | 5 | 0 | 0 | pending | pending | 0.00% |
| VALIS default rigid | C12000-22 | 22 | ok | 0 | 20 | 0 | 2 | pending | pending | 0.00% |
| VALIS default rigid | C13220 | 6 | too few so far | 0 | 5 | 0 | 1 | pending | pending | 0.00% |
| VALIS default non-rigid | C12000-02 | 5 | too few so far | 0 | 5 | 0 | 0 | pending | pending | 0.16% |
| VALIS default non-rigid | C12000-22 | 22 | ok | 0 | 20 | 0 | 2 | pending | pending | 0.58% |
| VALIS default non-rigid | C13220 | 6 | too few so far | 0 | 5 | 0 | 1 | pending | pending | 0.02% |

## 4. Errors and timeouts

| Method | Pair | Stain | Scanner | Status | Wall s | Peak RSS (MB) | Summary |
|---|---|---|---|---|---:|---:|---|
| VALIS default rigid | ACROBAT-009 | HER2 | C13220 | error_internal | 35.49 | 2487.8 | VALIS register() returned no registration |
| VALIS default rigid | ACROBAT-020 | KI67 | C12000-22 | timeout | 600.35 | 15217.2 | s/warp_tools.py:1157: FutureWarning: `estimate` is deprecated since version 0.26 and will be removed in version 2.2. Ple |
| VALIS default rigid | ACROBAT-025 | PGR | C12000-22 | error_internal | 47.92 | 2873.4 | VALIS register() returned no registration |
| VALIS default non-rigid | ACROBAT-009 | HER2 | C13220 | error_internal | 35.49 | 2487.8 | VALIS register() returned no registration |
| VALIS default non-rigid | ACROBAT-020 | KI67 | C12000-22 | timeout | 600.35 | 15217.2 | s/warp_tools.py:1157: FutureWarning: `estimate` is deprecated since version 0.26 and will be removed in version 2.2. Ple |
| VALIS default non-rigid | ACROBAT-025 | PGR | C12000-22 | error_internal | 47.92 | 2873.4 | VALIS register() returned no registration |
