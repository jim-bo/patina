"""Blind, fault-isolated ACROBAT validation runner & landmark-only CSV exporter.

Reads pairs directly from SND 2022-190-1 `valid.zip` (CC BY 4.0) one pair at a
time into a temporary working directory (avoiding ~25 GB of permanent unpacked
TIFFs), runs Patina (`similarity`, `non_rigid`) and VALIS 1.2.0 default
(`valis-default`) in isolated subprocesses with anonymized filenames, saves
lossless offline transforms (`transform.json` for Patina, `.npz` for VALIS),
computes canonical 16 um physical-grid distortion, and exports strictly
landmark-only CSV files (`point_id,he_x,he_y`) once the public source-landmark
CSV (`acrobat_validation_points_public_1_of_1.csv`) is available.

Usage:
    python run_acrobat.py patina [case_id ...]
    python run_acrobat.py patina-non_rigid [case_id ...]
    python run_acrobat.py patina-similarity [case_id ...]
    python run_acrobat.py valis-default [case_id ...]
    python run_acrobat.py all [case_id ...]
    python run_acrobat.py export-csv <method> <points.csv> <out.csv>
    python run_acrobat.py summary

Environment:
    REG_BENCH    Benchmark data root (default: /tmp/registration-benchmark)
    ACROBAT_DIR  Directory with valid.zip and df_acrobat_meta.csv
                 (default: $REG_BENCH/acrobat)
    REGISTER     Path to Patina register binary
    TIMEOUT_S    Per-pair timeout in seconds (default: 600)
    SHARD        Shard spec k/n (default: 1/1)
"""
import csv
import json
import os
import shutil
import sys
import tempfile
import time
import zipfile
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, '..', '..')
ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')
ACROBAT_DIR = os.environ.get('ACROBAT_DIR', os.path.join(ROOT, 'acrobat'))
RUN = os.environ.get('REGISTER', os.path.join(REPO, 'target', 'release', 'examples', 'register'))
DEFAULT_TIMEOUT_S = int(os.environ.get('TIMEOUT_S', '600'))

sys.path.insert(0, HERE)
import metrics  # noqa: E402
import run_v2   # noqa: E402

DATASET_ID = 'acrobat-val'
ORGAN = 'breast'
CANCER = 'primary breast cancer'
LABEL_SOURCE = 'dataset table (SND 2022-190-1 df_acrobat_meta.csv)'


# ---------------------------------------------------------------------------
# ACROBAT validation pair table (from SND df_acrobat_meta.csv)
# ---------------------------------------------------------------------------

def load_val_pairs(acrobat_dir=ACROBAT_DIR):
    """Return sorted list of 100 ACROBAT validation pair dicts (anon_id 0..99)."""
    meta_path = os.path.join(acrobat_dir, 'df_acrobat_meta.csv')
    if not os.path.exists(meta_path):
        raise FileNotFoundError(f'Missing {meta_path}')

    by_id = {}
    with open(meta_path, newline='') as f:
        for row in csv.DictReader(f):
            if row.get('set') != 'val':
                continue
            cid = int(row['anon_id'])
            by_id.setdefault(cid, []).append(row)

    pairs = []
    for cid in sorted(by_id):
        rows = by_id[cid]
        he_rows = [r for r in rows if r['stain'].upper() == 'HE']
        ihc_rows = [r for r in rows if r['stain'].upper() != 'HE']
        if len(he_rows) != 1 or len(ihc_rows) != 1:
            raise ValueError(f'ACROBAT val case {cid}: expected 1 HE + 1 IHC, got {len(he_rows)}/{len(ihc_rows)}')
        he, ihc = he_rows[0], ihc_rows[0]
        pairs.append(dict(
            id=f'ACROBAT-{cid:03d}',
            anon_id=cid,
            part='real',
            kind='acrobat-val',
            organ=ORGAN,
            cancer=CANCER,
            label_source=LABEL_SOURCE,
            stain_fixed='HE',
            stain_moving=ihc['stain'],
            scanner_vendor=he['vendor'],
            scanner_model_he=he['model'],
            scanner_model_ihc=ihc['model'],
            fixed_name=he['filename'],
            moving_name=ihc['filename'],
            mpp_he=float(he['mpp_lvl_0']),
            mpp_ihc=float(ihc['mpp_lvl_0']),
            slides=[he['filename'], ihc['filename']],
        ))
    return pairs


def extract_pair_from_zip(zip_path, pair, dest_dir):
    """Extract fixed (HE) and moving (IHC) TIFFs with anonymized filenames."""
    fixed_out = os.path.join(dest_dir, 'slide_fixed.tif')
    moving_out = os.path.join(dest_dir, 'slide_moving.tif')
    with zipfile.ZipFile(zip_path, 'r') as zf:
        for member_name, out_path in (
            (f"valid/{pair['fixed_name']}", fixed_out),
            (f"valid/{pair['moving_name']}", moving_out),
        ):
            with zf.open(member_name) as src, open(out_path, 'wb') as dst:
                shutil.copyfileobj(src, dst, length=8 * 1024 * 1024)
    return fixed_out, moving_out


def _base_acrobat_record(pair, tool, stage):
    rec = run_v2._base_record(pair, tool=tool, stage=stage)
    rec['dataset'] = DATASET_ID
    rec['anon_id'] = pair['anon_id']
    rec['organ'] = pair['organ']
    rec['cancer'] = pair['cancer']
    rec['label_source'] = pair['label_source']
    rec['stain_fixed'] = pair['stain_fixed']
    rec['stain_moving'] = pair['stain_moving']
    rec['scanner_model'] = pair['scanner_model_he']
    rec['mpp_he'] = pair['mpp_he']
    rec['mpp_ihc'] = pair['mpp_ihc']
    rec['patina_unit'] = None
    return rec


# ---------------------------------------------------------------------------
# Offline VALIS transform serialization & exact replay
# ---------------------------------------------------------------------------

def save_valis_transform_npz(path, moving_slide, fixed_slide, mpp_he, mpp_ihc):
    """Persist exact parameters needed by valis.warp_tools.warp_xy_from_to."""
    def _arr_or_empty(v):
        if v is None:
            return np.zeros((0,), dtype=np.float32)
        return np.asarray(v, dtype=np.float32)

    os.makedirs(os.path.dirname(path), exist_ok=True)
    np.savez_compressed(
        path,
        from_M=np.asarray(moving_slide.M, dtype=np.float64),
        from_transformation_dst_shape_rc=np.asarray(moving_slide.reg_img_shape_rc, dtype=np.int64),
        from_transformation_src_shape_rc=np.asarray(moving_slide.processed_img_shape_rc, dtype=np.int64),
        from_dst_shape_rc=np.asarray(moving_slide.aligned_slide_shape_rc, dtype=np.int64),
        from_src_shape_rc=np.asarray(moving_slide.slide_dimensions_wh[0][::-1], dtype=np.int64),
        from_fwd_dxdy=_arr_or_empty(moving_slide.fwd_dxdy),
        to_M=np.asarray(fixed_slide.M, dtype=np.float64),
        to_transformation_src_shape_rc=np.asarray(fixed_slide.processed_img_shape_rc, dtype=np.int64),
        to_transformation_dst_shape_rc=np.asarray(fixed_slide.reg_img_shape_rc, dtype=np.int64),
        to_src_shape_rc=np.asarray(fixed_slide.slide_dimensions_wh[0][::-1], dtype=np.int64),
        to_dst_shape_rc=np.asarray(moving_slide.aligned_slide_shape_rc, dtype=np.int64),
        to_bk_dxdy=_arr_or_empty(fixed_slide.bk_dxdy),
        mpp_he=np.asarray([mpp_he], dtype=np.float64),
        mpp_ihc=np.asarray([mpp_ihc], dtype=np.float64),
    )


def warp_valis_npz(npz_path, xy_px, non_rigid=True):
    """Exact offline replay of VALIS Slide.warp_xy_from_to at level 0."""
    from valis import warp_tools
    d = np.load(npz_path)
    from_fwd = d['from_fwd_dxdy'] if (non_rigid and d['from_fwd_dxdy'].size > 0) else None
    to_bk = d['to_bk_dxdy'] if (non_rigid and d['to_bk_dxdy'].size > 0) else None
    return warp_tools.warp_xy_from_to(
        xy=np.asarray(xy_px, dtype=np.float64),
        from_M=d['from_M'],
        from_transformation_dst_shape_rc=d['from_transformation_dst_shape_rc'],
        from_transformation_src_shape_rc=d['from_transformation_src_shape_rc'],
        from_dst_shape_rc=d['from_dst_shape_rc'],
        from_src_shape_rc=d['from_src_shape_rc'],
        from_fwd_dxdy=from_fwd,
        to_M=d['to_M'],
        to_transformation_src_shape_rc=d['to_transformation_src_shape_rc'],
        to_transformation_dst_shape_rc=d['to_transformation_dst_shape_rc'],
        to_src_shape_rc=d['to_src_shape_rc'],
        to_dst_shape_rc=d['to_dst_shape_rc'],
        to_bk_dxdy=to_bk,
    )


# ---------------------------------------------------------------------------
# Patina blind runner for ACROBAT
# ---------------------------------------------------------------------------

def run_patina_case(pair, method, acrobat_dir=ACROBAT_DIR, timeout_s=DEFAULT_TIMEOUT_S):
    tool_key = f'acrobat-patina-{method}'
    out_dir = os.path.join(ROOT, 'v2-runs', tool_key)
    out_path = os.path.join(out_dir, f'{pair["id"]}.json')
    if os.path.exists(out_path):
        with open(out_path) as f:
            return json.load(f)

    zip_path = os.path.join(acrobat_dir, 'valid.zip')
    rec = _base_acrobat_record(pair, tool='patina', stage=method)
    tmp_root = os.path.join(ROOT, 'v2-tmp')
    os.makedirs(tmp_root, exist_ok=True)
    work = tempfile.mkdtemp(prefix='acrobat-patina-', dir=tmp_root)
    try:
        fixed_tif, moving_tif = extract_pair_from_zip(zip_path, pair, work)
        tf_path = os.path.join(work, 'transform.json')

        env = os.environ | {'PATINA_SAVE_TRANSFORM': tf_path}
        res = run_v2.run_isolated([RUN, fixed_tif, moving_tif, method], env=env, timeout_s=timeout_s)
        rec['seconds'] = res['seconds']
        rec['peak_rss_mb'] = res['peak_rss_mb']

        if res['outcome'] != 'ok':
            rec['status'] = res['outcome']
            rec['error_msg'] = (res['stderr'] or f"exit={res['returncode']}")[-300:]
        else:
            raw = json.loads(res['stdout'])
            rec['reg_seconds'] = run_v2._float_or_none(raw.get('seconds'))
            rec['status'] = metrics.map_patina_status(raw.get('status'))
            rec['patina_unit'] = raw.get('unit')
            # If Patina read pixel spacing as px (unit != 'um'), convert stated error to um via mpp_he.
            scale_um = 1.0 if raw.get('unit') == 'um' else pair['mpp_he']
            err_med = run_v2._float_or_none(raw.get('error'))
            err_p90 = run_v2._float_or_none(raw.get('error_p90'))
            rec['stated_um'] = round(err_med * scale_um, 4) if err_med is not None else None
            rec['stated_p90_um'] = round(err_p90 * scale_um, 4) if err_p90 is not None else None
            rec['transform_kind'] = raw.get('transform_kind')
            rec['places_checked'] = raw.get('places_checked')
            rec['places_matched'] = raw.get('places_matched')
            rec['inliers'] = raw.get('inliers')
            if method == 'non_rigid':
                rec['warp_kept'] = raw.get('transform_kind') == 'warp'

            if os.path.exists(tf_path) and rec['status'] != 'refused':
                with open(tf_path) as f:
                    tf = json.load(f)
                rec['has_transform'] = True
                tf_archive = os.path.join(ROOT, 'v2-transforms', tool_key)
                os.makedirs(tf_archive, exist_ok=True)
                shutil.copyfile(tf_path, os.path.join(tf_archive, f'{pair["id"]}.json'))

                h, w, um_f, mask, _ = metrics.slide_shape_and_mask(fixed_tif, um_override=pair['mpp_he'])
                dist = metrics.canonical_distortion(
                    lambda q: metrics.patina_nonrigid_disp_px(tf, q),
                    (h, w),
                    um_f,
                    tissue_mask_1_8=mask,
                )
                rec['fold_pct'] = round(dist['fold_pct'], 4)
                rec['area_p95_pct'] = round(dist['area_p95_pct'], 2)
                rec['max_shear_p95'] = round(dist['max_shear_p95'], 4) if np.isfinite(dist['max_shear_p95']) else None
                rec['valid_grid_nodes'] = dist['valid_nodes']
    finally:
        shutil.rmtree(work, ignore_errors=True)

    run_v2._save_record(out_dir, rec)
    print(
        tool_key,
        rec['id'],
        pair['stain_moving'],
        rec['status'],
        f"kind={rec['transform_kind']}",
        f"unit={rec['patina_unit']}",
        f"stated={rec['stated_um']}",
        f"fold={rec['fold_pct']}%",
        f"rss={rec['peak_rss_mb']}MB",
        f"{rec['seconds']}s",
        flush=True,
    )
    return rec


# ---------------------------------------------------------------------------
# VALIS default blind runner for ACROBAT
# ---------------------------------------------------------------------------

def _valis_acrobat_worker(pair_json_path, zip_path, tf_npz_path, out_json_path):
    with open(pair_json_path) as f:
        pair = json.load(f)

    from valis import registration

    tmp_root = os.path.join(ROOT, 'v2-tmp')
    os.makedirs(tmp_root, exist_ok=True)
    work = tempfile.mkdtemp(prefix='acrobat-valis-', dir=tmp_root)
    src = os.path.join(work, 'src')
    dst = os.path.join(work, 'dst')
    os.makedirs(src)
    os.makedirs(dst)

    result = dict(
        status='error_internal',
        has_transform=False,
        error_msg=None,
        rigid_stated_um=None,
        non_rigid_stated_um=None,
        fold_pct=None,
        area_p95_pct=None,
        max_shear_p95=None,
        valid_grid_nodes=0,
        reg_seconds=None,
        npz_replay_max_err_px=None,
    )
    try:
        fixed_tif, moving_tif = extract_pair_from_zip(zip_path, pair, src)
        fixed_name = os.path.basename(fixed_tif)
        moving_name = os.path.basename(moving_tif)

        t_reg = time.monotonic()
        reg = registration.Valis(
            src,
            dst,
            reference_img_f=fixed_name,
            align_to_reference=True,
            imgs_ordered=True,
        )
        rigid, _, err_df = reg.register()
        if rigid is None or err_df is None or len(err_df) == 0:
            result['status'] = 'error_internal'
            result['error_msg'] = 'VALIS register() returned no registration'
        else:
            result['reg_seconds'] = round(time.monotonic() - t_reg, 2)
            result['status'] = 'not_verified'
            result['has_transform'] = True

            mrows = err_df[err_df['from'] == 'slide_moving']
            row = mrows.iloc[0] if len(mrows) else err_df.iloc[-1]
            result['rigid_stated_um'] = run_v2._float_or_none(row.get('rigid_D'))
            result['non_rigid_stated_um'] = run_v2._float_or_none(row.get('non_rigid_D'))

            fixed = reg.get_slide(fixed_name)
            moving = reg.get_slide(moving_name)

            save_valis_transform_npz(tf_npz_path, moving, fixed, pair['mpp_he'], pair['mpp_ihc'])

            # Speed up post-registration canonical_distortion grid sampling (~26x faster than
            # VALIS's 10M-cell RectBivariateSpline fit, with 0.00000 px diff on ACROBAT-001).
            # Registration itself (above) and offline landmark export use untouched VALIS code.
            from scipy.ndimage import map_coordinates
            from valis import warp_tools

            def _fast_warp_xy_non_rigid(xy, dxdy, displacement_shape_rc=None):
                single_pt = xy.ndim == 1
                if single_pt:
                    xy = np.array([xy])
                r = np.clip(xy[:, 1], 0.0, dxdy[0].shape[0] - 1.0)
                c = np.clip(xy[:, 0], 0.0, dxdy[0].shape[1] - 1.0)
                dx = map_coordinates(dxdy[0], [r, c], order=1, mode='nearest')
                dy = map_coordinates(dxdy[1], [r, c], order=1, mode='nearest')
                nr_xy = np.column_stack([xy[:, 0] + dx, xy[:, 1] + dy])
                return nr_xy[0] if single_pt else nr_xy

            _orig_nr = warp_tools.warp_xy_non_rigid
            warp_tools.warp_xy_non_rigid = _fast_warp_xy_non_rigid
            try:
                h, w, um_f, mask, _ = metrics.slide_shape_and_mask(fixed_tif, um_override=pair['mpp_he'])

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
                )
            finally:
                warp_tools.warp_xy_non_rigid = _orig_nr
            result['fold_pct'] = round(dist['fold_pct'], 4)
            result['area_p95_pct'] = round(dist['area_p95_pct'], 2)
            result['max_shear_p95'] = round(dist['max_shear_p95'], 4) if np.isfinite(dist['max_shear_p95']) else None
            result['valid_grid_nodes'] = dist['valid_nodes']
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


def run_valis_case(pair, acrobat_dir=ACROBAT_DIR, timeout_s=DEFAULT_TIMEOUT_S):
    out_dir_r = os.path.join(ROOT, 'v2-runs', 'acrobat-valis-default-rigid')
    out_dir_nr = os.path.join(ROOT, 'v2-runs', 'acrobat-valis-default-non_rigid')
    p_r = os.path.join(out_dir_r, f'{pair["id"]}.json')
    p_nr = os.path.join(out_dir_nr, f'{pair["id"]}.json')
    if os.path.exists(p_r) and os.path.exists(p_nr):
        with open(p_r) as fr, open(p_nr) as fnr:
            return json.load(fr), json.load(fnr)

    zip_path = os.path.join(acrobat_dir, 'valid.zip')
    tf_npz_path = os.path.join(ROOT, 'v2-transforms', 'acrobat-valis-default', f'{pair["id"]}.npz')
    rec_r = _base_acrobat_record(pair, tool='valis-default', stage='rigid')
    rec_nr = _base_acrobat_record(pair, tool='valis-default', stage='non_rigid')

    tmp_root = os.path.join(ROOT, 'v2-tmp')
    os.makedirs(tmp_root, exist_ok=True)
    work = tempfile.mkdtemp(prefix='acrobat-valis-ipc-', dir=tmp_root)
    try:
        pair_path = os.path.join(work, 'pair.json')
        worker_out = os.path.join(work, 'out.json')
        with open(pair_path, 'w') as f:
            json.dump(pair, f)
        cmd = [
            sys.executable,
            os.path.abspath(__file__),
            '--_valis-worker',
            pair_path,
            zip_path,
            tf_npz_path,
            worker_out,
        ]
        res = run_v2.run_isolated(cmd, env=os.environ.copy(), timeout_s=timeout_s)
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
            with open(worker_out) as f:
                w = json.load(f)
            rec_r['reg_seconds'] = run_v2._float_or_none(w.get('reg_seconds'))
            rec_r['status'] = w['status']
            rec_r['has_transform'] = bool(w['has_transform'])
            rec_r['transform_kind'] = 'affine' if w['has_transform'] else None
            rec_r['stated_um'] = w['rigid_stated_um']
            rec_r['fold_pct'] = 0.0 if w['has_transform'] else None
            rec_r['area_p95_pct'] = 0.0 if w['has_transform'] else None
            rec_r['max_shear_p95'] = 0.0 if w['has_transform'] else None
            rec_r['error_msg'] = w['error_msg']

            rec_nr['reg_seconds'] = run_v2._float_or_none(w.get('reg_seconds'))
            rec_nr['status'] = w['status']
            rec_nr['has_transform'] = bool(w['has_transform'])
            rec_nr['transform_kind'] = 'warp' if w['has_transform'] else None
            rec_nr['warp_kept'] = bool(w['has_transform'])
            rec_nr['stated_um'] = w['non_rigid_stated_um']
            rec_nr['fold_pct'] = w['fold_pct']
            rec_nr['area_p95_pct'] = w['area_p95_pct']
            rec_nr['max_shear_p95'] = w['max_shear_p95']
            rec_nr['valid_grid_nodes'] = w['valid_grid_nodes']
            rec_nr['npz_replay_max_err_px'] = w.get('npz_replay_max_err_px')
            rec_nr['error_msg'] = w['error_msg']
    finally:
        shutil.rmtree(work, ignore_errors=True)

    run_v2._save_record(out_dir_r, rec_r)
    run_v2._save_record(out_dir_nr, rec_nr)
    print(
        'acrobat-valis-default',
        pair['id'],
        pair['stain_moving'],
        rec_nr['status'],
        f"fold={rec_nr['fold_pct']}%",
        f"replay_err={rec_nr.get('npz_replay_max_err_px')}px",
        f"rss={rec_nr['peak_rss_mb']}MB",
        f"{rec_nr['seconds']}s",
        flush=True,
    )
    return rec_r, rec_nr


# ---------------------------------------------------------------------------
# Strict landmark-only CSV export for ACROBAT Grand Challenge scoring
# ---------------------------------------------------------------------------

def export_landmark_csv(method, points_csv_path, out_csv_path, transforms_root=None):
    """Warp public IHC landmarks (um) to H&E (um) and write `point_id,he_x,he_y` only.

    Methods:
      - patina-non_rigid
      - patina-similarity
      - valis-default-non_rigid
      - valis-default-rigid
    """
    transforms_root = transforms_root or os.path.join(ROOT, 'v2-transforms')
    rows_by_case = {}
    ordered_point_ids = []
    with open(points_csv_path, newline='') as f:
        reader = csv.DictReader(f)
        for row in reader:
            cid = int(row['anon_id'])
            pid = row['point_id']
            ordered_point_ids.append((cid, pid, row))
            rows_by_case.setdefault(cid, []).append(row)

    preds = {}
    transformed_cases = 0
    fallback_case_ids = []

    for cid in sorted(rows_by_case):
        crows = rows_by_case[cid]
        pair_id = f'ACROBAT-{cid:03d}'
        ihc_xy_um = np.array([[float(r['ihc_x']), float(r['ihc_y'])] for r in crows], dtype=np.float64)
        mpp_ihc = np.array([float(r['mpp_ihc_10X']) for r in crows], dtype=np.float64)
        mpp_he = np.array([float(r['mpp_he_10X']) for r in crows], dtype=np.float64)
        ihc_xy_px = ihc_xy_um / mpp_ihc[:, None]

        he_xy_um = None
        if method in ('patina-non_rigid', 'patina-similarity'):
            tf_path = os.path.join(transforms_root, f'acrobat-{method}', f'{pair_id}.json')
            if os.path.exists(tf_path):
                with open(tf_path) as f:
                    tf = json.load(f)
                he_xy_px = metrics.patina_forward(tf, ihc_xy_px)
                he_xy_um = he_xy_px * mpp_he[:, None]
        elif method in ('valis-default-non_rigid', 'valis-default-rigid'):
            npz_path = os.path.join(transforms_root, 'acrobat-valis-default', f'{pair_id}.npz')
            if os.path.exists(npz_path):
                he_xy_px = warp_valis_npz(npz_path, ihc_xy_px, non_rigid=(method.endswith('non_rigid')))
                he_xy_um = he_xy_px * mpp_he[:, None]
        else:
            raise ValueError(f'Unknown method: {method}')

        if he_xy_um is None or not np.all(np.isfinite(he_xy_um)):
            # Uniform rule for both tools on refused/failed pairs: unaligned position
            # scaled between pixel sizes (identical to ihc_xy_um when mpp_ihc == mpp_he).
            he_xy_um = ihc_xy_px * mpp_he[:, None]
            fallback_case_ids.append(pair_id)
        else:
            transformed_cases += 1

        for r, (hx, hy) in zip(crows, he_xy_um):
            preds[r['point_id']] = (float(hx), float(hy))

    os.makedirs(os.path.dirname(os.path.abspath(out_csv_path)), exist_ok=True)
    with open(out_csv_path, 'w', newline='') as f:
        w = csv.writer(f)
        # Strictly landmark positions only (no filenames, images, or personal details).
        w.writerow(['point_id', 'he_x', 'he_y'])
        for _, pid, _ in ordered_point_ids:
            hx, hy = preds[pid]
            w.writerow([pid, f'{hx:.6f}', f'{hy:.6f}'])

    summary = dict(
        method=method,
        n_points=len(ordered_point_ids),
        n_cases=len(rows_by_case),
        transformed_cases=transformed_cases,
        fallback_cases=len(fallback_case_ids),
        fallback_case_ids=fallback_case_ids,
        out_csv=out_csv_path,
    )
    print(json.dumps(summary, indent=2), flush=True)
    return summary


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

def _select_pairs(pairs, args):
    if args:
        want = set()
        for a in args:
            a_u = a.upper()
            if a_u.startswith('ACROBAT-'):
                want.add(a_u)
            elif a.isdigit():
                want.add(f'ACROBAT-{int(a):03d}')
        pairs = [p for p in pairs if p['id'] in want]
    shard = os.environ.get('SHARD', '1/1')
    k, n = [int(x) for x in shard.split('/')]
    return [p for i, p in enumerate(pairs) if i % n == (k - 1)]


def print_summary():
    for key in ('acrobat-patina-similarity', 'acrobat-patina-non_rigid', 'acrobat-valis-default-rigid', 'acrobat-valis-default-non_rigid'):
        d = os.path.join(ROOT, 'v2-runs', key)
        if not os.path.isdir(d):
            print(f'{key}: 0 records')
            continue
        recs = []
        for fn in sorted(os.listdir(d)):
            if fn.endswith('.json'):
                with open(os.path.join(d, fn)) as f:
                    recs.append(json.load(f))
        from collections import Counter
        st = Counter(r['status'] for r in recs)
        secs = [r['seconds'] for r in recs if r.get('seconds') is not None]
        med_s = float(np.median(secs)) if secs else None
        folds = [r['fold_pct'] for r in recs if r.get('fold_pct') is not None]
        med_f = float(np.median(folds)) if folds else None
        print(f'{key}: n={len(recs)} statuses={dict(st)} med_s={med_s} med_fold%={med_f}')


def main(argv=None):
    argv = list(sys.argv[1:] if argv is None else argv)
    if len(argv) >= 5 and argv[0] == '--_valis-worker':
        _valis_acrobat_worker(argv[1], argv[2], argv[3], argv[4])
        return
    if not argv or argv[0] == 'summary':
        print_summary()
        return
    cmd = argv[0]
    rest = argv[1:]
    if cmd == 'export-csv':
        if len(rest) != 3:
            sys.exit('usage: run_acrobat.py export-csv <method> <points.csv> <out.csv>')
        export_landmark_csv(rest[0], rest[1], rest[2])
        return

    pairs = _select_pairs(load_val_pairs(), rest)
    print(f'ACROBAT validation: running {cmd} on {len(pairs)} pairs', flush=True)
    for pair in pairs:
        if cmd in ('patina', 'all'):
            run_patina_case(pair, 'similarity')
            run_patina_case(pair, 'non_rigid')
        elif cmd == 'patina-similarity':
            run_patina_case(pair, 'similarity')
        elif cmd == 'patina-non_rigid':
            run_patina_case(pair, 'non_rigid')
        if cmd in ('valis-default', 'all'):
            run_valis_case(pair)


if __name__ == '__main__':
    main()
