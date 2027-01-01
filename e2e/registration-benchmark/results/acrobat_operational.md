# ACROBAT validation run — operational & distortion check (breast — primary breast cancer)

- **Organ & cancer:** Breast — primary breast cancer (female surgical resections, routine diagnostic H&E to IHC: ER, PGR, HER2, Ki-67).
- **Source & licence:** SND 2022-190-1 (`doi:10.48723/w728-p041`), `valid.zip` (`100` distinct patients, CC BY 4.0 open access).
- **Not an accuracy score:** nothing is uploaded to the ACROBAT scoring site and H&E target landmarks are private, so this run reports **operational behaviour only** (verified, not verified, refused, error, timeout, Patina's own stated error estimate on verified pairs, tissue distortion, runtime, and memory on real tissue from 100 patients) — **none of these numbers measure alignment accuracy in µm**.
- **Sample-size rule:** strata with fewer than `15` distinct patients are marked `"too few so far"`.
- **Status note:** verified and not-verified pairs are reported separately (never added into one "aligned" total), because unverified pairs have not been checked. VALIS has no verification check of its own, so every alignment it returns is counted under `Not verified` ("returned an alignment, no check of its own"), not as a failure.

## 1. Overall summary (100 primary breast cancer patients)

| Method | N | Verified | Stated err on verified (µm, est. not measured) | Not verified (VALIS: no self-check) | Refused (95% CI) | Error | Timeout | Warp kept | Med fold% / max | Med reg s | Med wall s | Med / max RSS (MB) |
|---|---:|---:|---|---:|---|---:|---:|---:|---|---:|---:|---|
| Patina similarity | 100 | 28 | 32–260 (med 75; 14 >80) | 47 | 25/100 (16.9–34.7%) | 0 | 0 | 0 | 0.00% / 0.00% | 10.5 | 10.5 | 816 / 857 |
| Patina non-rigid | 100 | 24 | 32–260 (med 75; 12 >80) | 51 | 25/100 (16.9–34.7%) | 0 | 0 | 4 | 0.00% / 0.00% | 32.4 | 32.4 | 819 / 856 |
| VALIS default rigid | 40 | 0 | — | 37 | 0/40 (0.0–8.8%) | 2 | 1 | 0 | 0.00% / 0.00% | 67.2 | 97.0 | 2874 / 15217 |
| VALIS default non-rigid | 40 | 0 | — | 37 | 0/40 (0.0–8.8%) | 2 | 1 | 37 | 0.24% / 4.08% | 67.2 | 97.0 | 2874 / 15217 |

## 2. Breakdown by IHC stain (within ACROBAT breast cancer)

| Method | Stratum | Patients | Status note | Verified | Not verified | Refused (95% CI) | Failed | Med fold% | Med reg s |
|---|---|---:|---|---:|---:|---|---:|---:|---:|
| Patina similarity | ER | 29 | ok | 5 | 17 | 7/29 (10.3–43.5%) | 0 | 0.00% | 10.3 |
| Patina similarity | HER2 | 14 | too few so far | 6 | 4 | 4/14 (8.4–58.1%) | 0 | 0.00% | 11.4 |
| Patina similarity | KI67 | 29 | ok | 11 | 10 | 8/29 (12.7–47.2%) | 0 | 0.00% | 11.2 |
| Patina similarity | PGR | 28 | ok | 6 | 16 | 6/28 (8.3–41.0%) | 0 | 0.00% | 9.6 |
| Patina non-rigid | ER | 29 | ok | 5 | 17 | 7/29 (10.3–43.5%) | 0 | 0.00% | 34.7 |
| Patina non-rigid | HER2 | 14 | too few so far | 4 | 6 | 4/14 (8.4–58.1%) | 0 | 0.00% | 32.2 |
| Patina non-rigid | KI67 | 29 | ok | 11 | 10 | 8/29 (12.7–47.2%) | 0 | 0.00% | 30.0 |
| Patina non-rigid | PGR | 28 | ok | 4 | 18 | 6/28 (8.3–41.0%) | 0 | 0.00% | 33.0 |
| VALIS default rigid | ER | 10 | too few so far | 0 | 10 | 0/10 (0.0–30.8%) | 0 | 0.00% | 71.2 |
| VALIS default rigid | HER2 | 6 | too few so far | 0 | 5 | 0/6 (0.0–45.9%) | 1 | 0.00% | 60.0 |
| VALIS default rigid | KI67 | 14 | too few so far | 0 | 13 | 0/14 (0.0–23.2%) | 1 | 0.00% | 67.2 |
| VALIS default rigid | PGR | 10 | too few so far | 0 | 9 | 0/10 (0.0–30.8%) | 1 | 0.00% | 60.7 |
| VALIS default non-rigid | ER | 10 | too few so far | 0 | 10 | 0/10 (0.0–30.8%) | 0 | 0.20% | 71.2 |
| VALIS default non-rigid | HER2 | 6 | too few so far | 0 | 5 | 0/6 (0.0–45.9%) | 1 | 1.73% | 60.0 |
| VALIS default non-rigid | KI67 | 14 | too few so far | 0 | 13 | 0/14 (0.0–23.2%) | 1 | 0.25% | 67.2 |
| VALIS default non-rigid | PGR | 10 | too few so far | 0 | 9 | 0/10 (0.0–30.8%) | 1 | 0.15% | 60.7 |

## 3. Breakdown by scanner model (Hamamatsu NanoZoomer)

| Method | Stratum | Patients | Status note | Verified | Not verified | Refused (95% CI) | Failed | Med fold% | Med reg s |
|---|---|---:|---|---:|---:|---|---:|---:|---:|
| Patina similarity | C12000-02 | 23 | ok | 8 | 9 | 6/23 (10.2–48.4%) | 0 | 0.00% | 10.8 |
| Patina similarity | C12000-22 | 58 | ok | 11 | 29 | 18/58 (19.5–44.5%) | 0 | 0.00% | 9.1 |
| Patina similarity | C13220 | 19 | ok | 9 | 9 | 1/19 (0.1–26.0%) | 0 | 0.00% | 14.4 |
| Patina non-rigid | C12000-02 | 23 | ok | 7 | 10 | 6/23 (10.2–48.4%) | 0 | 0.00% | 31.8 |
| Patina non-rigid | C12000-22 | 58 | ok | 9 | 31 | 18/58 (19.5–44.5%) | 0 | 0.00% | 29.8 |
| Patina non-rigid | C13220 | 19 | ok | 8 | 10 | 1/19 (0.1–26.0%) | 0 | 0.00% | 42.1 |
| VALIS default rigid | C12000-02 | 9 | too few so far | 0 | 9 | 0/9 (0.0–33.6%) | 0 | 0.00% | 64.2 |
| VALIS default rigid | C12000-22 | 24 | ok | 0 | 22 | 0/24 (0.0–14.2%) | 2 | 0.00% | 61.7 |
| VALIS default rigid | C13220 | 7 | too few so far | 0 | 6 | 0/7 (0.0–41.0%) | 1 | 0.00% | 96.2 |
| VALIS default non-rigid | C12000-02 | 9 | too few so far | 0 | 9 | 0/9 (0.0–33.6%) | 0 | 0.16% | 64.2 |
| VALIS default non-rigid | C12000-22 | 24 | ok | 0 | 22 | 0/24 (0.0–14.2%) | 2 | 0.51% | 61.7 |
| VALIS default non-rigid | C13220 | 7 | too few so far | 0 | 6 | 0/7 (0.0–41.0%) | 1 | 0.03% | 96.2 |

- **Scanner refusal counts (Patina):** `24 of 81` (29.6%, 95% CI 20.0%–40.8%) on NanoZoomer XR (`C12000-02` / `C12000-22`) and `1 of 19` (5.3%, 95% CI 0.1%–26.0%) on NanoZoomer S360 (`C13220`).

## 4. Errors and timeouts

| Method | Pair | Stain | Scanner | Status | Wall s | Peak RSS (MB) | Summary |
|---|---|---|---|---|---:|---:|---|
| VALIS default rigid | ACROBAT-009 | HER2 | C13220 | error_internal | 35.49 | 2487.8 | VALIS register() returned no registration |
| VALIS default rigid | ACROBAT-020 | KI67 | C12000-22 | timeout | 600.35 | 15217.2 | timed out after 600.35s (peak RSS 15217.2 MB) |
| VALIS default rigid | ACROBAT-025 | PGR | C12000-22 | error_internal | 47.92 | 2873.4 | VALIS register() returned no registration |
| VALIS default non-rigid | ACROBAT-009 | HER2 | C13220 | error_internal | 35.49 | 2487.8 | VALIS register() returned no registration |
| VALIS default non-rigid | ACROBAT-020 | KI67 | C12000-22 | timeout | 600.35 | 15217.2 | timed out after 600.35s (peak RSS 15217.2 MB) |
| VALIS default non-rigid | ACROBAT-025 | PGR | C12000-22 | error_internal | 47.92 | 2873.4 | VALIS register() returned no registration |
