"""Blind, fault-isolated v2 registration benchmark runner.

Runs each pair in an isolated child process with anonymized filenames, scores
saved transforms offline outside the alignment binary, captures registration-
only runtime (`reg_seconds`), subprocess wall time (`seconds`), and max
single-process RSS (`os.wait4` `ru_maxrss`), and computes canonical 16 µm
physical-grid distortion.

Usage:
    python run_v2.py patina [A|B|pair id ...]
    python run_v2.py valis-default [A|B|pair id ...]
    python run_v2.py valis-highres [A|B|pair id ...]
    python run_v2.py all [A|B|pair id ...]
    python run_v2.py repeat <N> <pair id ...>
    python run_v2.py crosscheck <pair id ...>

Environment:
    REG_BENCH    Benchmark data root (default: /tmp/registration-benchmark)
    REGISTER     Path to Patina register binary
    TIMEOUT_S    Per-pair timeout in seconds (default: 600)
    SHARD        Shard spec k/n (default: 1/1)
"""
import csv
import importlib.metadata
import json
import os
import platform
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, '..', '..')
ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')
RUN = os.environ.get('REGISTER', os.path.join(REPO, 'target', 'release', 'examples', 'register'))
DEFAULT_TIMEOUT_S = int(os.environ.get('TIMEOUT_S', '600'))

sys.path.insert(0, HERE)
import metrics  # noqa: E402


# ---------------------------------------------------------------------------
# Provenance metadata (generic hardware/OS/versions only; no personal details)
# ---------------------------------------------------------------------------

def collect_provenance():
    """Collect Patina commit, CPU/RAM/swap, OS, and key library versions."""
    try:
        commit = subprocess.check_output(
            ['git', 'rev-parse', '--short', 'HEAD'], cwd=REPO, text=True
        ).strip()
    except Exception:
        commit = 'unknown'

    ram_gib = None
    swap_gib = None
    if os.path.exists('/proc/meminfo'):
        info = {}
        with open('/proc/meminfo') as f:
            for line in f:
                parts = line.split(':')
                if len(parts) == 2:
                    vals = parts[1].strip().split()
                    if vals and vals[0].isdigit():
                        info[parts[0]] = int(vals[0])
        if 'MemTotal' in info:
            ram_gib = round(info['MemTotal'] / (1024 * 1024), 1)
        if 'SwapTotal' in info:
            swap_gib = round(info['SwapTotal'] / (1024 * 1024), 1)
    elif sys.platform == 'darwin':
        try:
            mem_bytes = int(subprocess.check_output(['sysctl', '-n', 'hw.memsize'], text=True).strip())
            ram_gib = round(mem_bytes / (1024 ** 3), 1)
        except Exception:
            pass

    cpu_model = platform.processor() or 'unknown'
    if os.path.exists('/proc/cpuinfo'):
        with open('/proc/cpuinfo') as f:
            for line in f:
                if line.lower().startswith('model name'):
                    cpu_model = line.split(':', 1)[1].strip()
                    break
    elif sys.platform == 'darwin':
        try:
            brand = subprocess.check_output(['sysctl', '-n', 'machdep.cpu.brand_string'], text=True).strip()
            if brand:
                cpu_model = brand
        except Exception:
            pass

    pkgs = {}
    for pkg in ('valis-wsi', 'pyvips', 'numpy', 'scipy', 'tifffile', 'opencv-python-headless'):
        try:
            pkgs[pkg] = importlib.metadata.version(pkg)
        except importlib.metadata.PackageNotFoundError:
            pkgs[pkg] = None

    return dict(
        patina_commit=commit,
        os=f'{platform.system()} {platform.release()} ({platform.machine()})',
        cpu_model=cpu_model,
        cpu_count=os.cpu_count(),
        ram_gib=ram_gib,
        swap_gib=swap_gib,
        python=platform.python_version(),
        packages=pkgs,
    )


# ---------------------------------------------------------------------------
# Subprocess execution with os.wait4 max single-process RSS & timeout / OOM
# ---------------------------------------------------------------------------

def run_isolated(cmd, env=None, timeout_s=DEFAULT_TIMEOUT_S, cwd=None):
    """Run `cmd` in its own process group and collect exit status, wall time, and max single-process RSS (MB).

    Note: on Linux `os.wait4` `ru_maxrss` reports the peak RSS of the single
    largest process in the waited child subtree, not the sum across processes.

    Returns a dict: `outcome` ('ok'|'error_internal'|'oom'|'timeout'),
    `returncode`, `signal`, `seconds`, `peak_rss_mb`, `stdout`, `stderr`.
    """
    t0 = time.monotonic()
    with tempfile.TemporaryFile() as out_f, tempfile.TemporaryFile() as err_f:
        proc = subprocess.Popen(
            cmd,
            stdout=out_f,
            stderr=err_f,
            env=env,
            cwd=cwd,
            start_new_session=True,
        )
        pid = proc.pid
        timed_out = False
        rusage = None
        raw_status = None

        deadline = t0 + float(timeout_s)
        while True:
            wpid, status, ru = os.wait4(pid, os.WNOHANG)
            if wpid == pid:
                raw_status = status
                rusage = ru
                break
            if time.monotonic() >= deadline:
                timed_out = True
                try:
                    os.killpg(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                _, raw_status, rusage = os.wait4(pid, 0)
                break
            time.sleep(0.05)

        elapsed = round(time.monotonic() - t0, 2)
        # On macOS (Darwin) `ru_maxrss` is in bytes; on Linux it is in KiB.
        rss_divisor = (1024.0 * 1024.0) if sys.platform == 'darwin' else 1024.0
        peak_rss_mb = round(float(rusage.ru_maxrss) / rss_divisor, 1) if rusage is not None else None

        out_f.seek(0)
        err_f.seek(0)
        stdout = out_f.read().decode('utf-8', errors='replace')
        stderr = err_f.read().decode('utf-8', errors='replace')

        sig = None
        rc = None
        if os.WIFSIGNALED(raw_status):
            sig = os.WTERMSIG(raw_status)
            rc = -sig
        elif os.WIFEXITED(raw_status):
            rc = os.WEXITSTATUS(raw_status)
        proc.returncode = rc

        if timed_out:
            outcome = 'timeout'
        elif sig == signal.SIGKILL or rc == 137:
            outcome = 'oom'
        elif rc != 0:
            outcome = 'error_internal'
        else:
            outcome = 'ok'

        return dict(
            outcome=outcome,
            returncode=rc,
            signal=sig,
            seconds=elapsed,
            peak_rss_mb=peak_rss_mb,
            stdout=stdout,
            stderr=stderr,
        )


def _float_or_none(v):
    if v is None:
        return None
    try:
        x = float(v)
        return x if np.isfinite(x) else None
    except (TypeError, ValueError):
        return None


_CACHED_PROVENANCE = None


def _get_provenance():
    global _CACHED_PROVENANCE
    if _CACHED_PROVENANCE is None:
        _CACHED_PROVENANCE = collect_provenance()
    return _CACHED_PROVENANCE


def _base_record(j, tool, stage):
    prov = _get_provenance()
    return dict(
        id=j['id'],
        part=j['part'],
        kind=j['kind'],
        slides=' '.join(j['slides']),
        tool=tool,
        stage=stage,
        patina_commit=prov['patina_commit'],
        run_date=time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()),
        machine=dict(
            os=prov['os'],
            cpu_count=prov['cpu_count'],
            ram_gib=prov['ram_gib'],
            swap_gib=prov['swap_gib'],
        ),
        tools=dict(python=prov['python'], **prov['packages']),
        status='error_internal',
        has_transform=False,
        transform_kind=None,
        warp_kept=None,
        stated_um=None,
        stated_p90_um=None,
        true_um=None,
        true_p90_um=None,
        true_max_um=None,
        inverse_consistency_um=None,
        fold_pct=None,
        area_p95_pct=None,
        max_shear_p95=None,
        valid_grid_nodes=0,
        places_checked=None,
        places_matched=None,
        inliers=None,
        reg_seconds=None,
        seconds=0.0,
        peak_rss_mb=None,
        error_msg=None,
    )


def _save_record(tool_dir, rec):
    metrics.validate_record(rec)
    os.makedirs(tool_dir, exist_ok=True)
    path = os.path.join(tool_dir, f'{rec["id"]}.json')
    with open(path, 'w') as f:
        json.dump(rec, f, indent=2)
    return path


def _load_landmarks(pairs_dir, pair_id):
    csv_path = os.path.join(pairs_dir, f'{pair_id}.csv')
    if not os.path.exists(csv_path):
        return None, None
    pts = np.loadtxt(csv_path, delimiter=',', skiprows=1)
    if pts.ndim == 1:
        pts = pts[None, :]
    return pts[:, :2], pts[:, 2:4]


# ---------------------------------------------------------------------------
# Patina blind runner (never passes answer CSV; anonymized filenames)
# ---------------------------------------------------------------------------

def run_patina_pair(j, method, timeout_s=DEFAULT_TIMEOUT_S):
    tool_key = f'patina-{method}'
    out_dir = os.path.join(ROOT, 'v2-runs', tool_key)
    out_path = os.path.join(out_dir, f'{j["id"]}.json')
    if os.path.exists(out_path):
        return json.load(open(out_path))

    pairs_dir = os.path.join(ROOT, 'pairs')
    fixed_src = os.path.abspath(os.path.join(pairs_dir, j['fixed']))
    moving_src = os.path.abspath(os.path.join(pairs_dir, j['moving']))
    rec = _base_record(j, tool='patina', stage=method)

    work = tempfile.mkdtemp(prefix='patina-blind-', dir=os.path.join(ROOT, 'v2-tmp'))
    try:
        # Anonymized filenames so the binary cannot infer suite/pair ID.
        anon_fixed = os.path.join(work, 'slide_fixed.ome.tif')
        anon_moving = os.path.join(work, 'slide_moving.ome.tif')
        tf_path = os.path.join(work, 'transform.json')
        os.symlink(fixed_src, anon_fixed)
        os.symlink(moving_src, anon_moving)

        # Notice: NO answer CSV argument is passed!
        env = os.environ | {'PATINA_SAVE_TRANSFORM': tf_path}
        res = run_isolated([RUN, anon_fixed, anon_moving, method], env=env, timeout_s=timeout_s)
        rec['seconds'] = res['seconds']
        rec['peak_rss_mb'] = res['peak_rss_mb']

        if res['outcome'] != 'ok':
            rec['status'] = res['outcome']
            rec['error_msg'] = (res['stderr'] or f"exit={res['returncode']}")[-300:]
        else:
            raw = json.loads(res['stdout'])
            rec['reg_seconds'] = _float_or_none(raw.get('seconds'))
            rec['status'] = metrics.map_patina_status(raw.get('status'))
            rec['stated_um'] = _float_or_none(raw.get('error'))
            rec['stated_p90_um'] = _float_or_none(raw.get('error_p90'))
            rec['transform_kind'] = raw.get('transform_kind')
            rec['places_checked'] = raw.get('places_checked')
            rec['places_matched'] = raw.get('places_matched')
            rec['inliers'] = raw.get('inliers')
            if method == 'non_rigid':
                rec['warp_kept'] = raw.get('transform_kind') == 'warp'

            if os.path.exists(tf_path) and rec['status'] != 'refused':
                tf = json.load(open(tf_path))
                rec['has_transform'] = True
                # Persist transform JSON for future offline auditing.
                tf_archive = os.path.join(ROOT, 'v2-transforms', tool_key)
                os.makedirs(tf_archive, exist_ok=True)
                shutil.copyfile(tf_path, os.path.join(tf_archive, f'{j["id"]}.json'))

                h, w, um_f, mask, _ = metrics.slide_shape_and_mask(fixed_src)
                um_m = metrics.pixel_um(moving_src)
                ign = metrics.tear_ignore_mask_1_8(j, (h, w), um_f)
                dist = metrics.canonical_distortion(
                    lambda q: metrics.patina_nonrigid_disp_px(tf, q),
                    (h, w),
                    um_f,
                    tissue_mask_1_8=mask,
                    ignore_mask_1_8=ign,
                )
                rec['fold_pct'] = round(dist['fold_pct'], 4)
                rec['area_p95_pct'] = round(dist['area_p95_pct'], 2)
                rec['max_shear_p95'] = round(dist['max_shear_p95'], 4) if np.isfinite(dist['max_shear_p95']) else None
                rec['valid_grid_nodes'] = dist['valid_nodes']

                if j['part'] != 'B':
                    mov_xy, fix_xy = _load_landmarks(pairs_dir, j['id'])
                    if mov_xy is not None:
                        pred = metrics.patina_forward(tf, mov_xy)
                        st = metrics.tre_stats(pred, fix_xy, um_f)
                        rec['true_um'] = st['median']
                        rec['true_p90_um'] = st['p90']
                        rec['true_max_um'] = st['max']
                        rt = metrics.patina_inverse(tf, pred)
                        rec['inverse_consistency_um'] = metrics.inverse_consistency_um(pred, rt, mov_xy, um_m)
    finally:
        shutil.rmtree(work, ignore_errors=True)

    _save_record(out_dir, rec)
    print(
        tool_key,
        rec['id'],
        rec['kind'],
        rec['status'],
        f"true={rec['true_um']}",
        f"stated={rec['stated_um']}",
        f"fold={rec['fold_pct']}%",
        f"rss={rec['peak_rss_mb']}MB",
        f"{rec['seconds']}s",
        flush=True,
    )
    return rec


# ---------------------------------------------------------------------------
# VALIS isolated subprocess worker & parent controller (default & micro)
# ---------------------------------------------------------------------------

def _valis_worker_main(pair_json_path, mode, out_json_path):
    """Executed inside a fresh child Python process for one pair + mode."""
    j = json.load(open(pair_json_path))
    pairs_dir = os.path.join(ROOT, 'pairs')
    fixed_src = os.path.abspath(os.path.join(pairs_dir, j['fixed']))
    moving_src = os.path.abspath(os.path.join(pairs_dir, j['moving']))

    from valis import registration  # lazy import inside isolated child

    work = tempfile.mkdtemp(prefix='valis-blind-', dir=os.path.join(ROOT, 'v2-tmp'))
    src = os.path.join(work, 'src')
    dst = os.path.join(work, 'dst')
    os.makedirs(src)
    os.makedirs(dst)
    fixed_name = 'slide_fixed.ome.tif'
    moving_name = 'slide_moving.ome.tif'
    os.symlink(fixed_src, os.path.join(src, fixed_name))
    os.symlink(moving_src, os.path.join(src, moving_name))

    result = dict(
        status='error_internal',
        has_transform=False,
        error_msg=None,
        rigid_stated_um=None,
        non_rigid_stated_um=None,
        rigid_true_um=None,
        rigid_true_p90_um=None,
        rigid_true_max_um=None,
        non_rigid_true_um=None,
        non_rigid_true_p90_um=None,
        non_rigid_true_max_um=None,
        inverse_consistency_um=None,
        fold_pct=None,
        area_p95_pct=None,
        max_shear_p95=None,
        valid_grid_nodes=0,
        reg_seconds=None,
    )
    t_reg = time.monotonic()
    try:
        valis_kw = dict(
            reference_img_f=fixed_name,
            align_to_reference=True,
            imgs_ordered=True,
        )
        if mode == 'highres':
            valis_kw['max_non_rigid_registration_dim_px'] = 4096
        reg = registration.Valis(src, dst, **valis_kw)
        rigid, _, err_df = reg.register()
        if rigid is None or err_df is None or len(err_df) == 0:
            result['status'] = 'error_internal'
            result['error_msg'] = 'VALIS register() returned no registration'
        else:
            if mode == 'micro':
                # Note: valis-wsi 1.2.0 registration.py:4058 has an upstream bug where
                # `prep_images_for_large_non_rigid_registration(updating_non_rigid=True)`
                # reuses the stale loop variable `dxdy`, doubling or cancelling the warp.
                _, err_df_micro = reg.register_micro(
                    max_non_rigid_registration_dim_px=4096,
                    reference_img_f=fixed_name,
                    align_to_reference=True,
                )
                if err_df_micro is not None and len(err_df_micro) > 0:
                    err_df = err_df_micro

            result['reg_seconds'] = round(time.monotonic() - t_reg, 2)
            # VALIS has no pass/fail verification gate -> status='not_verified', has_transform=True.
            result['status'] = 'not_verified'
            result['has_transform'] = True

            mrows = err_df[err_df['from'] == 'slide_moving']
            row = mrows.iloc[0] if len(mrows) else err_df.iloc[-1]
            result['rigid_stated_um'] = _float_or_none(row.get('rigid_D'))
            result['non_rigid_stated_um'] = _float_or_none(row.get('non_rigid_D'))

            fixed = reg.get_slide(fixed_name)
            moving = reg.get_slide(moving_name)

            # Canonical 16 um physical-grid Jacobian distortion via T_rigid(T_nr^{-1}(q)) - q.
            h, w, um_f, mask, _ = metrics.slide_shape_and_mask(fixed_src)
            um_m = metrics.pixel_um(moving_src)
            ign = metrics.tear_ignore_mask_1_8(j, (h, w), um_f)

            def valis_disp_px(q_xy):
                orig_shape = q_xy.shape
                q_flat = q_xy.reshape(-1, 2)
                p_nr = fixed.warp_xy_from_to(q_flat, moving, non_rigid=True)
                q_back = moving.warp_xy_from_to(p_nr, fixed, non_rigid=False)
                return (q_back - q_flat).reshape(orig_shape)

            dist = metrics.canonical_distortion(
                valis_disp_px,
                (h, w),
                um_f,
                tissue_mask_1_8=mask,
                ignore_mask_1_8=ign,
            )
            result['fold_pct'] = round(dist['fold_pct'], 4)
            result['area_p95_pct'] = round(dist['area_p95_pct'], 2)
            result['max_shear_p95'] = round(dist['max_shear_p95'], 4) if np.isfinite(dist['max_shear_p95']) else None
            result['valid_grid_nodes'] = dist['valid_nodes']

            if j['part'] != 'B':
                mov_xy, fix_xy = _load_landmarks(pairs_dir, j['id'])
                if mov_xy is not None:
                    pred_r = moving.warp_xy_from_to(mov_xy, fixed, non_rigid=False)
                    pred_nr = moving.warp_xy_from_to(mov_xy, fixed, non_rigid=True)
                    er = metrics.tre_stats(pred_r, fix_xy, um_f)
                    en = metrics.tre_stats(pred_nr, fix_xy, um_f)
                    result['rigid_true_um'] = er['median']
                    result['rigid_true_p90_um'] = er['p90']
                    result['rigid_true_max_um'] = er['max']
                    result['non_rigid_true_um'] = en['median']
                    result['non_rigid_true_p90_um'] = en['p90']
                    result['non_rigid_true_max_um'] = en['max']
                    rt_nr = fixed.warp_xy_from_to(pred_nr, moving, non_rigid=True)
                    result['inverse_consistency_um'] = metrics.inverse_consistency_um(pred_nr, rt_nr, mov_xy, um_m)
    except Exception as e:
        result['status'] = 'error_internal'
        result['error_msg'] = f'{type(e).__name__}: {e}'[:300]
    finally:
        shutil.rmtree(work, ignore_errors=True)
        try:
            registration.kill_jvm()
        except Exception:
            pass

    with open(out_json_path, 'w') as f:
        json.dump(result, f, indent=2)


def run_valis_pair(j, mode='default', timeout_s=DEFAULT_TIMEOUT_S):
    tool_key = f'valis-{mode}'
    out_dir_r = os.path.join(ROOT, 'v2-runs', f'{tool_key}-rigid')
    out_dir_nr = os.path.join(ROOT, 'v2-runs', f'{tool_key}-non_rigid')
    p_r = os.path.join(out_dir_r, f'{j["id"]}.json')
    p_nr = os.path.join(out_dir_nr, f'{j["id"]}.json')
    if os.path.exists(p_r) and os.path.exists(p_nr):
        return json.load(open(p_r)), json.load(open(p_nr))

    rec_r = _base_record(j, tool=tool_key, stage='rigid')
    rec_nr = _base_record(j, tool=tool_key, stage='non_rigid')

    work = tempfile.mkdtemp(prefix='valis-ipc-', dir=os.path.join(ROOT, 'v2-tmp'))
    try:
        pair_path = os.path.join(work, 'pair.json')
        worker_out = os.path.join(work, 'out.json')
        json.dump(j, open(pair_path, 'w'))
        cmd = [sys.executable, os.path.abspath(__file__), '--_valis-worker', pair_path, mode, worker_out]
        res = run_isolated(cmd, env=os.environ.copy(), timeout_s=timeout_s)

        for rec in (rec_r, rec_nr):
            rec['seconds'] = res['seconds']
            rec['peak_rss_mb'] = res['peak_rss_mb']

        if res['outcome'] != 'ok' or not os.path.exists(worker_out):
            st = res['outcome'] if res['outcome'] != 'ok' else 'error_internal'
            msg = (res['stderr'] or f"exit={res['returncode']}")[-300:]
            for rec in (rec_r, rec_nr):
                rec['status'] = st
                rec['error_msg'] = msg
        else:
            w = json.load(open(worker_out))
            rec_r['reg_seconds'] = _float_or_none(w.get('reg_seconds'))
            rec_r['status'] = w['status']
            rec_r['has_transform'] = bool(w['has_transform'])
            rec_r['transform_kind'] = 'affine' if w['has_transform'] else None
            rec_r['stated_um'] = w['rigid_stated_um']
            rec_r['true_um'] = w['rigid_true_um']
            rec_r['true_p90_um'] = w['rigid_true_p90_um']
            rec_r['true_max_um'] = w['rigid_true_max_um']
            rec_r['fold_pct'] = 0.0 if w['has_transform'] else None
            rec_r['area_p95_pct'] = 0.0 if w['has_transform'] else None
            rec_r['max_shear_p95'] = 0.0 if w['has_transform'] else None
            rec_r['error_msg'] = w['error_msg']

            rec_nr['reg_seconds'] = _float_or_none(w.get('reg_seconds'))
            rec_nr['status'] = w['status']
            rec_nr['has_transform'] = bool(w['has_transform'])
            rec_nr['transform_kind'] = 'warp' if w['has_transform'] else None
            rec_nr['warp_kept'] = bool(w['has_transform'])
            rec_nr['stated_um'] = w['non_rigid_stated_um']
            rec_nr['true_um'] = w['non_rigid_true_um']
            rec_nr['true_p90_um'] = w['non_rigid_true_p90_um']
            rec_nr['true_max_um'] = w['non_rigid_true_max_um']
            rec_nr['inverse_consistency_um'] = w['inverse_consistency_um']
            rec_nr['fold_pct'] = w['fold_pct']
            rec_nr['area_p95_pct'] = w['area_p95_pct']
            rec_nr['max_shear_p95'] = w['max_shear_p95']
            rec_nr['valid_grid_nodes'] = w['valid_grid_nodes']
            rec_nr['error_msg'] = w['error_msg']
    finally:
        shutil.rmtree(work, ignore_errors=True)

    _save_record(out_dir_r, rec_r)
    _save_record(out_dir_nr, rec_nr)
    print(
        tool_key,
        rec_nr['id'],
        rec_nr['kind'],
        rec_nr['status'],
        f"rigid={rec_r['true_um']}",
        f"nr={rec_nr['true_um']}",
        f"stated={rec_nr['stated_um']}",
        f"fold={rec_nr['fold_pct']}%",
        f"rss={rec_nr['peak_rss_mb']}MB",
        f"reg={rec_nr['reg_seconds']}s",
        f"wall={rec_nr['seconds']}s",
        flush=True,
    )
    return rec_r, rec_nr


def cross_check_rust_vs_python(pairs, method='non_rigid', timeout_s=DEFAULT_TIMEOUT_S):
    """Verify Python offline transform scoring matches Rust `examples/register` on live pairs."""
    pairs_dir = os.path.join(ROOT, 'pairs')
    checks = []
    for j in pairs:
        if j['part'] == 'B':
            continue
        fixed_src = os.path.abspath(os.path.join(pairs_dir, j['fixed']))
        moving_src = os.path.abspath(os.path.join(pairs_dir, j['moving']))
        csv_path = os.path.abspath(os.path.join(pairs_dir, f'{j["id"]}.csv'))
        work = tempfile.mkdtemp(prefix='crosscheck-', dir=os.path.join(ROOT, 'v2-tmp'))
        try:
            tf_path = os.path.join(work, 'transform.json')
            res = run_isolated(
                [RUN, fixed_src, moving_src, method, csv_path],
                env=os.environ | {'PATINA_SAVE_TRANSFORM': tf_path},
                timeout_s=timeout_s,
            )
            if res['outcome'] != 'ok':
                raise RuntimeError(f"crosscheck failed on {j['id']}: {res['stderr'][-300:]}")
            raw = json.loads(res['stdout'])
            tf = json.load(open(tf_path))
            um_f = metrics.pixel_um(fixed_src, j)
            mov_xy, fix_xy = _load_landmarks(pairs_dir, j['id'])
            py_st = metrics.tre_stats(metrics.patina_forward(tf, mov_xy), fix_xy, um_f)
            item = dict(
                id=j['id'],
                method=method,
                rust_median_um=round(float(raw['tre_um_median']), 4),
                python_median_um=round(float(py_st['median']), 4),
                median_diff_um=round(abs(float(raw['tre_um_median']) - float(py_st['median'])), 4),
                rust_p90_um=round(float(raw['tre_um_p90']), 4),
                python_p90_um=round(float(py_st['p90']), 4),
                p90_diff_um=round(abs(float(raw['tre_um_p90']) - float(py_st['p90'])), 4),
            )
            checks.append(item)
            print('crosscheck', item, flush=True)
        finally:
            shutil.rmtree(work, ignore_errors=True)
    return checks


def run_repeatability(pairs, repeats=3, out_csv=None, timeout_s=DEFAULT_TIMEOUT_S):
    """Run Patina non_rigid and VALIS default `repeats` times uncached to measure spread & reg_seconds.

    Merges into `out_csv` (keyed by `(id, tool, repeat)`) and flushes after each row so
    pairs can be run in separate short invocations without losing progress.
    """
    existing = {}
    if out_csv and os.path.exists(out_csv):
        with open(out_csv, newline='') as f:
            for r in csv.DictReader(f):
                existing[(r['id'], r['tool'], int(r['repeat']))] = r

    fieldnames = [
        'id', 'part', 'kind', 'tool', 'stage', 'repeat', 'status',
        'true_um', 'true_p90_um', 'stated_um', 'fold_pct',
        'reg_seconds', 'wall_seconds', 'peak_rss_mb',
    ]

    def _flush():
        if not out_csv or not existing:
            return
        os.makedirs(os.path.dirname(os.path.abspath(out_csv)), exist_ok=True)
        ordered = [existing[k] for k in sorted(existing.keys())]
        with open(out_csv, 'w', newline='') as f:
            w = csv.DictWriter(f, fieldnames)
            w.writeheader()
            w.writerows(
                {k: round(v, 4) if isinstance(v, float) else v for k, v in r.items()}
                for r in ordered
            )

    rows = []
    for j in pairs:
        for rep in range(1, repeats + 1):
            for tool_name in ('patina', 'valis-default'):
                tmp_runs = tempfile.mkdtemp(prefix=f'rep-{j["id"]}-{rep}-', dir=os.path.join(ROOT, 'v2-tmp'))
                try:
                    if tool_name == 'patina':
                        rec = _run_patina_uncached(j, 'non_rigid', tmp_runs, timeout_s)
                    else:
                        _, rec = _run_valis_uncached(j, 'default', tmp_runs, timeout_s)
                    row = dict(
                        id=j['id'],
                        part=j['part'],
                        kind=j['kind'],
                        tool=rec['tool'],
                        stage=rec['stage'],
                        repeat=rep,
                        status=rec['status'],
                        true_um=rec['true_um'],
                        true_p90_um=rec['true_p90_um'],
                        stated_um=rec['stated_um'],
                        fold_pct=rec['fold_pct'],
                        reg_seconds=rec['reg_seconds'],
                        wall_seconds=rec['seconds'],
                        peak_rss_mb=rec['peak_rss_mb'],
                    )
                    rows.append(row)
                    existing[(row['id'], row['tool'], int(row['repeat']))] = row
                    _flush()
                    print('repeat', row, flush=True)
                finally:
                    shutil.rmtree(tmp_runs, ignore_errors=True)
    return rows


def _run_patina_uncached(j, method, tmp_out_dir, timeout_s):
    pairs_dir = os.path.join(ROOT, 'pairs')
    fixed_src = os.path.abspath(os.path.join(pairs_dir, j['fixed']))
    moving_src = os.path.abspath(os.path.join(pairs_dir, j['moving']))
    rec = _base_record(j, tool='patina', stage=method)
    anon_fixed = os.path.join(tmp_out_dir, 'slide_fixed.ome.tif')
    anon_moving = os.path.join(tmp_out_dir, 'slide_moving.ome.tif')
    tf_path = os.path.join(tmp_out_dir, 'transform.json')
    os.symlink(fixed_src, anon_fixed)
    os.symlink(moving_src, anon_moving)
    res = run_isolated([RUN, anon_fixed, anon_moving, method], env=os.environ | {'PATINA_SAVE_TRANSFORM': tf_path}, timeout_s=timeout_s)
    rec['seconds'] = res['seconds']
    rec['peak_rss_mb'] = res['peak_rss_mb']
    if res['outcome'] != 'ok':
        rec['status'] = res['outcome']
        return rec
    raw = json.loads(res['stdout'])
    rec['reg_seconds'] = _float_or_none(raw.get('seconds'))
    rec['status'] = metrics.map_patina_status(raw.get('status'))
    rec['stated_um'] = _float_or_none(raw.get('error'))
    if os.path.exists(tf_path) and rec['status'] != 'refused':
        tf = json.load(open(tf_path))
        rec['has_transform'] = True
        h, w, um_f, mask, _ = metrics.slide_shape_and_mask(fixed_src)
        ign = metrics.tear_ignore_mask_1_8(j, (h, w), um_f)
        dist = metrics.canonical_distortion(lambda q: metrics.patina_nonrigid_disp_px(tf, q), (h, w), um_f, mask, ign)
        rec['fold_pct'] = round(dist['fold_pct'], 4)
        if j['part'] != 'B':
            mov_xy, fix_xy = _load_landmarks(pairs_dir, j['id'])
            if mov_xy is not None:
                st = metrics.tre_stats(metrics.patina_forward(tf, mov_xy), fix_xy, um_f)
                rec['true_um'], rec['true_p90_um'] = st['median'], st['p90']
    return rec


def _run_valis_uncached(j, mode, tmp_out_dir, timeout_s):
    tool_key = f'valis-{mode}'
    rec_r = _base_record(j, tool=tool_key, stage='rigid')
    rec_nr = _base_record(j, tool=tool_key, stage='non_rigid')
    pair_path = os.path.join(tmp_out_dir, 'pair.json')
    worker_out = os.path.join(tmp_out_dir, 'out.json')
    json.dump(j, open(pair_path, 'w'))
    cmd = [sys.executable, os.path.abspath(__file__), '--_valis-worker', pair_path, mode, worker_out]
    res = run_isolated(cmd, env=os.environ.copy(), timeout_s=timeout_s)
    for rec in (rec_r, rec_nr):
        rec['seconds'] = res['seconds']
        rec['peak_rss_mb'] = res['peak_rss_mb']
    if res['outcome'] != 'ok' or not os.path.exists(worker_out):
        st = res['outcome'] if res['outcome'] != 'ok' else 'error_internal'
        rec_r['status'] = rec_nr['status'] = st
        return rec_r, rec_nr
    w = json.load(open(worker_out))
    for rec in (rec_r, rec_nr):
        rec['reg_seconds'] = _float_or_none(w.get('reg_seconds'))
        rec['status'] = w['status']
        rec['has_transform'] = bool(w['has_transform'])
    rec_nr['stated_um'] = w['non_rigid_stated_um']
    rec_nr['true_um'] = w['non_rigid_true_um']
    rec_nr['true_p90_um'] = w['non_rigid_true_p90_um']
    rec_nr['fold_pct'] = w['fold_pct']
    return rec_r, rec_nr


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
    os.makedirs(os.path.join(ROOT, 'v2-runs'), exist_ok=True)
    os.makedirs(os.path.join(ROOT, 'v2-tmp'), exist_ok=True)
    if len(sys.argv) >= 5 and sys.argv[1] == '--_valis-worker':
        _valis_worker_main(sys.argv[2], sys.argv[3], sys.argv[4])
        raise SystemExit

    if len(sys.argv) < 2:
        print('Usage: python run_v2.py <patina|patina-similarity|patina-non_rigid|valis-default|valis-highres|all|repeat|crosscheck> ...')
        raise SystemExit(2)

    target = sys.argv[1]
    if target == 'crosscheck':
        pairs = chosen_pairs(sys.argv[2:])
        checks = cross_check_rust_vs_python(pairs)
        meta = collect_provenance()
        meta['rust_vs_python_crosscheck'] = checks
        meta_path = os.path.join(HERE, 'results', 'v2_dev_meta.json')
        os.makedirs(os.path.dirname(meta_path), exist_ok=True)
        json.dump(meta, open(meta_path, 'w'), indent=2)
        raise SystemExit
    if target == 'repeat':
        n_rep = int(sys.argv[2])
        pairs = chosen_pairs(sys.argv[3:])
        out_csv = os.path.join(HERE, 'results', 'v2_dev_repeat.csv')
        run_repeatability(pairs, repeats=n_rep, out_csv=out_csv)
        raise SystemExit

    pairs = chosen_pairs(sys.argv[2:])
    for j in pairs:
        if target in ('patina', 'patina-similarity', 'all'):
            run_patina_pair(j, 'similarity')
        if target in ('patina', 'patina-non_rigid', 'all'):
            run_patina_pair(j, 'non_rigid')
        if target in ('valis-default', 'all'):
            run_valis_pair(j, 'default')
        if target in ('valis-highres', 'all'):
            if j['part'] != 'B' or target == 'valis-highres':
                run_valis_pair(j, 'highres')
        if target == 'valis-micro':
            run_valis_pair(j, 'micro')
