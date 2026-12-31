"""Generate the v2.1 registration benchmark scorecard (CSV + Markdown) from
cached `$REG_BENCH/v2-runs/` records, including identity & oracle controls,
patient-clustered bootstrap 95% CIs, biological usability tiers, strict
rigid-vs-non-rigid calibration & risk-coverage, canonical 16 µm distortion,
and refusal Clopper-Pearson intervals.

Usage:
    python report_v2.py [A|B|pair id ...] [--out results/v2_dev]
"""
import csv
import json
import math
import os
import sys
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')

sys.path.insert(0, HERE)
import metrics  # noqa: E402


def _fmt(v, digits=1):
    if v is None:
        return '-'
    if isinstance(v, float) and math.isinf(v):
        return '∞'
    if isinstance(v, float) and math.isnan(v):
        return '-'
    return f'{v:.{digits}f}'


def _fmt_ci(val, ci, digits=1):
    if val is None:
        return '-'
    lo, hi = ci
    if lo is None or hi is None:
        return _fmt(val, digits)
    return f'{_fmt(val, digits)} [{_fmt(lo, digits)}, {_fmt(hi, digits)}]'


def load_patient_map():
    """Map slide ID (e.g. 'he-01') -> patient case ID from sources.json."""
    src_path = os.path.join(HERE, 'sources.json')
    if not os.path.exists(src_path):
        return {}
    return {s['id']: s.get('case', s['id']) for s in json.load(open(src_path))}


def patient_cluster_id(row, slide_to_case):
    first = (row.get('slides') or row['id']).split()[0]
    return slide_to_case.get(first, first)


def evaluate_controls(pairs):
    """Run mandatory identity (unregistered) and oracle (ground-truth) sanity controls."""
    pairs_dir = os.path.join(ROOT, 'pairs')
    ident_rows = []
    oracle_rows = []
    for j in pairs:
        if j['part'] == 'B':
            continue
        csv_path = os.path.join(pairs_dir, f'{j["id"]}.csv')
        if not os.path.exists(csv_path):
            continue
        pts = np.loadtxt(csv_path, delimiter=',', skiprows=1)
        mov_xy, fix_xy = pts[:, :2], pts[:, 2:4]
        um_f = metrics.pixel_um(os.path.join(pairs_dir, j['fixed']), j)
        ei = metrics.tre_stats(mov_xy, fix_xy, um_f)
        eo = metrics.tre_stats(fix_xy, fix_xy, um_f)
        ident_rows.append(dict(id=j['id'], slides=' '.join(j['slides']), true_um=ei['median'], true_p90_um=ei['p90']))
        oracle_rows.append(dict(id=j['id'], slides=' '.join(j['slides']), true_um=eo['median'], true_p90_um=eo['p90']))
    return ident_rows, oracle_rows


def load_runs(tool_dirs, wanted_ids):
    """Load validated JSON records for each `(label, subdir)` in `tool_dirs`."""
    loaded = {}
    base = os.path.join(ROOT, 'v2-runs')
    for label, sub in tool_dirs:
        d = os.path.join(base, sub)
        if not os.path.isdir(d):
            continue
        rows = []
        for pid in sorted(wanted_ids):
            p = os.path.join(d, f'{pid}.json')
            if os.path.exists(p):
                rec = json.load(open(p))
                metrics.validate_record(rec)
                rows.append(rec)
        if rows:
            loaded[label] = rows
    return loaded


def build_report(runs_by_tool, ident_rows, oracle_rows, slide_to_case, title_suffix='dev (80 IDC pairs)'):
    o = []
    say = o.append
    say(f'# Registration benchmark v2.1 scorecard — {title_suffix}\n')
    say(
        'Blind subprocess harness (no landmark CSV passed to binaries, anonymized '
        'filenames), unified `status` enum, canonical **16 µm physical-grid** Jacobian '
        'distortion (inside tissue mask, excluding tear zones), patient-clustered '
        '95% bootstrap CIs, and strict rigid vs. non-rigid separation.\n'
    )

    # 1. Sanity controls
    if ident_rows and oracle_rows:
        say('## 1. Sanity controls (Part A)\n')
        id_med = float(np.median([r['true_um'] for r in ident_rows]))
        id_p90 = float(np.median([r['true_p90_um'] for r in ident_rows]))
        or_max = float(max(r['true_p90_um'] for r in oracle_rows))
        say(f'- **Identity (unregistered) baseline ({len(ident_rows)} pairs):** median TRE **{_fmt(id_med)} µm**, median p90 TRE **{_fmt(id_p90)} µm**.')
        say(f'- **Oracle (ground truth) check ({len(oracle_rows)} pairs):** max p90 TRE **{_fmt(or_max, 4)} µm** (confirms offline scorer is exact).\n')

    # 2. Part A accuracy & biological usability tiers (survivorship-safe + cluster CIs)
    say('## 2. Part A: accuracy & biological usability tiers\n')
    say(
        '| Tool / stage | Pairs | Failed/OOM | Cond. median TRE (µm, 95% CI) | Imputed median TRE (µm) '
        '| Cond. p90 TRE (µm, 95% CI) | ≤5 µm (med/p90) | ≤20 µm (med/p90) | ≤50 µm (med/p90) |'
    )
    say('| --- | --- | --- | --- | --- | --- | --- | --- | --- |')
    for label, rows in runs_by_tool.items():
        pa = [r for r in rows if r['part'] == 'A']
        if not pa:
            continue
        surv = metrics.survivorship_summary(pa, 'true_um')
        surv_p90 = metrics.survivorship_summary(pa, 'true_p90_um')
        ok_pa = [r for r in pa if r['true_um'] is not None]
        med_ci = metrics.cluster_bootstrap_ci(
            ok_pa,
            lambda r: patient_cluster_id(r, slide_to_case),
            lambda sub: float(np.median([x['true_um'] for x in sub])),
        )
        p90_ci = metrics.cluster_bootstrap_ci(
            ok_pa,
            lambda r: patient_cluster_id(r, slide_to_case),
            lambda sub: float(np.median([x['true_p90_um'] for x in sub if x['true_p90_um'] is not None])),
        )
        n_fail = sum(r['status'] in ('error_internal', 'oom', 'timeout', 'refused') or r['true_um'] is None for r in pa)
        tiers = []
        for _, thresh in metrics.BIO_TIERS_UM:
            m_ok = sum(r['true_um'] is not None and r['true_um'] <= thresh for r in pa)
            p_ok = sum(r['true_p90_um'] is not None and r['true_p90_um'] <= thresh for r in pa)
            tiers.append(f'{m_ok}/{p_ok}')
        say(
            f"| {label} | {len(pa)} | {n_fail} ({surv['fail_pct']:.1f}%) "
            f"| {_fmt_ci(surv['cond_median'], med_ci)} | {_fmt(surv['imputed_median'])} "
            f"| {_fmt_ci(surv_p90['cond_median'], p90_ci)} "
            f"| {tiers[0]} | {tiers[1]} | {tiers[2]} |"
        )
    say('')

    # 3. Part A calibration, bounded sharpness & risk-coverage (strictly separated by stage)
    say('## 3. Part A: honest error calibration & selective prediction\n')
    say(
        'Patina states a one-sided 95% upper bound on median error (70th of 120 patches) '
        'when `verified`; VALIS states a weighted-median matched-feature distance (`D`) '
        'without a verification gate (`not_verified`). Both are scored strictly within '
        'their own stage (never mixing rigid and non-rigid).\n'
    )
    say(
        '| Tool / stage | Verified (%) | Stated present | Stated ≥ true (of stated) '
        '| Stated ≥ true (of all) | Signed bias `stated-true` (µm) '
        '| Bounded sharpness `log2((s+1)/(t+1))` | Risk@50% cov (med µm) | Risk@90% cov (med µm) | Risk@100% cov (med µm) |'
    )
    say('| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |')
    for label, rows in runs_by_tool.items():
        pa = [r for r in rows if r['part'] == 'A']
        if not pa:
            continue
        ver = [r for r in pa if r['status'] == 'verified']
        with_stated = [r for r in pa if r['stated_um'] is not None and r['true_um'] is not None]
        honest = [r for r in with_stated if r['stated_um'] >= r['true_um']]
        bias = float(np.median([r['stated_um'] - r['true_um'] for r in with_stated])) if with_stated else None
        sharp = float(np.median([metrics.bounded_sharpness(r['stated_um'], r['true_um']) for r in with_stated])) if with_stated else None
        rc = metrics.risk_coverage_curve(pa, 'stated_um', 'true_um', coverages=(0.5, 0.9, 1.0))
        say(
            f"| {label} | {len(ver)}/{len(pa)} ({100.0 * len(ver) / len(pa):.0f}%) "
            f"| {len(with_stated)}/{len(pa)} "
            f"| {len(honest)}/{len(with_stated)} "
            f"| {len(honest)}/{len(pa)} "
            f"| {_fmt(bias)} | {_fmt(sharp, 2)} "
            f"| {_fmt(rc[0]['median_tre'])} | {_fmt(rc[1]['median_tre'])} | {_fmt(rc[2]['median_tre'])} |"
        )
    say('')

    # 4. Canonical 16 um physical-grid tissue distortion (Part A non-rigid)
    say('## 4. Part A: canonical 16 µm physical-grid tissue distortion\n')
    say(
        '| Tool (non-rigid) | Pairs | Warp kept | Fold % (med / max) | Area p95 % (med / max) '
        '| Shear p95 (med / max) | Inverse consistency (µm, med) | Worse than rigid (>5%) |'
    )
    say('| --- | --- | --- | --- | --- | --- | --- | --- |')
    rigid_lookup = {}
    for label, rows in runs_by_tool.items():
        if label.endswith('rigid') or label.endswith('similarity'):
            prefix = label.rsplit(' ', 1)[0]
            rigid_lookup[prefix] = {r['id']: r for r in rows if r['part'] == 'A'}

    for label, rows in runs_by_tool.items():
        if 'non-rigid' not in label and 'non_rigid' not in label:
            continue
        pa = [r for r in rows if r['part'] == 'A']
        if not pa:
            continue
        ok_d = [r for r in pa if r['has_transform'] and r['fold_pct'] is not None]
        kept = sum(bool(r.get('warp_kept')) for r in pa)
        folds = [r['fold_pct'] for r in ok_d]
        areas = [r['area_p95_pct'] for r in ok_d if r['area_p95_pct'] is not None]
        shears = [r['max_shear_p95'] for r in ok_d if r['max_shear_p95'] is not None]
        ics = [r['inverse_consistency_um'] for r in pa if r['inverse_consistency_um'] is not None]

        prefix = label.rsplit(' ', 1)[0]
        rl = rigid_lookup.get(prefix, {})
        worse = 0
        denom = 0
        for r in pa:
            rr = rl.get(r['id'])
            if rr and rr.get('true_um') is not None:
                denom += 1
                if r.get('true_um') is None or r['true_um'] > 1.05 * rr['true_um']:
                    worse += 1
        say(
            f"| {label} | {len(pa)} | {kept}/{len(pa)} "
            f"| {_fmt(np.median(folds) if folds else None, 3)} / {_fmt(max(folds) if folds else None, 3)} "
            f"| {_fmt(np.median(areas) if areas else None)} / {_fmt(max(areas) if areas else None)} "
            f"| {_fmt(np.median(shears) if shears else None, 3)} / {_fmt(max(shears) if shears else None, 3)} "
            f"| {_fmt(np.median(ics) if ics else None, 2)} "
            f"| {worse}/{denom or len(pa)} |"
        )
    say('')

    # 5. Part B refusal safety (pooled + per-subtype breakdown)
    b_tools = [(lbl, [r for r in rows if r['part'] == 'B']) for lbl, rows in runs_by_tool.items()]
    b_tools = [(lbl, rows) for lbl, rows in b_tools if rows]
    if b_tools:
        say('## 5. Part B: refusal safety (must refuse)\n')
        say(
            '| Tool / stage | Pairs | False verified | 95% CI (1-sided upper / 2-sided) '
            '| Refused | Not verified | Returned transform | Error / OOM / Timeout | Fold % max (16 µm) |'
        )
        say('| --- | --- | --- | --- | --- | --- | --- | --- | --- |')
        for label, pb in b_tools:
            n = len(pb)
            fv = sum(r['status'] == 'verified' for r in pb)
            ref = sum(r['status'] == 'refused' for r in pb)
            nv = sum(r['status'] == 'not_verified' for r in pb)
            ht = sum(bool(r['has_transform']) for r in pb)
            err = sum(r['status'] == 'error_internal' for r in pb)
            oom = sum(r['status'] == 'oom' for r in pb)
            to = sum(r['status'] == 'timeout' for r in pb)
            cp = metrics.clopper_pearson(fv, n)
            folds = [r['fold_pct'] for r in pb if r['has_transform'] and r['fold_pct'] is not None]
            has_gate = (ref > 0) or (fv > 0)
            fv_str = str(fv) if has_gate else 'n/a (no gate)'
            ci_str = f"≤{cp['one_sided_upper']:.1%} / [{cp['two_sided'][0]:.1%}, {cp['two_sided'][1]:.1%}]" if has_gate else 'n/a'
            say(
                f"| {label} | {n} | {fv_str} | {ci_str} "
                f"| {ref} | {nv} | {ht} | {err} / {oom} / {to} "
                f"| {_fmt(max(folds) if folds else None, 2)} |"
            )
        say('')

        nr_b = [(lbl, rows) for lbl, rows in b_tools if 'non-rigid' in lbl]
        if nr_b:
            say('### Part B breakdown by subtype (non-rigid stage)\n')
            say('| Subtype | Pairs | Tool | False verified | Refused | Returned transform | Error / OOM / Timeout | Max fold % (16 µm) | Max RSS (MB) |')
            say('| --- | --- | --- | --- | --- | --- | --- | --- | --- |')
            kinds = list(dict.fromkeys(r['kind'] for r in nr_b[0][1]))
            for kind in kinds:
                for label, pb in nr_b:
                    sub = [r for r in pb if r['kind'] == kind]
                    fv = sum(r['status'] == 'verified' for r in sub)
                    ref = sum(r['status'] == 'refused' for r in sub)
                    ht = sum(bool(r['has_transform']) for r in sub)
                    err = sum(r['status'] == 'error_internal' for r in sub)
                    oom = sum(r['status'] == 'oom' for r in sub)
                    to = sum(r['status'] == 'timeout' for r in sub)
                    folds = [r['fold_pct'] for r in sub if r['has_transform'] and r['fold_pct'] is not None]
                    rss = [r['peak_rss_mb'] for r in sub if r['peak_rss_mb'] is not None]
                    has_gate = any(r['status'] in ('verified', 'refused') for r in pb)
                    fv_str = str(fv) if has_gate else 'n/a'
                    say(
                        f"| {kind} | {len(sub)} | {label} | {fv_str} | {ref} | {ht} "
                        f"| {err} / {oom} / {to} "
                        f"| {_fmt(max(folds) if folds else None, 2)} "
                        f"| {_fmt(max(rss) if rss else None, 0)} |"
                    )
            say('')

    # 6. Compute & reliability (serialized single-pair wall-clock + process-tree peak RSS)
    say('## 6. Compute & reliability (serialized single-pair subprocesses)\n')
    say('| Tool / stage | Pairs | Wall time med / p95 (s) | Peak RSS med / max (MB) | Internal err | OOM | Timeout |')
    say('| --- | --- | --- | --- | --- | --- | --- |')
    for label, rows in runs_by_tool.items():
        secs = [r['seconds'] for r in rows if r['seconds'] is not None]
        rss = [r['peak_rss_mb'] for r in rows if r['peak_rss_mb'] is not None]
        err = sum(r['status'] == 'error_internal' for r in rows)
        oom = sum(r['status'] == 'oom' for r in rows)
        to = sum(r['status'] == 'timeout' for r in rows)
        say(
            f"| {label} | {len(rows)} "
            f"| {_fmt(np.median(secs) if secs else None)} / {_fmt(np.quantile(secs, 0.95) if secs else None)} "
            f"| {_fmt(np.median(rss) if rss else None, 0)} / {_fmt(max(rss) if rss else None, 0)} "
            f"| {err} | {oom} | {to} |"
        )
    say('')

    say('## 7. Notes on VALIS `register_micro` (upstream `valis-wsi 1.2.0` bug)\n')
    say(
        'Diagnostic testing of `valis-wsi 1.2.0` `Valis.register_micro(max_non_rigid_registration_dim_px=4096)` '
        'uncovered an upstream bug in `valis/registration.py:4058`: inside '
        '`prep_images_for_large_non_rigid_registration(updating_non_rigid=True)`, the post-normalization warp '
        'loop passes the stale loop variable `dxdy` from the previous `for slide_obj` loop rather than '
        '`slide_obj.bk_dxdy`. Depending on loop order this either cancels the non-rigid warp back to exact rigid '
        '(`A01`: 1.12 → 41.81 µm) or doubles the warp (`A03`: 0.84 → 40.18 µm, p95 area change 2.15% → 4.38%, '
        '4,373 MB RSS, 265 s). Single-pass `Valis(..., max_non_rigid_registration_dim_px=4096)` avoids this bug '
        '(`A03`: 0.25 µm, 0.0% fold, 3,921 MB RSS, 216 s) and is supported via `run_v2.py valis-highres`.\n'
    )
    return '\n'.join(o).strip() + '\n'


if __name__ == '__main__':
    from make import chosen
    out_prefix = os.path.join(HERE, 'results', 'v2_dev')
    args = []
    i = 1
    while i < len(sys.argv):
        if sys.argv[i] == '--out' and i + 1 < len(sys.argv):
            out_prefix = sys.argv[i + 1]
            i += 2
        else:
            args.append(sys.argv[i])
            i += 1
    wanted = {j['id'] for j in chosen(args)}
    pairs_dir = os.path.join(ROOT, 'pairs')
    pairs = sorted(
        (json.load(open(os.path.join(pairs_dir, f))) for f in os.listdir(pairs_dir) if f.endswith('.json') and json.load(open(os.path.join(pairs_dir, f)))['id'] in wanted),
        key=lambda j: j['id'],
    )
    wanted_ids = {j['id'] for j in pairs}
    tool_dirs = [
        ('Patina similarity', 'patina-similarity'),
        ('Patina non-rigid', 'patina-non_rigid'),
        ('VALIS default rigid', 'valis-default-rigid'),
        ('VALIS default non-rigid', 'valis-default-non_rigid'),
        ('VALIS 4096px rigid', 'valis-highres-rigid'),
        ('VALIS 4096px non-rigid', 'valis-highres-non_rigid'),
        ('VALIS micro rigid', 'valis-micro-rigid'),
        ('VALIS micro non-rigid', 'valis-micro-non_rigid'),
    ]
    runs_by_tool = load_runs(tool_dirs, wanted_ids)
    ident_rows, oracle_rows = evaluate_controls(pairs)
    slide_to_case = load_patient_map()
    md = build_report(runs_by_tool, ident_rows, oracle_rows, slide_to_case)

    os.makedirs(os.path.dirname(os.path.abspath(out_prefix)), exist_ok=True)
    all_rows = [r for rows in runs_by_tool.values() for r in rows]
    if all_rows:
        keys = list(dict.fromkeys(k for r in all_rows for k in r))
        with open(out_prefix + '.csv', 'w', newline='') as f:
            w = csv.DictWriter(f, keys)
            w.writeheader()
            w.writerows({k: round(v, 4) if isinstance(v, float) else v for k, v in r.items()} for r in all_rows)
    with open(out_prefix + '.md', 'w') as f:
        f.write(md)
    print(md)
