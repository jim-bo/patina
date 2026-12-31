"""Generate the v2.1 registration harness verification report (CSV + Markdown)
from cached `$REG_BENCH/v2-runs/` records, optional provenance/cross-check
metadata (`<out>_meta.json`), and optional uncached repeatability runs
(`<out>_repeat.csv`).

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
PLAIN_KINDS = {'turned', 'other pixel size'}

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


def evaluate_identity_control(pairs):
    """Run unregistered identity baseline across Part A pairs."""
    pairs_dir = os.path.join(ROOT, 'pairs')
    ident_rows = []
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
        ident_rows.append(dict(id=j['id'], slides=' '.join(j['slides']), true_um=ei['median'], true_p90_um=ei['p90']))
    return ident_rows


def evaluate_known_transform_oracle():
    """Verify offline scorer (`patina_forward`, `patina_inverse`, `tre_stats`,
    and `canonical_distortion`) against a synthetic non-trivial affine + warp
    transform whose analytic inverse is known.
    """
    rng = np.random.default_rng(20261231)
    # 12x12 smooth sinusoidal displacement field over a 1100x1100 px domain.
    cols, rows = 12, 12
    spacing = 100.0
    gx, gy = np.meshgrid(np.arange(cols) * spacing, np.arange(rows) * spacing)
    dx = 4.5 * np.sin(gx / 250.0) * np.cos(gy / 300.0)
    dy = -3.5 * np.cos(gx / 280.0) * np.sin(gy / 240.0)
    theta = math.radians(23.0)
    scale = 1.04
    c, s = scale * math.cos(theta), scale * math.sin(theta)
    warp_tf = dict(
        kind='warp',
        affine=[c, -s, 145.0, s, c, -60.0],
        field=dict(
            cols=cols,
            rows=rows,
            origin=[0.0, 0.0],
            spacing=[spacing, spacing],
            dx=dx.ravel().tolist(),
            dy=dy.ravel().tolist(),
        ),
    )
    fix_xy = rng.uniform(150.0, 950.0, size=(300, 2))
    mov_xy = metrics.patina_inverse(warp_tf, fix_xy)
    pred_xy = metrics.patina_forward(warp_tf, mov_xy)
    um_f = 2.0
    tre = metrics.tre_stats(pred_xy, fix_xy, um_f)
    rt = metrics.patina_inverse(warp_tf, pred_xy)
    ic_um = metrics.inverse_consistency_um(pred_xy, rt, mov_xy, um_f)

    # Also verify canonical_distortion recovers an exact 10% linear x-stretch.
    dist = metrics.canonical_distortion(
        lambda q: np.stack([0.10 * q[..., 0], np.zeros_like(q[..., 1])], axis=-1),
        (512, 512),
        um_f,
        tissue_mask_1_8=np.ones((64, 64), dtype=bool),
    )
    return dict(
        n_points=len(fix_xy),
        max_tre_um=tre['max'],
        inverse_consistency_um=ic_um,
        stretch_area_p95_pct=dist['area_p95_pct'],
        stretch_fold_pct=dist['fold_pct'],
    )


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


def load_repeat_csv(path):
    """Load optional uncached repeatability CSV written by `run_v2.py repeat`."""
    if not path or not os.path.exists(path):
        return []
    rows = []
    with open(path, newline='') as f:
        for r in csv.DictReader(f):
            out = dict(r)
            for k in ('repeat',):
                if out.get(k) not in (None, ''):
                    out[k] = int(out[k])
            for k in ('true_um', 'true_p90_um', 'stated_um', 'fold_pct', 'reg_seconds', 'wall_seconds', 'peak_rss_mb'):
                v = out.get(k)
                out[k] = float(v) if v not in (None, '') else None
            rows.append(out)
    return rows


def _fmt_mem(meta):
    if not meta:
        return None
    ram = meta.get('ram_gib')
    swap = meta.get('swap_gib')
    if ram is None:
        return None
    if swap is not None:
        return f'{ram} GiB RAM + {swap} GiB swap'
    return f'{ram} GiB RAM'


def build_report(
    runs_by_tool,
    ident_rows,
    oracle_check,
    slide_to_case,
    title_suffix='dev (80 synthetic IDC pairs)',
    meta=None,
    repeat_rows=None,
):
    o = []
    say = o.append
    say(f'# Registration harness verification — {title_suffix}\n')
    say(
        '> **Scope:** This is a **harness verification check** on the 80 synthetic `dev` pairs '
        '(same-slide synthetic transforms and clear mismatches), **not** a quotable benchmark claim. '
        'Benchmark claims belong on real neighbouring sections; see '
        '[`planning/designs/registration-benchmark-v2.md`](../../planning/designs/registration-benchmark-v2.md).\n'
    )
    say(
        '![Alignment error by setting: planned real sections and synthetic dev check.](v2_dev/figure.svg)\n'
    )
    say(
        '*Figure shows the final non-rigid result (dot = median, thin line = 90th percentile). '
        'At the rigid step, Patina verified 9 of 39 synthetic Part A pairs with a 90th-percentile error '
        'over 25 µm (including all 4 verified torn slides, and 6 of 39 with median over 25 µm). '
        'All synthetic rows have 5 patients ("too few so far" under the 15-patient rule).*\n'
    )
    say(
        'Hand-over data files (plain CSV/JSON + rule-selected swipe examples): '
        '[`v2_dev/settings.csv`](v2_dev/settings.csv), [`v2_dev/pairs.csv`](v2_dev/pairs.csv), '
        '[`v2_dev/run.json`](v2_dev/run.json), and [`v2_dev/examples/`](v2_dev/examples/).\n'
    )
    say(
        'Blind subprocess harness (no landmark CSV passed to binaries, anonymized '
        'filenames), unified `status` enum, canonical **16 µm physical-grid** Jacobian '
        'distortion (inside tissue mask, excluding tear zones), patient-clustered '
        '95% bootstrap CIs, and strict rigid vs. non-rigid separation.\n'
    )

    # Provenance block (distinguishing per-record commit from crosscheck/repeat commit)
    all_recs = [r for rows in runs_by_tool.values() for r in rows]
    rec_commits = sorted({r['patina_commit'] for r in all_recs if r.get('patina_commit')})
    if meta or rec_commits:
        pkgs = (meta or {}).get('packages') or {}
        pkg_str = ', '.join(f'`{k}=={v}`' for k, v in pkgs.items() if v)
        mem_str = _fmt_mem(meta) or 'unknown'
        say('## Run provenance\n')
        if rec_commits:
            say(f"- **Per-pair run commit(s):** {', '.join(f'`{c}`' for c in rec_commits)}")
        else:
            say(
                '- **80-pair cached runs:** executed on `2026-12-31` **prior to** the harness provenance commit '
                '(Patina binary built from `crates/patina-register` at `a829735` / base `6434dfc`; '
                'per-record commit/machine/versions are now written by `run_v2.py` on all new runs).'
            )
        if meta:
            say(f"- **Crosscheck & repeat commit:** `{meta.get('patina_commit', 'unknown')}`")
            say(f"- **OS / CPU / memory:** {meta.get('os', 'unknown')} · {meta.get('cpu_count', '?')} vCPU ({meta.get('cpu_model', 'unknown')}) · {mem_str}")
            say(f"- **Python & packages:** Python `{meta.get('python', 'unknown')}` · {pkg_str}\n")
        else:
            say('')

    # 1. Sanity & scorer checks
    say('## 1. Sanity & scorer checks\n')
    if ident_rows:
        id_med = float(np.median([r['true_um'] for r in ident_rows]))
        id_p90 = float(np.median([r['true_p90_um'] for r in ident_rows]))
        say(f'- **Identity (unregistered) baseline ({len(ident_rows)} Part A pairs):** median TRE **{_fmt(id_med)} µm**, median p90 TRE **{_fmt(id_p90)} µm**.')
    if oracle_check:
        say(
            f"- **Known-transform offline oracle ({oracle_check['n_points']} points on synthetic affine+warp):** "
            f"max TRE **{_fmt(oracle_check['max_tre_um'], 5)} µm**, inverse consistency **{_fmt(oracle_check['inverse_consistency_um'], 5)} µm**; "
            f"10% linear-stretch grid distortion recovers **{_fmt(oracle_check['stretch_area_p95_pct'], 2)}%** area change and "
            f"**{_fmt(oracle_check['stretch_fold_pct'], 2)}%** fold."
        )
    crosschecks = (meta or {}).get('rust_vs_python_crosscheck') or []
    if crosschecks:
        say('- **Live Rust (`examples/register`) vs. Python offline scorer (`metrics.patina_forward`):**\n')
        say('| Pair | Method | Rust med / p90 (µm) | Python offline med / p90 (µm) | |Δ| med / p90 (µm) |')
        say('| --- | --- | --- | --- | --- |')
        for c in crosschecks:
            say(
                f"| {c['id']} | `{c['method']}` "
                f"| {_fmt(c['rust_median_um'], 4)} / {_fmt(c['rust_p90_um'], 4)} "
                f"| {_fmt(c['python_median_um'], 4)} / {_fmt(c['python_p90_um'], 4)} "
                f"| {_fmt(c['median_diff_um'], 4)} / {_fmt(c['p90_diff_um'], 4)} |"
            )
    say('')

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

    # 2a. Plain copies vs deformed/changed split on common finished pairs
    pat_nr = {r['id']: r for r in runs_by_tool.get('Patina non-rigid', []) if r['part'] == 'A'}
    val_nr = {r['id']: r for r in runs_by_tool.get('VALIS default non-rigid', []) if r['part'] == 'A'}
    if pat_nr and val_nr:
        say('### Plain copies vs. deformed / changed pairs (common finished non-rigid pairs)\n')
        say(
            'The pooled Part A median mixes 10 exact-pixel copies (`turned`, `other pixel size`, where '
            'Patina achieves ~0.01 µm) with 30 deformed/changed pairs. Splitting them on common finished '
            'pairs shows where each tool leads:\n'
        )
        say('| Subset | Common finished (of total) | Patina non-rigid med / p90 (µm) | VALIS default non-rigid med / p90 (µm) | Patina closer | VALIS closer |')
        say('| --- | --- | --- | --- | --- | --- |')
        all_ids = sorted(set(pat_nr) | set(val_nr))
        subsets = [
            ('Plain copies (`turned`, `other pixel size`)', lambda r: r['kind'] in PLAIN_KINDS),
            ('Deformed / changed (all other Part A kinds)', lambda r: r['kind'] not in PLAIN_KINDS),
        ]
        for name, pred in subsets:
            tot_ids = [pid for pid in all_ids if pred(pat_nr.get(pid) or val_nr[pid])]
            common = [
                (pat_nr[pid], val_nr[pid])
                for pid in tot_ids
                if pid in pat_nr
                and pid in val_nr
                and pat_nr[pid].get('true_um') is not None
                and val_nr[pid].get('true_um') is not None
            ]
            if not common:
                continue
            p_med = float(np.median([p['true_um'] for p, _ in common]))
            p_p90 = float(np.median([p['true_p90_um'] for p, _ in common if p.get('true_p90_um') is not None]))
            v_med = float(np.median([v['true_um'] for _, v in common]))
            v_p90 = float(np.median([v['true_p90_um'] for _, v in common if v.get('true_p90_um') is not None]))
            p_wins = sum(p['true_um'] < v['true_um'] for p, v in common)
            v_wins = sum(v['true_um'] < p['true_um'] for p, v in common)
            say(
                f'| {name} | {len(common)} / {len(tot_ids)} '
                f'| {_fmt(p_med, 2)} / {_fmt(p_p90, 2)} '
                f'| {_fmt(v_med, 2)} / {_fmt(v_p90, 2)} '
                f'| {p_wins} | {v_wins} |'
            )
        say('')

    # 2b. Torn-slide tails (dedicated table)
    torn_ids = sorted(
        {
            r['id']
            for rows in runs_by_tool.values()
            for r in rows
            if r['part'] == 'A' and r['kind'] == 'torn'
        }
    )
    if torn_ids and (pat_nr or val_nr):
        say('### Torn slides (median and p90 tail errors)\n')
        say('| Pair | Patina non-rigid med / p90 (µm) | Patina status (warp kept) | VALIS default non-rigid med / p90 (µm) | VALIS stated (µm) |')
        say('| --- | --- | --- | --- | --- |')
        for pid in torn_ids:
            pr = pat_nr.get(pid)
            vr = val_nr.get(pid)
            p_str = f"{_fmt(pr['true_um'], 2)} / {_fmt(pr['true_p90_um'], 1)}" if pr else '-'
            p_st = f"`{pr['status']}` (`{pr.get('warp_kept')}`)" if pr else '-'
            v_str = f"{_fmt(vr['true_um'], 2)} / {_fmt(vr['true_p90_um'], 1)}" if vr else '-'
            v_stated = _fmt(vr.get('stated_um'), 1) if vr else '-'
            say(f'| {pid} | {p_str} | {p_st} | {v_str} | {v_stated} |')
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
        '| Tool / stage | Verified (%) | Kept warps stated | Stated present | Stated ≥ true (of stated) '
        '| Stated ≥ true (of all) | Signed bias `stated-true` (µm) '
        '| Bounded sharpness `log2((s+1)/(t+1))` | Risk@50% cov (med µm) | Risk@90% cov (med µm) | Risk@100% cov (med µm) |'
    )
    say('| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |')
    pat_nr_kept = 0
    pat_nr_kept_stated = 0
    pat_nr_ver = 0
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

        is_nr = ('non-rigid' in label) or ('non_rigid' in label)
        if is_nr:
            kept_rows = [r for r in pa if r.get('warp_kept')]
            kept_stated = [r for r in kept_rows if r['stated_um'] is not None]
            kept_str = f'{len(kept_stated)}/{len(kept_rows)}'
            if label == 'Patina non-rigid':
                pat_nr_kept = len(kept_rows)
                pat_nr_kept_stated = len(kept_stated)
                pat_nr_ver = len(ver)
        else:
            kept_str = 'n/a'

        say(
            f"| {label} | {len(ver)}/{len(pa)} ({100.0 * len(ver) / len(pa):.0f}%) "
            f"| {kept_str} "
            f"| {len(with_stated)}/{len(pa)} "
            f"| {len(honest)}/{len(with_stated)} "
            f"| {len(honest)}/{len(pa)} "
            f"| {_fmt(bias)} | {_fmt(sharp, 2)} "
            f"| {_fmt(rc[0]['median_tre'])} | {_fmt(rc[1]['median_tre'])} | {_fmt(rc[2]['median_tre'])} |"
        )
    if pat_nr_kept > 0 and pat_nr_kept_stated == 0:
        say(
            f'\n> **Non-rigid calibration note:** Patina `non_rigid` states an error on **{pat_nr_kept_stated}/{pat_nr_kept} '
            f'kept warps** (every kept warp returns `not_verified` with `stated_um = null`). The {pat_nr_ver} `verified` '
            f'rows in the `Patina non-rigid` line are the pairs where Patina **discarded the warp and fell back to '
            f'`similarity`**; they duplicate the `Patina similarity` rows and do not show non-rigid warp honesty.'
        )

    # 3a. How often Patina "verified" was wrong (per setting, 25 um pre-set usable limit)
    pat_sim_a = [r for r in runs_by_tool.get('Patina similarity', []) if r['part'] == 'A']
    pat_nr_a = [r for r in runs_by_tool.get('Patina non-rigid', []) if r['part'] == 'A']
    if pat_sim_a or pat_nr_a:
        usable_limit = 25.0
        say('\n### How often `verified` was wrong (per setting, 25 µm usable limit)\n')
        say(
            'Counts pairs where Patina returned `verified` yet true median error exceeded the pre-set '
            '25 µm usable limit, true p90 exceeded 25 µm (e.g. torn slides where rigid aligns one half '
            'and leaves the other far off), or `stated < true` (median).\n'
        )
        say('| Setting (Part A) | Pairs | Rigid verified | Rigid verified >25 µm (med / p90) | Rigid stated < true | Non-rigid verified | NR verified >25 µm (med / p90) | NR stated < true |')
        say('| --- | --- | --- | --- | --- | --- | --- | --- |')
        kinds_a = list(dict.fromkeys(r['kind'] for r in (pat_sim_a or pat_nr_a)))
        for kind in kinds_a:
            rs = [r for r in pat_sim_a if r['kind'] == kind]
            rn = [r for r in pat_nr_a if r['kind'] == kind]
            def _vc(sub):
                v = [r for r in sub if r['status'] == 'verified']
                med_bad = sum(r.get('true_um') is not None and r['true_um'] > usable_limit for r in v)
                p90_bad = sum(r.get('true_p90_um') is not None and r['true_p90_um'] > usable_limit for r in v)
                miss = sum(r.get('stated_um') is not None and r.get('true_um') is not None and r['stated_um'] < r['true_um'] for r in v)
                return len(v), med_bad, p90_bad, miss
            sv, sm, sp, smiss = _vc(rs)
            nv, nm, np90, nmiss = _vc(rn)
            say(f'| {kind} | {len(rs or rn)} | {sv} | {sm} / {sp} | {smiss} | {nv} | {nm} / {np90} | {nmiss} |')
        # Totals row
        sv_t, sm_t, sp_t, smiss_t = _vc(pat_sim_a)
        nv_t, nm_t, np90_t, nmiss_t = _vc(pat_nr_a)
        say(f'| **All Part A** | **{len(pat_sim_a or pat_nr_a)}** | **{sv_t}** | **{sm_t} / {sp_t}** | **{smiss_t}** | **{nv_t}** | **{nm_t} / {np90_t}** | **{nmiss_t}** |')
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
        mem_str = _fmt_mem(meta)
        if mem_str:
            say(f'Machine memory during this check: **{mem_str}** (OOMs are kernel `SIGKILL` / exit 137 under this ceiling).\n')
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
            say('| Subtype | Pairs | Tool | False verified | Refused | Returned transform | Error / OOM / Timeout | Max fold % (16 µm) | Max 1-proc RSS (MB) |')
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

    # 6. Compute, max single-process RSS & repeatability
    say('## 6. Compute, memory & repeatability (serialized single-pair subprocesses)\n')
    say(
        '- **RSS definition:** `os.wait4` `ru_maxrss` reports the peak RSS of the **largest single process** '
        'in the waited child subtree, not the sum across child processes.\n'
        '- **Timing caveat:** Subprocess wall times below are **not** directly comparable between tools: '
        'VALIS subprocess wall time includes Python/JVM startup plus post-registration 16 µm grid scoring '
        'inside the child, whereas Patina subprocess wall time ends when `examples/register` exits (scoring '
        'runs in the parent). Cached 80-pair JSONs predate `reg_seconds`; see the uncached repeat table '
        'below for registration-only times.\n'
    )
    say('| Tool / stage | Pairs | Reg-only med / p95 (s) | Subprocess wall med / p95 (s) | Max single-process RSS med / max (MB) | Internal err | OOM | Timeout |')
    say('| --- | --- | --- | --- | --- | --- | --- | --- |')
    for label, rows in runs_by_tool.items():
        reg_s = [r['reg_seconds'] for r in rows if r.get('reg_seconds') is not None]
        secs = [r['seconds'] for r in rows if r['seconds'] is not None]
        rss = [r['peak_rss_mb'] for r in rows if r['peak_rss_mb'] is not None]
        err = sum(r['status'] == 'error_internal' for r in rows)
        oom = sum(r['status'] == 'oom' for r in rows)
        to = sum(r['status'] == 'timeout' for r in rows)
        say(
            f"| {label} | {len(rows)} "
            f"| {_fmt(np.median(reg_s) if reg_s else None)} / {_fmt(np.quantile(reg_s, 0.95) if reg_s else None)} "
            f"| {_fmt(np.median(secs) if secs else None)} / {_fmt(np.quantile(secs, 0.95) if secs else None)} "
            f"| {_fmt(np.median(rss) if rss else None, 0)} / {_fmt(max(rss) if rss else None, 0)} "
            f"| {err} | {oom} | {to} |"
        )
    say('')

    if repeat_rows:
        say('### Repeatability & registration-only timing (uncached repeats)\n')
        say(
            'Uncached repeats (3 runs each in isolated subprocesses) measuring registration-only time '
            '(`reg_seconds`) and run-to-run spread. Both tools gave identical TRE across 3 runs on the '
            '**two Part A pairs tested (`A03`, `A07`)**, whereas **`B29` changed between runs** '
            '(`error_internal` in the cached v2 run vs. `not_verified` with 3.22% fold in all 3 repeats here):\n'
        )
        say('| Pair | Kind | Tool | Repeats | Statuses | TRE min / med / max (µm) | Reg-only min / med / max (s) | Wall med (s) | Max 1-proc RSS med (MB) |')
        say('| --- | --- | --- | --- | --- | --- | --- | --- | --- |')
        groups = {}
        for r in repeat_rows:
            groups.setdefault((r['id'], r['kind'], r['tool']), []).append(r)
        for (pid, kind, tool), grp in sorted(groups.items()):
            statuses = {}
            for g in grp:
                statuses[g['status']] = statuses.get(g['status'], 0) + 1
            st_str = ', '.join(f'{k}×{v}' for k, v in sorted(statuses.items()))
            tres = [g['true_um'] for g in grp if g.get('true_um') is not None]
            regs = [g['reg_seconds'] for g in grp if g.get('reg_seconds') is not None]
            walls = [g['wall_seconds'] for g in grp if g.get('wall_seconds') is not None]
            rsss = [g['peak_rss_mb'] for g in grp if g.get('peak_rss_mb') is not None]
            tre_str = f'{_fmt(min(tres), 2)} / {_fmt(np.median(tres), 2)} / {_fmt(max(tres), 2)}' if tres else '-'
            reg_str = f'{_fmt(min(regs))} / {_fmt(np.median(regs))} / {_fmt(max(regs))}' if regs else '-'
            say(
                f'| {pid} | {kind} | `{tool}` | {len(grp)} | {st_str} '
                f'| {tre_str} | {reg_str} '
                f'| {_fmt(np.median(walls) if walls else None)} '
                f'| {_fmt(np.median(rsss) if rsss else None, 0)} |'
            )
        say('')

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
    ident_rows = evaluate_identity_control(pairs)
    oracle_check = evaluate_known_transform_oracle()
    slide_to_case = load_patient_map()

    meta_path = out_prefix + '_meta.json'
    meta = json.load(open(meta_path)) if os.path.exists(meta_path) else None
    repeat_rows = load_repeat_csv(out_prefix + '_repeat.csv')

    md = build_report(
        runs_by_tool,
        ident_rows,
        oracle_check,
        slide_to_case,
        meta=meta,
        repeat_rows=repeat_rows,
    )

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
