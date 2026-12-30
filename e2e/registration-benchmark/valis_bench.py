"""Run VALIS on the registration benchmark pairs, measure error and tissue
distortion, and compare it side-by-side with Patina.

    python valis_bench.py [--runs-only] [A|A2|B|pair id ...]

Finished runs are cached under `$REG_BENCH/valis-runs/{id}.json`, so a second
run or a sharded run (`SHARD=2/6`) only scores pairs that are not done yet.
"""
import csv
import json
import os
import shutil
import sys
import tempfile
import time
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')
USABLE_UM = 25.0


def tre_stats(pred_xy, true_xy, um_fixed):
    """Target registration error in micrometres (median, p90, max)."""
    pred_xy = np.asarray(pred_xy, dtype=np.float64)
    true_xy = np.asarray(true_xy, dtype=np.float64)
    d = np.hypot(pred_xy[:, 0] - true_xy[:, 0], pred_xy[:, 1] - true_xy[:, 1]) * float(um_fixed)
    valid = d[np.isfinite(d)]
    if len(valid) == 0:
        return dict(median=None, p90=None, max=None)
    return dict(
        median=float(np.median(valid)),
        p90=float(np.quantile(valid, 0.9)),
        max=float(np.max(valid)),
    )


def distortion(dx, dy, spacing=(1.0, 1.0)):
    """Measure non-rigid tissue distortion from a backward displacement field.

    The map is `q -> q + (dx(q), dy(q))`, with grid spacing `(sx, sy)` in the
    same units as `dx` and `dy`. Returns:
      - `fold_pct`: percent of interior nodes with Jacobian determinant <= 0
        (tissue folded over itself)
      - `area_p95_pct`: 95th percentile of `|det J - 1| * 100` (local area
        stretch or shrinkage in percent)
    """
    dx = np.asarray(dx, dtype=np.float64)
    dy = np.asarray(dy, dtype=np.float64)
    if dx.ndim != 2 or dy.ndim != 2 or dx.shape != dy.shape or min(dx.shape) < 3:
        return dict(fold_pct=0.0, area_p95_pct=0.0)
    sx, sy = float(spacing[0]), float(spacing[1])
    if sx <= 0 or sy <= 0:
        return dict(fold_pct=0.0, area_p95_pct=0.0)
    ddx_dy, ddx_dx = np.gradient(dx, sy, sx)
    ddy_dy, ddy_dx = np.gradient(dy, sy, sx)
    # Interior only, so one-sided boundary differences do not dominate.
    det = (1.0 + ddx_dx[1:-1, 1:-1]) * (1.0 + ddy_dy[1:-1, 1:-1]) - ddx_dy[1:-1, 1:-1] * ddy_dx[1:-1, 1:-1]
    det = det[np.isfinite(det)]
    if det.size == 0:
        return dict(fold_pct=0.0, area_p95_pct=0.0)
    return dict(
        fold_pct=float(np.mean(det <= 0.0) * 100.0),
        area_p95_pct=float(np.quantile(np.abs(det - 1.0), 0.95) * 100.0),
    )


def patina_distortion(transform_json):
    """Tissue distortion from a saved Patina transform JSON."""
    if not isinstance(transform_json, dict) or transform_json.get('kind') != 'warp':
        return dict(fold_pct=0.0, area_p95_pct=0.0)
    f = transform_json.get('field') or {}
    cols, rows = int(f.get('cols', 0)), int(f.get('rows', 0))
    if cols < 3 or rows < 3:
        return dict(fold_pct=0.0, area_p95_pct=0.0)
    dx = np.asarray(f['dx'], dtype=np.float64).reshape(rows, cols)
    dy = np.asarray(f['dy'], dtype=np.float64).reshape(rows, cols)
    return distortion(dx, dy, spacing=tuple(f.get('spacing', (1.0, 1.0))))


def valis_distortion(bk_dxdy):
    """Tissue distortion from a VALIS Slide `bk_dxdy` array of shape (2, H, W)."""
    if bk_dxdy is None:
        return dict(fold_pct=0.0, area_p95_pct=0.0)
    arr = np.asarray(bk_dxdy, dtype=np.float64)
    if arr.ndim != 3 or arr.shape[0] != 2:
        return dict(fold_pct=0.0, area_p95_pct=0.0)
    return distortion(arr[0], arr[1], spacing=(1.0, 1.0))


def _float_or_none(v):
    if v is None:
        return None
    try:
        x = float(v)
        return x if np.isfinite(x) else None
    except (TypeError, ValueError):
        return None


def pixel_um(ome_path, pair_meta):
    """Microns per pixel of the fixed slide, from pair JSON or OME-TIFF metadata."""
    if 'um_fixed' in pair_meta and pair_meta['um_fixed'] is not None:
        return float(pair_meta['um_fixed'])
    import re
    import tifffile
    with tifffile.TiffFile(ome_path) as tf:
        meta = tf.ome_metadata or ''
    m = re.search(r'PhysicalSizeX="([^"]+)"', meta)
    return float(m.group(1)) if m else 1.0


def run_pair(j):
    """Run VALIS (default rigid + non-rigid) on one benchmark pair."""
    out_path = os.path.join(ROOT, 'valis-runs', f'{j["id"]}.json')
    if os.path.exists(out_path):
        return json.load(open(out_path))

    from valis import registration  # lazy import so unit tests need no JVM

    pairs_dir = os.path.join(ROOT, 'pairs')
    fixed_src = os.path.join(pairs_dir, j['fixed'])
    moving_src = os.path.join(pairs_dir, j['moving'])
    work = tempfile.mkdtemp(prefix=f'valis-{j["id"]}-', dir=os.path.join(ROOT, 'valis-tmp'))
    src = os.path.join(work, 'src')
    dst = os.path.join(work, 'dst')
    os.makedirs(src)
    os.makedirs(dst)
    # Symlink with distinct basenames so VALIS never collides when fixed/moving share names.
    fixed_name = 'fixed.ome.tif'
    moving_name = 'moving.ome.tif'
    os.symlink(os.path.abspath(fixed_src), os.path.join(src, fixed_name))
    os.symlink(os.path.abspath(moving_src), os.path.join(src, moving_name))

    t0 = time.monotonic()
    rec = dict(
        id=j['id'],
        part=j['part'],
        kind=j['kind'],
        slides=' '.join(j['slides']),
        status='ok',
        error_msg=None,
        rigid_stated_um=None,
        non_rigid_stated_um=None,
        rigid_rtre=None,
        non_rigid_rtre=None,
        rigid_true_um=None,
        rigid_true_p90_um=None,
        non_rigid_true_um=None,
        non_rigid_true_p90_um=None,
        fold_pct=0.0,
        area_p95_pct=0.0,
        seconds=0.0,
    )
    try:
        reg = registration.Valis(
            src,
            dst,
            reference_img_f=fixed_name,
            align_to_reference=True,
            imgs_ordered=True,
        )
        rigid, _, err_df = reg.register()
        rec['seconds'] = round(time.monotonic() - t0, 2)
        if rigid is None or err_df is None or len(err_df) == 0:
            rec['status'] = 'failed'
            rec['error_msg'] = 'VALIS returned no registration (internal preprocessing or matching error)'
        else:
            mrows = err_df[err_df['from'] == 'moving']
            row = mrows.iloc[0] if len(mrows) else err_df.iloc[-1]
            rec['rigid_stated_um'] = _float_or_none(row.get('rigid_D'))
            rec['non_rigid_stated_um'] = _float_or_none(row.get('non_rigid_D'))
            rec['rigid_rtre'] = _float_or_none(row.get('rigid_rTRE'))
            rec['non_rigid_rtre'] = _float_or_none(row.get('non_rigid_rTRE'))
            fixed = reg.get_slide(fixed_name)
            moving = reg.get_slide(moving_name)
            dist = valis_distortion(getattr(moving, 'bk_dxdy', None))
            rec['fold_pct'] = round(dist['fold_pct'], 4)
            rec['area_p95_pct'] = round(dist['area_p95_pct'], 2)
            if j['part'] != 'B':
                csv_path = os.path.join(pairs_dir, f'{j["id"]}.csv')
                pts = np.loadtxt(csv_path, delimiter=',', skiprows=1)
                mov_xy, fix_xy = pts[:, :2], pts[:, 2:4]
                um = pixel_um(fixed_src, j)
                pred_r = moving.warp_xy_from_to(mov_xy, fixed, non_rigid=False)
                pred_nr = moving.warp_xy_from_to(mov_xy, fixed, non_rigid=True)
                er = tre_stats(pred_r, fix_xy, um)
                en = tre_stats(pred_nr, fix_xy, um)
                rec['rigid_true_um'] = er['median']
                rec['rigid_true_p90_um'] = er['p90']
                rec['non_rigid_true_um'] = en['median']
                rec['non_rigid_true_p90_um'] = en['p90']
    except Exception as e:
        rec['seconds'] = round(time.monotonic() - t0, 2)
        rec['status'] = 'failed'
        rec['error_msg'] = f'{type(e).__name__}: {e}'[:300]
    finally:
        shutil.rmtree(work, ignore_errors=True)

    os.makedirs(os.path.dirname(out_path), exist_ok=True)
    with open(out_path, 'w') as f:
        json.dump(rec, f, indent=2)
    print(
        rec['id'],
        rec['kind'],
        rec['status'],
        f"rigid={rec['rigid_true_um']}",
        f"nr={rec['non_rigid_true_um']}",
        f"stated={rec['non_rigid_stated_um']}",
        f"fold={rec['fold_pct']}%",
        f"area95={rec['area_p95_pct']}%",
        f"{rec['seconds']}s",
        flush=True,
    )
    return rec


def med(vals):
    vals = [x for x in vals if x is not None and np.isfinite(x)]
    return f'{np.median(vals):.1f}' if vals else '-'


def load_patina_rows(ids):
    """Load Patina results (and distortion if transform JSONs are present) for `ids`."""
    out = {}
    csv_path = os.path.join(HERE, 'results', 'pairs.csv')
    if os.path.exists(csv_path):
        with open(csv_path) as f:
            for r in csv.DictReader(f):
                if r['id'] not in ids:
                    continue
                slot = out.setdefault(r['id'], {})
                slot[r['method']] = r
    # Attach Patina distortion when saved transforms exist locally.
    for pid, slot in out.items():
        tpath = os.path.join(ROOT, 'runs', f'{pid}-non_rigid-transform.json')
        if os.path.exists(tpath):
            d = patina_distortion(json.load(open(tpath)))
            slot['distortion'] = d
    return out


def _f(row, key):
    if not row:
        return None
    v = row.get(key)
    if v in (None, ''):
        return None
    return float(v)


def report(valis_rows, patina_map, version='1.2.0'):
    o = []
    say = o.append
    say(f'# Patina against VALIS ({version}) on the registration benchmark\n')
    say(f'Pairs scored: **{len(valis_rows)}**. Both tools ran on the same OME-TIFF pairs at their default settings.\n')

    for part, title in (
        ('A', 'Part A: known answers'),
        ('A2', 'Part A2: aligned H&E and multiplex, moved on purpose'),
    ):
        mine = [r for r in valis_rows if r['part'] == part]
        if not mine:
            continue
        say(f'## {title}\n')
        say(
            '| Change | Pairs | Patina rigid (µm) | VALIS rigid (µm) | Patina non-rigid (µm) | VALIS non-rigid (µm) '
            '| Patina usable | VALIS usable | VALIS failed | VALIS fold % (max) | VALIS area p95 % (med) |'
        )
        say('| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |')
        for kind in [*dict.fromkeys(r['kind'] for r in mine), None]:
            sub = [r for r in mine if kind in (None, r['kind'])]
            p_sim = [patina_map.get(r['id'], {}).get('similarity') for r in sub]
            p_nr = [patina_map.get(r['id'], {}).get('non_rigid') for r in sub]
            p_r_um = [_f(x, 'true_um') for x in p_sim]
            p_n_um = [_f(x, 'true_um') for x in p_nr]
            v_r_um = [r['rigid_true_um'] for r in sub if r['status'] == 'ok']
            v_n_um = [r['non_rigid_true_um'] for r in sub if r['status'] == 'ok']
            p_ok = sum((x is not None and x <= USABLE_UM) for x in p_n_um)
            v_ok = sum((x is not None and x <= USABLE_UM) for x in v_n_um)
            v_fail = sum(r['status'] != 'ok' for r in sub)
            folds = [r['fold_pct'] for r in sub if r['status'] == 'ok']
            areas = [r['area_p95_pct'] for r in sub if r['status'] == 'ok']
            cols = [
                kind or 'all',
                len(sub),
                med(p_r_um),
                med(v_r_um),
                med(p_n_um),
                med(v_n_um),
                p_ok,
                v_ok,
                v_fail,
                f'{max(folds):.2f}' if folds else '-',
                med(areas),
            ]
            say('| ' + ' | '.join(f'**{c}**' if kind is None else str(c) for c in cols) + ' |')

        ok_rows = [r for r in mine if r['status'] == 'ok' and r['non_rigid_true_um'] is not None]
        v_honest = sum(
            r['non_rigid_stated_um'] is not None and r['non_rigid_stated_um'] >= r['non_rigid_true_um']
            for r in ok_rows
        )
        v_worse = sum(
            r['rigid_true_um'] is not None and r['non_rigid_true_um'] > 1.05 * r['rigid_true_um']
            for r in ok_rows
        )
        v_secs = [r['seconds'] for r in mine]
        p_secs = [_f(patina_map.get(r['id'], {}).get('non_rigid'), 'seconds') for r in mine]
        p_folds = [patina_map[r['id']]['distortion']['fold_pct'] for r in mine if 'distortion' in patina_map.get(r['id'], {})]
        p_areas = [patina_map[r['id']]['distortion']['area_p95_pct'] for r in mine if 'distortion' in patina_map.get(r['id'], {})]
        say(f'\n- VALIS stated error (non-rigid D) at or above true error: **{v_honest} of {len(mine)}**.')
        say(f'- VALIS non-rigid warp made true error worse (>5% above rigid): **{v_worse} of {len(ok_rows)}**.')
        say(f'- Median runtime per pair: VALIS **{med(v_secs)} s**, Patina non-rigid **{med(p_secs)} s**.')
        if p_folds:
            say(f'- Patina warp distortion (where transforms were saved): max fold **{max(p_folds):.2f}%**, median p95 area change **{med(p_areas)}%**.')
        say('')

    b = [r for r in valis_rows if r['part'] == 'B']
    if b:
        say('## Part B: must refuse\n')
        say('| Pair | Pairs | Patina refused | VALIS failed (error) | VALIS returned a warp | VALIS stated D (µm, med) | VALIS fold % (max) |')
        say('| --- | --- | --- | --- | --- | --- | --- |')
        for kind in [*dict.fromkeys(r['kind'] for r in b), None]:
            sub = [r for r in b if kind in (None, r['kind'])]
            p_ref = sum(patina_map.get(r['id'], {}).get('similarity', {}).get('status') != 'verified' for r in sub)
            v_fail = sum(r['status'] != 'ok' for r in sub)
            v_ret = sum(r['status'] == 'ok' for r in sub)
            v_d = [r['non_rigid_stated_um'] for r in sub if r['status'] == 'ok']
            folds = [r['fold_pct'] for r in sub if r['status'] == 'ok']
            cols = [
                kind or 'all',
                len(sub),
                p_ref,
                v_fail,
                v_ret,
                med(v_d),
                f'{max(folds):.2f}' if folds else '-',
            ]
            say('| ' + ' | '.join(f'**{c}**' if kind is None else str(c) for c in cols) + ' |')
        say(
            '\nVALIS has no built-in pass/fail refusal gate: unless feature matching throws an error, '
            'it returns a rigid and non-rigid transform for unrelated slides.\n'
        )
    return '\n'.join(o).strip() + '\n'


def chosen_pairs(args):
    from make import chosen
    wanted = {j['id'] for j in chosen(args)}
    pairs_dir = os.path.join(ROOT, 'pairs')
    all_pairs = sorted(
        (json.load(open(os.path.join(pairs_dir, f))) for f in os.listdir(pairs_dir) if f.endswith('.json')),
        key=lambda j: j['id'],
    )
    return [j for j in all_pairs if j['id'] in wanted]


if __name__ == '__main__':
    os.makedirs(os.path.join(ROOT, 'valis-runs'), exist_ok=True)
    os.makedirs(os.path.join(ROOT, 'valis-tmp'), exist_ok=True)
    runs_only = '--runs-only' in sys.argv
    args = [a for a in sys.argv[1:] if a != '--runs-only']
    pairs = chosen_pairs(args)
    rows = [run_pair(j) for j in pairs]
    try:
        from valis import registration
        registration.kill_jvm()
    except Exception:
        pass
    if runs_only:
        raise SystemExit
    import importlib.metadata
    ver = importlib.metadata.version('valis-wsi')
    os.makedirs(os.path.join(HERE, 'results'), exist_ok=True)
    keys = list(dict.fromkeys(k for r in rows for k in r))
    with open(os.path.join(HERE, 'results', 'valis.csv'), 'w', newline='') as f:
        w = csv.DictWriter(f, keys)
        w.writeheader()
        w.writerows({k: round(v, 2) if isinstance(v, float) else v for k, v in r.items()} for r in rows)
    patina_map = load_patina_rows({r['id'] for r in rows})
    md = report(rows, patina_map, version=ver)
    with open(os.path.join(HERE, 'results', 'valis.md'), 'w') as f:
        f.write(md)
    print(md)
