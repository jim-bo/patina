# Colon cancer, nearby sections, IHC to IHC — ANHIR COAD benchmark

> **Caption:** Colon cancer, nearby sections, IHC to IHC (20 tissue sets, patients not stated; open pairs with landmarks on both slides only; hidden pairs excluded). None of the open pairs includes H&E (all H&E pairs are hidden evaluation pairs), so this run says nothing about aligning H&E to IHC. Per-set scores take the median across open pairs in each tissue set first, then the median and 95% range across tissue sets by resampling sets with replacement (so a set drawn twice weighs twice). Refused, failed, and timed-out pairs stay in the counts; medians over non-refused pairs say so explicitly. Patina's stated error claims to be an upper limit on the median error (checked against true median only).

- **Dataset & units:** ANHIR COAD (20 tissue sets, patients not stated).
- **Citation & licence:** Borovec et al. 2020 (ANHIR, IEEE TMI 39(10):3042-3052, doi:10.1109/TMI.2020.2986331); licence **CC BY-NC-SA** (no slides or landmark files in git; ask before adding any slide picture).
- **Pixel scale:** `0.468 µm/px` at full scale (`1.872 µm/px` at `scale-25pc`, verified visually on landmarks).
- **Settings:** Frozen Patina defaults (no tuning on these pairs).

## 1. Counts and overall error by tissue set

| Method | Pairs (sets) | Verified (pairs / sets) | Not verified (pairs / sets) | Refused (pairs / sets) | Failed (pairs / sets) | Before align med (µm, 95% CI) | Before align p90 (µm, 95% CI) | Non-refused med (µm, 95% CI) | Non-refused p90 (µm, 95% CI) | Imputed med (µm) | Fold med / max | Reg med (s) | Peak RSS med / max (MB) |
|---|---:|---:|---:|---:|---:|---|---|---|---|---:|---:|---:|---:|
| Patina similarity | 84 (20) | 29 / 11 | 46 / 18 | 9 / 5 | 0 / 0 | 1930.11 (1256.83–2734.76) | 2762.30 (1948.98–3814.17) | 104.41 (80.54–135.58) [75/84 pairs, 20/20 sets] | 263.21 (202.83–547.14) | 107.92 | 0.00% / 0.00% | 16.5 | 917 / 1169 |
| Patina non-rigid | 84 (20) | 29 / 11 | 46 / 18 | 9 / 5 | 0 / 0 | 1930.11 (1256.83–2734.76) | 2762.30 (1948.98–3814.17) | 104.41 (80.54–135.58) [75/84 pairs, 20/20 sets] | 263.21 (202.83–547.14) | 107.92 | 0.00% / 0.00% | 30.6 | 1420 / 1845 |

## 2. Verified vs unverified error apart (by tissue set)

| Method | Status group | Pairs | Tissue sets | Before align med (µm) | After align med (µm, 95% CI) | After align p90 (µm, 95% CI) | Patina stated error (µm, min / med / max) | Stated ≥ true med |
|---|---|---:|---:|---:|---|---|---|---:|
| Patina similarity | Verified | 29 | 11 (too few so far) | 1266.54 | 68.08 (too few so far) | 190.70 (too few so far) | 19.2 / 58.1 / 283.9 | 9/29 |
| Patina similarity | Not verified | 46 | 18 | 1672.40 | 131.81 (98.34–171.56) | 323.23 (211.25–651.19) | — | — |
| Patina non-rigid | Verified | 29 | 11 (too few so far) | 1266.54 | 68.08 (too few so far) | 190.70 (too few so far) | 19.2 / 58.1 / 283.9 | 9/29 |
| Patina non-rigid | Not verified | 46 | 18 | 1672.40 | 131.81 (98.34–171.56) | 323.23 (211.25–651.19) | — | — |
