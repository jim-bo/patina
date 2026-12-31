"""ACROBAT validation QA, prediction-CSV validation, and Grand Challenge report builder.

Implements the benchmark reporting rules from
`planning/designs/registration-benchmark-v2.md` for the ACROBAT validation set
(100 female primary breast cancer patients, H&E to routine IHC, CC BY 4.0,
SND 2022-190-1):

- `plot-unit-check <points.csv> <case_id> <out.png>`: draws a case's public IHC
  source landmarks on its IHC slide under BOTH micrometre (`/ mpp_ihc_10X`) and
  raw pixel interpretations so the coordinate unit can be verified visually
  before exporting predictions.
- `validate-csv <points.csv> <pred.csv>`: enforces strict landmark-only format
  (`point_id,he_x,he_y`), every `point_id` present exactly once, zero empty /
  NaN / Inf values, and checks bounds against slide extents when available.
- `report [--patina-nr-gc metrics.json] [--patina-sim-gc metrics.json] [--valis-nr-gc metrics.json] [--valis-rigid-gc metrics.json]`:
  builds a complete Markdown summary + per-pair CSV covering operational safety
  (verified / unverified / refused / crashed), scanner and stain breakdowns
  (enforcing the >=15 distinct patients rule), canonical 16 um distortion,
  runtime, peak RSS, and (when Grand Challenge `metrics.json` files are
  supplied) patient-level 95% CIs on median p90, usable share (p90 <= 100 um),
  and verified-beyond-usable counts.
"""
import argparse
import csv
import glob
import json
import math
import os
import sys
import tempfile
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')
ACROBAT_DIR = os.environ.get('ACROBAT_DIR', os.path.join(ROOT, 'acrobat'))

sys.path.insert(0, HERE)
import metrics      # noqa: E402
import run_acrobat  # noqa: E402

ACROBAT_USABLE_LIMIT_P90_UM = 100.0
ACROBAT_HUMAN_P90_UM = 67.0
MIN_PATIENTS_FOR_SCORE = 15


# ---------------------------------------------------------------------------
# Visual unit verification (micrometres vs raw pixels on IHC slide)
# ---------------------------------------------------------------------------

def plot_unit_check(points_csv, case_id, out_png, acrobat_dir=ACROBAT_DIR):
    """Render side-by-side IHC slide with landmarks drawn as um (/ mpp) vs px."""
    import cv2
    import tifffile

    pairs = {p['anon_id']: p for p in run_acrobat.load_val_pairs(acrobat_dir)}
    pair = pairs[int(case_id)]
    zip_path = os.path.join(acrobat_dir, 'valid.zip')

    pts_um = []
    mpp_ihc_vals = []
    with open(points_csv, newline='') as f:
        for row in csv.DictReader(f):
            if int(row['anon_id']) == int(case_id):
                pts_um.append((float(row['ihc_x']), float(row['ihc_y'])))
                mpp_ihc_vals.append(float(row['mpp_ihc_10X']))
    if not pts_um:
        raise ValueError(f'No landmarks found for anon_id={case_id} in {points_csv}')
    pts = np.asarray(pts_um, dtype=np.float64)
    mpp = float(np.median(mpp_ihc_vals))

    with tempfile.TemporaryDirectory() as tmp:
        _, moving_tif = run_acrobat.extract_pair_from_zip(zip_path, pair, tmp)
        with tifffile.TiffFile(moving_tif) as tf:
            p0 = tf.pages[0]
            h0, w0 = int(p0.shape[0]), int(p0.shape[1])
            chosen = p0
            for pg in tf.pages:
                if len(pg.shape) == 3 and pg.shape[2] == 3 and max(pg.shape[:2]) >= 1200:
                    chosen = pg
            img = chosen.asarray()

    max_dim = 900
    scale = max_dim / max(img.shape[:2])
    disp = cv2.resize(
        img,
        (max(1, int(round(img.shape[1] * scale))), max(1, int(round(img.shape[0] * scale)))),
        interpolation=cv2.INTER_AREA,
    )
    dh, dw = disp.shape[:2]

    def draw_panel(pts_lvl0_px, mode_label):
        canvas = np.full((dh + 44, dw + 20, 3), 248, dtype=np.uint8)
        canvas[36:36 + dh, 10:10 + dw] = disp
        in_bounds = 0
        for x, y in pts_lvl0_px:
            if 0 <= x < w0 and 0 <= y < h0:
                in_bounds += 1
            cx = 10 + int(round(x * (dw / w0)))
            cy = 36 + int(round(y * (dh / h0)))
            if 10 <= cx < 10 + dw and 36 <= cy < 36 + dh:
                cv2.circle(canvas, (cx, cy), 5, (220, 30, 30), 2, cv2.LINE_AA)
                cv2.circle(canvas, (cx, cy), 2, (255, 255, 0), -1, cv2.LINE_AA)
        title = f'Case {case_id} ({pair["stain_moving"]}): {mode_label} — {in_bounds}/{len(pts_lvl0_px)} in bounds'
        cv2.putText(canvas, title, (12, 24), cv2.FONT_HERSHEY_SIMPLEX, 0.55, (20, 20, 20), 1, cv2.LINE_AA)
        return canvas, in_bounds

    pts_as_um_px = pts / mpp
    pts_as_raw_px = pts
    left, in_um = draw_panel(pts_as_um_px, f'as um (/ {mpp:.4f})')
    right, in_px = draw_panel(pts_as_raw_px, 'as raw px')
    combo = np.hstack([left, right])
    os.makedirs(os.path.dirname(os.path.abspath(out_png)), exist_ok=True)
    cv2.imwrite(out_png, cv2.cvtColor(combo, cv2.COLOR_RGB2BGR))

    info = dict(
        case_id=int(case_id),
        stain=pair['stain_moving'],
        n_points=len(pts),
        w0_px=w0,
        h0_px=h0,
        w0_um=round(w0 * mpp, 1),
        h0_um=round(h0 * mpp, 1),
        mpp_ihc_10X=mpp,
        max_ihc_x=round(float(np.max(pts[:, 0])), 1),
        max_ihc_y=round(float(np.max(pts[:, 1])), 1),
        in_bounds_if_um=in_um,
        in_bounds_if_px=in_px,
        out_png=out_png,
    )
    print(json.dumps(info, indent=2))
    return info


# ---------------------------------------------------------------------------
# Strict prediction CSV validation
# ---------------------------------------------------------------------------

def validate_prediction_csv(points_csv, pred_csv):
    """Validate that pred_csv has strictly `point_id,he_x,he_y`, every point_id once, and finite values."""
    expected_ids = []
    with open(points_csv, newline='') as f:
        for row in csv.DictReader(f):
            expected_ids.append(row['point_id'])
    expected_set = set(expected_ids)
    if len(expected_set) != len(expected_ids):
        raise ValueError(f'Source CSV {points_csv} has duplicate point_id values')

    with open(pred_csv, newline='') as f:
        reader = csv.reader(f)
        header = next(reader, None)
        if header != ['point_id', 'he_x', 'he_y']:
            raise ValueError(f'Header must be exactly ["point_id", "he_x", "he_y"], got {header!r}')
        seen = set()
        n_rows = 0
        min_x = math.inf
        max_x = -math.inf
        min_y = math.inf
        max_y = -math.inf
        n_neg = 0
        for lineno, row in enumerate(reader, start=2):
            if len(row) != 3:
                raise ValueError(f'Line {lineno}: expected 3 columns, got {len(row)}')
            pid, hx_s, hy_s = row
            if not pid or not hx_s.strip() or not hy_s.strip():
                raise ValueError(f'Line {lineno}: empty value in {row!r}')
            if pid in seen:
                raise ValueError(f'Line {lineno}: duplicate point_id {pid!r}')
            if pid not in expected_set:
                raise ValueError(f'Line {lineno}: unexpected point_id {pid!r}')
            hx = float(hx_s)
            hy = float(hy_s)
            if not (math.isfinite(hx) and math.isfinite(hy)):
                raise ValueError(f'Line {lineno}: non-finite coordinate ({hx}, {hy})')
            seen.add(pid)
            n_rows += 1
            min_x = min(min_x, hx)
            max_x = max(max_x, hx)
            min_y = min(min_y, hy)
            max_y = max(max_y, hy)
            if hx < 0 or hy < 0:
                n_neg += 1

    missing = expected_set - seen
    if missing:
        raise ValueError(f'Missing {len(missing)} point_id values (first: {sorted(missing)[:5]})')

    return dict(
        valid=True,
        n_points=n_rows,
        min_he_x_um=round(min_x, 2),
        max_he_x_um=round(max_x, 2),
        min_he_y_um=round(min_y, 2),
        max_he_y_um=round(max_y, 2),
        n_negative_coords=n_neg,
    )


# ---------------------------------------------------------------------------
# Grand Challenge metrics.json ingestion & patient-level CIs
# ---------------------------------------------------------------------------

def parse_gc_metrics(metrics_json_path):
    """Parse ACROBAT Grand Challenge evaluation output `metrics.json`.

    Per `rantalainenGroup/ACROBAT/evaluation.py`, `df_agg` groups by `anon_id`
    (sorted ascending 0..99) and emits `p90-0` .. `p90-99`.
    """
    with open(metrics_json_path) as f:
        raw = json.load(f)
    per_case_p90 = {}
    for k, v in raw.items():
        if k.startswith('p90-'):
            idx_s = k.split('-', 1)[1]
            if idx_s.isdigit():
                per_case_p90[int(idx_s)] = float(v)
    return dict(
        medianp90s=float(raw['medianp90s']) if 'medianp90s' in raw else None,
        meanp90s=float(raw['meanp90s']) if 'meanp90s' in raw else None,
        meanofmeans=float(raw['meanofmeans']) if 'meanofmeans' in raw else None,
        per_case_p90=per_case_p90,
    )


def bootstrap_median_ci(values, n_boot=10000, seed=42):
    """Percentile 95% bootstrap CI for median across distinct patients."""
    arr = np.asarray([v for v in values if v is not None and np.isfinite(v)], dtype=np.float64)
    if arr.size == 0:
        return None, None, None
    med = float(np.median(arr))
    if arr.size < 2:
        return med, med, med
    rng = np.random.default_rng(seed)
    idx = rng.integers(0, arr.size, size=(n_boot, arr.size))
    boot = np.median(arr[idx], axis=1)
    lo, hi = np.percentile(boot, [2.5, 97.5])
    return med, float(lo), float(hi)


def summarize_group(records, p90_by_case=None, limit_um=ACROBAT_USABLE_LIMIT_P90_UM):
    """Summarize one group of ACROBAT records enforcing the >=15 patient rule."""
    n = len(records)
    n_patients = len({r['anon_id'] for r in records})
    too_few = n_patients < MIN_PATIENTS_FOR_SCORE
    ver = [r for r in records if r['status'] == 'verified']
    unver = [r for r in records if r['status'] == 'not_verified']
    ref = [r for r in records if r['status'] == 'refused']
    crash = [r for r in records if r['status'] not in ('verified', 'not_verified', 'refused')]
    warp_kept = [r for r in records if r.get('warp_kept') is True]

    reg_s = [r['reg_seconds'] for r in records if r.get('reg_seconds') is not None]
    wall_s = [r['seconds'] for r in records if r.get('seconds') is not None]
    rss = [r['peak_rss_mb'] for r in records if r.get('peak_rss_mb') is not None]
    folds = [r['fold_pct'] for r in records if r.get('fold_pct') is not None]
    area95 = [r['area_p95_pct'] for r in records if r.get('area_p95_pct') is not None]
    shear95 = [r['max_shear_p95'] for r in records if r.get('max_shear_p95') is not None]

    stated_ver = [float(r['stated_um']) for r in ver if r.get('stated_um') is not None]
    ref_lo, ref_hi = metrics.clopper_pearson(len(ref), n)['two_sided'] if n > 0 else (0.0, 0.0)

    out = dict(
        n_pairs=n,
        n_patients=n_patients,
        too_few_so_far=too_few,
        verified=len(ver),
        not_verified=len(unver),
        refused=len(ref),
        refused_ci_lo=round(100.0 * ref_lo, 1),
        refused_ci_hi=round(100.0 * ref_hi, 1),
        crashed=len(crash),
        warp_kept=len(warp_kept),
        ver_stated_min_um=round(min(stated_ver), 1) if stated_ver else None,
        ver_stated_med_um=round(float(np.median(stated_ver)), 1) if stated_ver else None,
        ver_stated_max_um=round(max(stated_ver), 1) if stated_ver else None,
        ver_stated_over80=sum(1 for x in stated_ver if x > 80.0),
        med_reg_s=round(float(np.median(reg_s)), 2) if reg_s else None,
        med_wall_s=round(float(np.median(wall_s)), 2) if wall_s else None,
        med_rss_mb=round(float(np.median(rss)), 1) if rss else None,
        max_rss_mb=round(float(np.max(rss)), 1) if rss else None,
        med_fold_pct=round(float(np.median(folds)), 4) if folds else None,
        max_fold_pct=round(float(np.max(folds)), 4) if folds else None,
        med_area_p95_pct=round(float(np.median(area95)), 2) if area95 else None,
        med_shear_p95=round(float(np.median(shear95)), 4) if shear95 else None,
        scored=False,
        med_p90_um=None,
        med_p90_ci_lo=None,
        med_p90_ci_hi=None,
        usable_n=None,
        usable_pct=None,
        usable_ci_lo=None,
        usable_ci_hi=None,
        verified_beyond_usable=None,
    )

    if p90_by_case:
        p90s = [p90_by_case[r['anon_id']] for r in records if r['anon_id'] in p90_by_case]
        if len(p90s) == n and n > 0:
            out['scored'] = True
            med, lo, hi = bootstrap_median_ci(p90s)
            out['med_p90_um'] = round(med, 2)
            out['med_p90_ci_lo'] = round(lo, 2)
            out['med_p90_ci_hi'] = round(hi, 2)
            usable = sum(1 for x in p90s if x <= limit_um)
            ulo, uhi = metrics.clopper_pearson(usable, n)['two_sided']
            out['usable_n'] = usable
            out['usable_pct'] = round(100.0 * usable / n, 1)
            out['usable_ci_lo'] = round(100.0 * ulo, 1)
            out['usable_ci_hi'] = round(100.0 * uhi, 1)
            out['verified_beyond_usable'] = sum(
                1 for r in ver if p90_by_case.get(r['anon_id'], math.inf) > limit_um
            )
    return out


def _load_runs(run_key):
    d = os.path.join(ROOT, 'v2-runs', run_key)
    if not os.path.isdir(d):
        return []
    recs = []
    for p in sorted(glob.glob(os.path.join(d, '*.json'))):
        with open(p) as f:
            recs.append(json.load(f))
    return recs


def build_acrobat_report(runs_by_method, gc_by_method=None):
    """Render concise plain-language ACROBAT validation report (organ/cancer/stain/scanner)."""
    gc_by_method = gc_by_method or {}
    any_scored = bool(gc_by_method)
    lines = [
        '# ACROBAT validation run — operational & distortion check (breast — primary breast cancer)'
        if not any_scored
        else '# ACROBAT validation benchmark (breast — primary breast cancer)',
        '',
        '- **Organ & cancer:** Breast — primary breast cancer (female surgical resections, routine diagnostic H&E to IHC: ER, PGR, HER2, Ki-67).',
        '- **Source & licence:** SND 2022-190-1 (`doi:10.48723/w728-p041`), `valid.zip` (`100` distinct patients, CC BY 4.0 open access).',
    ]
    if not any_scored:
        lines.append(
            '- **Not an accuracy score:** nothing is uploaded to the ACROBAT scoring site and H&E target landmarks are private, so this run reports **operational behaviour only** (verified, not verified, refused, error, timeout, Patina\'s own stated error estimate on verified pairs, tissue distortion, runtime, and memory on real tissue from 100 patients) — **none of these numbers measure alignment accuracy in µm**.'
        )
    else:
        lines.append(
            f'- **Usable limit & human floor:** `{ACROBAT_USABLE_LIMIT_P90_UM:.0f} µm` 90th-percentile error (region-level tumour/margin/ROI transfer; above `{ACROBAT_HUMAN_P90_UM:.1f} µm` human annotator p90 floor from Weitz et al. 2024).'
        )
    lines.extend([
        f'- **Sample-size rule:** strata with fewer than `{MIN_PATIENTS_FOR_SCORE}` distinct patients are marked `"too few so far"`.',
        '- **Status note:** verified and not-verified pairs are reported separately (never added into one "aligned" total), because unverified pairs have not been checked. VALIS has no verification check of its own, so every alignment it returns is counted under `Not verified` ("returned an alignment, no check of its own"), not as a failure.',
        '',
        '## 1. Overall summary (100 primary breast cancer patients)',
        '',
    ])
    if any_scored:
        lines.extend([
            '| Method | N | Verified | Stated err on verified (µm, est. not measured) | Not verified (VALIS: no self-check) | Refused (95% CI) | Error | Timeout | Warp kept | Med p90 (µm, 95% CI) | Usable ≤100 µm p90 (95% CI) | Verified >100 µm | Med fold% / max | Med reg s | Med / max RSS (MB) |',
            '|---|---:|---:|---|---:|---|---:|---:|---:|---|---|---:|---|---:|---|',
        ])
    else:
        lines.extend([
            '| Method | N | Verified | Stated err on verified (µm, est. not measured) | Not verified (VALIS: no self-check) | Refused (95% CI) | Error | Timeout | Warp kept | Med fold% / max | Med reg s | Med wall s | Med / max RSS (MB) |',
            '|---|---:|---:|---|---:|---|---:|---:|---:|---|---:|---:|---|',
        ])

    for label, recs in runs_by_method.items():
        if not recs:
            continue
        p90_map = gc_by_method.get(label, {}).get('per_case_p90')
        s = summarize_group(recs, p90_by_case=p90_map)
        n_err = sum(1 for r in recs if r['status'] in ('error_internal', 'oom'))
        n_to = sum(1 for r in recs if r['status'] == 'timeout')
        fold_str = f"{s['med_fold_pct']:.2f}% / {s['max_fold_pct']:.2f}%" if s['med_fold_pct'] is not None else '—'
        reg_str = f"{s['med_reg_s']:.1f}" if s['med_reg_s'] is not None else '—'
        wall_str = f"{s['med_wall_s']:.1f}" if s['med_wall_s'] is not None else '—'
        rss_str = f"{s['med_rss_mb']:.0f} / {s['max_rss_mb']:.0f}" if s['med_rss_mb'] is not None else '—'
        ref_str = f"{s['refused']}/{s['n_pairs']} ({s['refused_ci_lo']:.1f}–{s['refused_ci_hi']:.1f}%)"
        if s['ver_stated_min_um'] is not None:
            st_str = f"{s['ver_stated_min_um']:.0f}–{s['ver_stated_max_um']:.0f} (med {s['ver_stated_med_um']:.0f}; {s['ver_stated_over80']} >80)"
        else:
            st_str = '—'
        if any_scored:
            if s['scored']:
                p90_str = f"{s['med_p90_um']:.1f} [{s['med_p90_ci_lo']:.1f}, {s['med_p90_ci_hi']:.1f}]"
                use_str = f"{s['usable_n']}/{s['n_pairs']} ({s['usable_pct']:.1f}%, [{s['usable_ci_lo']:.1f}%, {s['usable_ci_hi']:.1f}%])"
                vbad = f"{s['verified_beyond_usable']}/{s['verified']}"
            else:
                p90_str = 'not scored'
                use_str = 'not scored'
                vbad = 'not scored'
            lines.append(
                f"| {label} | {s['n_pairs']} | {s['verified']} | {st_str} | {s['not_verified']} | {ref_str} | {n_err} | {n_to} | {s['warp_kept']} | {p90_str} | {use_str} | {vbad} | {fold_str} | {reg_str} | {rss_str} |"
            )
        else:
            lines.append(
                f"| {label} | {s['n_pairs']} | {s['verified']} | {st_str} | {s['not_verified']} | {ref_str} | {n_err} | {n_to} | {s['warp_kept']} | {fold_str} | {reg_str} | {wall_str} | {rss_str} |"
            )

    # Breakdown by IHC stain and by Hamamatsu scanner model for every completed method
    for title, field in (
        ('## 2. Breakdown by IHC stain (within ACROBAT breast cancer)', 'stain_moving'),
        ('## 3. Breakdown by scanner model (Hamamatsu NanoZoomer)', 'scanner_model'),
    ):
        lines.extend(['', title, ''])
        if any_scored:
            lines.append('| Method | Stratum | Patients | Status note | Verified | Not verified | Refused (95% CI) | Failed | Med p90 (µm) | Usable ≤100 µm | Med fold% |')
            lines.append('|---|---|---:|---|---:|---:|---|---:|---|---|---:|')
        else:
            lines.append('| Method | Stratum | Patients | Status note | Verified | Not verified | Refused (95% CI) | Failed | Med fold% | Med reg s |')
            lines.append('|---|---|---:|---|---:|---:|---|---:|---:|---:|')
        for label, recs in runs_by_method.items():
            if not recs:
                continue
            p90_map = gc_by_method.get(label, {}).get('per_case_p90')
            vals = sorted({r[field] for r in recs})
            for v in vals:
                sub = [r for r in recs if r[field] == v]
                s = summarize_group(sub, p90_by_case=p90_map)
                note = 'too few so far' if s['too_few_so_far'] else 'ok'
                fold_str = f"{s['med_fold_pct']:.2f}%" if s['med_fold_pct'] is not None else '—'
                reg_str = f"{s['med_reg_s']:.1f}" if s['med_reg_s'] is not None else '—'
                ref_str = f"{s['refused']}/{s['n_pairs']} ({s['refused_ci_lo']:.1f}–{s['refused_ci_hi']:.1f}%)"
                if any_scored:
                    if s['scored'] and not s['too_few_so_far']:
                        p90_str = f"{s['med_p90_um']:.1f} [{s['med_p90_ci_lo']:.1f}, {s['med_p90_ci_hi']:.1f}]"
                        use_str = f"{s['usable_n']}/{s['n_pairs']} ({s['usable_pct']:.1f}%)"
                    elif s['scored']:
                        p90_str = f"{s['med_p90_um']:.1f} (too few so far)"
                        use_str = f"{s['usable_n']}/{s['n_pairs']} (too few so far)"
                    else:
                        p90_str = 'not scored'
                        use_str = 'not scored'
                    lines.append(
                        f"| {label} | {v} | {s['n_patients']} | {note} | {s['verified']} | {s['not_verified']} | {ref_str} | {s['crashed']} | {p90_str} | {use_str} | {fold_str} |"
                    )
                else:
                    lines.append(
                        f"| {label} | {v} | {s['n_patients']} | {note} | {s['verified']} | {s['not_verified']} | {ref_str} | {s['crashed']} | {fold_str} | {reg_str} |"
                    )
        if field == 'scanner_model':
            # Also report pooled NanoZoomer XR (C12000-02 + C12000-22) vs S360 (C13220) counts & 95% CIs
            pat_nr = runs_by_method.get('Patina non-rigid') or []
            if pat_nr:
                xr = [r for r in pat_nr if r['scanner_model'] in ('C12000-02', 'C12000-22')]
                s360 = [r for r in pat_nr if r['scanner_model'] == 'C13220']
                if xr and s360:
                    sx = summarize_group(xr)
                    ss = summarize_group(s360)
                    lines.extend([
                        '',
                        f"- **Scanner refusal counts (Patina):** `{sx['refused']} of {sx['n_pairs']}` "
                        f"({100.0 * sx['refused'] / sx['n_pairs']:.1f}%, 95% CI {sx['refused_ci_lo']:.1f}%–{sx['refused_ci_hi']:.1f}%) "
                        f"on NanoZoomer XR (`C12000-02` / `C12000-22`) and `{ss['refused']} of {ss['n_pairs']}` "
                        f"({100.0 * ss['refused'] / ss['n_pairs']:.1f}%, 95% CI {ss['refused_ci_lo']:.1f}%–{ss['refused_ci_hi']:.1f}%) "
                        f"on NanoZoomer S360 (`C13220`).",
                    ])

    # Failure details (errors / OOM / timeouts)
    fail_rows = []
    for label, recs in runs_by_method.items():
        for r in recs:
            if r['status'] not in ('verified', 'not_verified', 'refused'):
                if r['status'] == 'timeout':
                    msg = f"timed out after {r.get('seconds')}s (peak RSS {r.get('peak_rss_mb')} MB)"
                else:
                    msg = (r.get('error_msg') or '').splitlines()[0].strip()[:120]
                fail_rows.append((label, r['id'], r['stain_moving'], r['scanner_model'], r['status'], r.get('seconds'), r.get('peak_rss_mb'), msg))
    if fail_rows:
        lines.extend([
            '',
            '## 4. Errors and timeouts',
            '',
            '| Method | Pair | Stain | Scanner | Status | Wall s | Peak RSS (MB) | Summary |',
            '|---|---|---|---|---|---:|---:|---|',
        ])
        for label, pid, stain, sc, st, sec, rss_mb, msg in fail_rows:
            lines.append(f"| {label} | {pid} | {stain} | {sc} | {st} | {sec} | {rss_mb} | {msg} |")

    return '\n'.join(lines) + '\n'


def export_pairs_csv(run_keys, out_csv):
    """Export per-pair operational & distortion CSV (no landmark coordinates)."""
    cols = [
        'pair_id', 'anon_id', 'organ', 'cancer', 'label_source',
        'stain_fixed', 'stain_moving', 'scanner_model', 'mpp_he', 'mpp_ihc',
        'tool', 'stage', 'patina_commit', 'status', 'has_transform',
        'transform_kind', 'warp_kept', 'stated_um', 'stated_p90_um',
        'places_checked', 'places_matched', 'inliers',
        'fold_pct', 'area_p95_pct', 'max_shear_p95', 'valid_grid_nodes',
        'reg_seconds', 'seconds', 'peak_rss_mb', 'error_msg',
    ]
    rows = []
    for key in run_keys:
        for r in _load_runs(key):
            row = {c: r.get(c, '') for c in cols}
            row['pair_id'] = r['id']
            if row['error_msg']:
                row['error_msg'] = str(row['error_msg']).splitlines()[0].strip()[:160]
            rows.append(row)
    os.makedirs(os.path.dirname(os.path.abspath(out_csv)), exist_ok=True)
    with open(out_csv, 'w', newline='') as f:
        w = csv.DictWriter(f, fieldnames=cols)
        w.writeheader()
        w.writerows(rows)
    return len(rows)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest='cmd', required=True)

    p_unit = sub.add_parser('plot-unit-check')
    p_unit.add_argument('points_csv')
    p_unit.add_argument('case_id', type=int)
    p_unit.add_argument('out_png')

    p_val = sub.add_parser('validate-csv')
    p_val.add_argument('points_csv')
    p_val.add_argument('pred_csv')

    p_rep = sub.add_parser('report')
    p_rep.add_argument('--patina-nr-gc')
    p_rep.add_argument('--patina-sim-gc')
    p_rep.add_argument('--valis-nr-gc')
    p_rep.add_argument('--valis-rigid-gc')
    p_rep.add_argument('--out')

    p_csv = sub.add_parser('export-pairs-csv')
    p_csv.add_argument('--out', required=True)
    p_csv.add_argument('run_keys', nargs='+')

    args = ap.parse_args(argv)
    if args.cmd == 'plot-unit-check':
        plot_unit_check(args.points_csv, args.case_id, args.out_png)
    elif args.cmd == 'validate-csv':
        res = validate_prediction_csv(args.points_csv, args.pred_csv)
        print(json.dumps(res, indent=2))
    elif args.cmd == 'export-pairs-csv':
        n = export_pairs_csv(args.run_keys, args.out)
        print(f'Wrote {n} rows to {args.out}')
    elif args.cmd == 'report':
        runs = {
            'Patina similarity': _load_runs('acrobat-patina-similarity'),
            'Patina non-rigid': _load_runs('acrobat-patina-non_rigid'),
            'VALIS default rigid': _load_runs('acrobat-valis-default-rigid'),
            'VALIS default non-rigid': _load_runs('acrobat-valis-default-non_rigid'),
        }
        gc = {}
        for label, path in (
            ('Patina non-rigid', args.patina_nr_gc),
            ('Patina similarity', args.patina_sim_gc),
            ('VALIS default non-rigid', args.valis_nr_gc),
            ('VALIS default rigid', args.valis_rigid_gc),
        ):
            if path:
                gc[label] = parse_gc_metrics(path)
        md = build_acrobat_report(runs, gc)
        if args.out:
            os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
            with open(args.out, 'w') as f:
                f.write(md)
            print(f'Wrote {args.out}')
        else:
            print(md)


if __name__ == '__main__':
    main()
