# ACROBAT validation run — operational & distortion check (breast — primary breast cancer)

- **Organ & cancer:** Breast — primary breast cancer (female surgical resections, routine diagnostic H&E to IHC: ER, PGR, HER2, Ki-67).
- **Source & licence:** SND 2022-190-1 (`doi:10.48723/w728-p041`), `valid.zip` (`100` distinct patients, CC BY 4.0 open access).
- **Not an accuracy score:** nothing is uploaded to the ACROBAT scoring site and H&E target landmarks are private, so this run reports **operational behaviour only** (aligned, verified, unverified, refused, error, timeout, tissue distortion, runtime, and memory on real tissue from 100 patients) — **none of these numbers measure alignment accuracy in µm**.
- **Sample-size rule:** strata with fewer than `15` distinct patients are marked `"too few so far"`.
- **Status note on VALIS:** VALIS has no pass/fail verification check of its own, so every alignment it returns is counted under `Unverified (no self-check)` ("returned an alignment, no check of its own"), not as a failure.

## 1. Overall summary (100 primary breast cancer patients)

| Method | N | Aligned | Verified | Unverified (no self-check) | Refused | Error | Timeout | Warp kept | Med fold% / max | Med reg s | Med wall s | Med / max RSS (MB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---|
| Patina similarity | 100 | 75/100 | 28 | 47 | 25 | 0 | 0 | 0 | 0.00% / 0.00% | 10.5 | 10.5 | 816 / 857 |
| Patina non-rigid | 100 | 75/100 | 24 | 51 | 25 | 0 | 0 | 4 | 0.00% / 0.00% | 32.4 | 32.4 | 819 / 856 |
| VALIS default rigid | 40 | 37/40 | 0 | 37 | 0 | 2 | 1 | 0 | 0.00% / 0.00% | 67.2 | 97.0 | 2874 / 15217 |
| VALIS default non-rigid | 40 | 37/40 | 0 | 37 | 0 | 2 | 1 | 37 | 0.24% / 4.08% | 67.2 | 97.0 | 2874 / 15217 |

## 2. Breakdown by IHC stain (within ACROBAT breast cancer)

| Method | Stratum | Patients | Status note | Aligned | Verified | Unverified | Refused | Failed | Med fold% | Med reg s |
|---|---|---:|---|---:|---:|---:|---:|---:|---:|---:|
| Patina similarity | ER | 29 | ok | 22/29 | 5 | 17 | 7 | 0 | 0.00% | 10.3 |
| Patina similarity | HER2 | 14 | too few so far | 10/14 | 6 | 4 | 4 | 0 | 0.00% | 11.4 |
| Patina similarity | KI67 | 29 | ok | 21/29 | 11 | 10 | 8 | 0 | 0.00% | 11.2 |
| Patina similarity | PGR | 28 | ok | 22/28 | 6 | 16 | 6 | 0 | 0.00% | 9.6 |
| Patina non-rigid | ER | 29 | ok | 22/29 | 5 | 17 | 7 | 0 | 0.00% | 34.7 |
| Patina non-rigid | HER2 | 14 | too few so far | 10/14 | 4 | 6 | 4 | 0 | 0.00% | 32.2 |
| Patina non-rigid | KI67 | 29 | ok | 21/29 | 11 | 10 | 8 | 0 | 0.00% | 30.0 |
| Patina non-rigid | PGR | 28 | ok | 22/28 | 4 | 18 | 6 | 0 | 0.00% | 33.0 |
| VALIS default rigid | ER | 10 | too few so far | 10/10 | 0 | 10 | 0 | 0 | 0.00% | 71.2 |
| VALIS default rigid | HER2 | 6 | too few so far | 5/6 | 0 | 5 | 0 | 1 | 0.00% | 60.0 |
| VALIS default rigid | KI67 | 14 | too few so far | 13/14 | 0 | 13 | 0 | 1 | 0.00% | 67.2 |
| VALIS default rigid | PGR | 10 | too few so far | 9/10 | 0 | 9 | 0 | 1 | 0.00% | 60.7 |
| VALIS default non-rigid | ER | 10 | too few so far | 10/10 | 0 | 10 | 0 | 0 | 0.20% | 71.2 |
| VALIS default non-rigid | HER2 | 6 | too few so far | 5/6 | 0 | 5 | 0 | 1 | 1.73% | 60.0 |
| VALIS default non-rigid | KI67 | 14 | too few so far | 13/14 | 0 | 13 | 0 | 1 | 0.25% | 67.2 |
| VALIS default non-rigid | PGR | 10 | too few so far | 9/10 | 0 | 9 | 0 | 1 | 0.15% | 60.7 |

## 3. Breakdown by scanner model (Hamamatsu NanoZoomer)

| Method | Stratum | Patients | Status note | Aligned | Verified | Unverified | Refused | Failed | Med fold% | Med reg s |
|---|---|---:|---|---:|---:|---:|---:|---:|---:|---:|
| Patina similarity | C12000-02 | 23 | ok | 17/23 | 8 | 9 | 6 | 0 | 0.00% | 10.8 |
| Patina similarity | C12000-22 | 58 | ok | 40/58 | 11 | 29 | 18 | 0 | 0.00% | 9.1 |
| Patina similarity | C13220 | 19 | ok | 18/19 | 9 | 9 | 1 | 0 | 0.00% | 14.4 |
| Patina non-rigid | C12000-02 | 23 | ok | 17/23 | 7 | 10 | 6 | 0 | 0.00% | 31.8 |
| Patina non-rigid | C12000-22 | 58 | ok | 40/58 | 9 | 31 | 18 | 0 | 0.00% | 29.8 |
| Patina non-rigid | C13220 | 19 | ok | 18/19 | 8 | 10 | 1 | 0 | 0.00% | 42.1 |
| VALIS default rigid | C12000-02 | 9 | too few so far | 9/9 | 0 | 9 | 0 | 0 | 0.00% | 64.2 |
| VALIS default rigid | C12000-22 | 24 | ok | 22/24 | 0 | 22 | 0 | 2 | 0.00% | 61.7 |
| VALIS default rigid | C13220 | 7 | too few so far | 6/7 | 0 | 6 | 0 | 1 | 0.00% | 96.2 |
| VALIS default non-rigid | C12000-02 | 9 | too few so far | 9/9 | 0 | 9 | 0 | 0 | 0.16% | 64.2 |
| VALIS default non-rigid | C12000-22 | 24 | ok | 22/24 | 0 | 22 | 0 | 2 | 0.51% | 61.7 |
| VALIS default non-rigid | C13220 | 7 | too few so far | 6/7 | 0 | 6 | 0 | 1 | 0.03% | 96.2 |

## 4. Errors and timeouts

| Method | Pair | Stain | Scanner | Status | Wall s | Peak RSS (MB) | Summary |
|---|---|---|---|---|---:|---:|---|
| VALIS default rigid | ACROBAT-009 | HER2 | C13220 | error_internal | 35.49 | 2487.8 | VALIS register() returned no registration |
| VALIS default rigid | ACROBAT-020 | KI67 | C12000-22 | timeout | 600.35 | 15217.2 | timed out after 600.35s (peak RSS 15217.2 MB) |
| VALIS default rigid | ACROBAT-025 | PGR | C12000-22 | error_internal | 47.92 | 2873.4 | VALIS register() returned no registration |
| VALIS default non-rigid | ACROBAT-009 | HER2 | C13220 | error_internal | 35.49 | 2487.8 | VALIS register() returned no registration |
| VALIS default non-rigid | ACROBAT-020 | KI67 | C12000-22 | timeout | 600.35 | 15217.2 | timed out after 600.35s (peak RSS 15217.2 MB) |
| VALIS default non-rigid | ACROBAT-025 | PGR | C12000-22 | error_internal | 47.92 | 2873.4 | VALIS register() returned no registration |
