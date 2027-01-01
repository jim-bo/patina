"""Core metrics, offline transform scoring, canonical-grid distortion, and CIs
for the registration benchmark (v2.1).
"""
import math
import re
import numpy as np

STATUSES = (
    'verified',
    'not_verified',
    'refused',
    'error_internal',
    'oom',
    'timeout',
)

BIO_TIERS_UM = (
    ('subcellular', 5.0),
    ('cell_contact', 20.0),
    ('tissue_region', 50.0),
)

CANONICAL_GRID_UM = 16.0
SHARPNESS_EPS_UM = 1.0


# ---------------------------------------------------------------------------
# Slide metadata & tissue masks
# ---------------------------------------------------------------------------

def pixel_um(ome_path, pair_meta=None):
    """Microns per pixel of a slide, from pair JSON or OME-TIFF metadata."""
    if pair_meta and pair_meta.get('um_fixed') is not None:
        return float(pair_meta['um_fixed'])
    import tifffile
    with tifffile.TiffFile(ome_path) as tf:
        meta = tf.ome_metadata or ''
    m = re.search(r'PhysicalSizeX="([^"]+)"', meta)
    return float(m.group(1)) if m else 1.0


def slide_shape_and_mask(ome_path, um_override=None):
    """Return `(height, width, um, tissue_mask_1_8, is_fluorescence)` for a WSI TIFF.

    For pyramidal brightfield TIFFs (e.g. ACROBAT 10X WSIs), reads a low-res
    pyramid level when available instead of decoding the full level-0 raster.
    """
    import cv2
    import tifffile
    with tifffile.TiffFile(ome_path) as tf:
        meta = tf.ome_metadata or ''
        s0 = tf.series[0]
        levels = getattr(s0, 'levels', None) or [s0]
        lvl0_shape = levels[0].shape
        lvl0_dtype = levels[0].dtype
        # Brightfield YXS (H, W, 3) uint8 vs multiplex CYX (C, H, W) uint16.
        is_bf = len(lvl0_shape) == 3 and lvl0_shape[2] == 3 and lvl0_dtype == np.uint8
        if is_bf:
            is_fl = False
            h, w = int(lvl0_shape[0]), int(lvl0_shape[1])
            target_h, target_w = max(1, int(round(h / 8.0))), max(1, int(round(w / 8.0)))
            # Pick the smallest pyramid level (from series levels or TIFF pages)
            # that preserves aspect ratio and is still >= target_h x target_w.
            candidates = list(levels) + list(tf.pages)
            aspect0 = w / max(h, 1)
            chosen = levels[0]
            chosen_area = h * w
            for lv in candidates:
                sh = getattr(lv, 'shape', None)
                dt = getattr(lv, 'dtype', None)
                if (
                    sh is not None
                    and len(sh) == 3
                    and sh[2] == 3
                    and dt == np.uint8
                    and sh[0] >= target_h
                    and sh[1] >= target_w
                ):
                    asp = sh[1] / max(sh[0], 1)
                    if abs(asp - aspect0) / max(aspect0, 1e-6) <= 0.03:
                        area = int(sh[0]) * int(sh[1])
                        if area < chosen_area:
                            chosen = lv
                            chosen_area = area
            arr = chosen.asarray()
            s = cv2.resize(arr, (target_w, target_h), interpolation=cv2.INTER_AREA).astype(np.float32)
            g = cv2.GaussianBlur(s.max(2) - s.min(2), (0, 0), 2)
            mask = g > 18
        else:
            is_fl = True
            arr = tf.asarray()
            ch0 = arr[0] if arr.ndim == 3 else arr
            h, w = int(ch0.shape[0]), int(ch0.shape[1])
            s = cv2.resize(ch0, None, fx=1 / 8, fy=1 / 8, interpolation=cv2.INTER_AREA).astype(np.float32)
            g = cv2.GaussianBlur(np.log1p(np.maximum(s, 0.0)), (0, 0), 4)
            g = cv2.normalize(g, None, 0, 255, cv2.NORM_MINMAX).astype(np.uint8)
            mask = cv2.threshold(g, 0, 1, cv2.THRESH_OTSU)[1] > 0
    if um_override is not None:
        um = float(um_override)
    else:
        m = re.search(r'PhysicalSizeX="([^"]+)"', meta)
        um = float(m.group(1)) if m else 1.0
    return h, w, um, mask, is_fl


# ---------------------------------------------------------------------------
# Offline Patina Transform evaluation (exact match to patina-core/transform.rs)
# ---------------------------------------------------------------------------

def _apply_affine(m, pts):
    pts = np.asarray(pts, dtype=np.float64)
    x = m[0] * pts[..., 0] + m[1] * pts[..., 1] + m[2]
    y = m[3] * pts[..., 0] + m[4] * pts[..., 1] + m[5]
    return np.stack([x, y], axis=-1)


def _invert_affine(m):
    det = m[0] * m[4] - m[1] * m[3]
    if not np.isfinite(det) or abs(det) < 1e-12:
        return None
    a, b, d, e = m[4] / det, -m[1] / det, -m[3] / det, m[0] / det
    return [a, b, -(a * m[2] + b * m[5]), d, e, -(d * m[2] + e * m[5])]


def _field_at(field, q_xy):
    """Bilinear sample of a Patina DisplacementField at fixed level-0 pixels."""
    q = np.asarray(q_xy, dtype=np.float64)
    cols = int(field.get('cols', 0))
    rows = int(field.get('rows', 0))
    if cols == 0 or rows == 0:
        return np.zeros_like(q)
    dx = np.asarray(field['dx'], dtype=np.float64)
    dy = np.asarray(field['dy'], dtype=np.float64)
    if dx.size < cols * rows or dy.size < cols * rows:
        return np.zeros_like(q)
    dx = dx[: cols * rows].reshape(rows, cols)
    dy = dy[: cols * rows].reshape(rows, cols)
    ox, oy = float(field['origin'][0]), float(field['origin'][1])
    sx, sy = float(field['spacing'][0]), float(field['spacing'][1])
    gx = np.clip((q[..., 0] - ox) / sx, 0.0, float(cols - 1))
    gy = np.clip((q[..., 1] - oy) / sy, 0.0, float(rows - 1))
    x0 = np.floor(gx).astype(np.int64)
    y0 = np.floor(gy).astype(np.int64)
    x1 = np.minimum(x0 + 1, cols - 1)
    y1 = np.minimum(y0 + 1, rows - 1)
    tx = gx - x0
    ty = gy - y0

    def sample(v):
        top = v[y0, x0] * (1.0 - tx) + v[y0, x1] * tx
        bot = v[y1, x0] * (1.0 - tx) + v[y1, x1] * tx
        return top * (1.0 - ty) + bot * ty

    return np.stack([sample(dx), sample(dy)], axis=-1)


def patina_forward(transform_json, pts_xy):
    """Moving -> fixed level-0 pixels, matching `patina_core::Transform::forward`."""
    p = np.asarray(pts_xy, dtype=np.float64)
    kind = transform_json.get('kind', 'identity')
    if kind == 'identity':
        return p.copy()
    if kind == 'affine':
        return _apply_affine(transform_json['matrix'], p)
    if kind == 'warp':
        a = _apply_affine(transform_json['affine'], p)
        field = transform_json['field']
        q = a.copy()
        for _ in range(30):
            u = _field_at(field, q)
            nxt = a - u
            moved = np.hypot(nxt[..., 0] - q[..., 0], nxt[..., 1] - q[..., 1])
            q = nxt
            if np.all(moved < 1e-4):
                break
        return q
    if kind == 'chain':
        q = p.copy()
        for step in transform_json.get('steps', []):
            q = patina_forward(step, q)
        return q
    raise ValueError(f'Unknown transform kind: {kind}')


def patina_inverse(transform_json, pts_xy):
    """Fixed -> moving level-0 pixels, matching `patina_core::Transform::inverse`."""
    q = np.asarray(pts_xy, dtype=np.float64)
    kind = transform_json.get('kind', 'identity')
    if kind == 'identity':
        return q.copy()
    if kind == 'affine':
        inv = _invert_affine(transform_json['matrix'])
        return None if inv is None else _apply_affine(inv, q)
    if kind == 'warp':
        inv = _invert_affine(transform_json['affine'])
        if inv is None:
            return None
        u = _field_at(transform_json['field'], q)
        return _apply_affine(inv, q + u)
    if kind == 'chain':
        p = q.copy()
        for step in reversed(transform_json.get('steps', [])):
            p = patina_inverse(step, p)
            if p is None:
                return None
        return p
    raise ValueError(f'Unknown transform kind: {kind}')


def patina_nonrigid_disp_px(transform_json, q_xy_px):
    """Pure non-rigid backward displacement `u(q)` in fixed level-0 pixels.

    Satisfies `T_rigid(T_nr^{-1}(q)) = q + u(q)`. Zero for non-warp transforms.
    """
    q = np.asarray(q_xy_px, dtype=np.float64)
    if not isinstance(transform_json, dict):
        return np.zeros_like(q)
    kind = transform_json.get('kind', 'identity')
    if kind == 'warp':
        return _field_at(transform_json['field'], q)
    if kind == 'chain':
        # Compose T_linear(T_inv(q)) - q
        inv = patina_inverse(transform_json, q)
        if inv is None:
            return np.zeros_like(q)
        lin = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        for step in transform_json.get('steps', []):
            sk = step.get('kind', 'identity')
            m = step['matrix'] if sk == 'affine' else step['affine'] if sk == 'warp' else [1, 0, 0, 0, 1, 0]
            lin = [
                m[0] * lin[0] + m[1] * lin[3],
                m[0] * lin[1] + m[1] * lin[4],
                m[0] * lin[2] + m[1] * lin[5] + m[2],
                m[3] * lin[0] + m[4] * lin[3],
                m[3] * lin[1] + m[4] * lin[4],
                m[3] * lin[2] + m[4] * lin[5] + m[5],
            ]
        return _apply_affine(lin, inv) - q
    return np.zeros_like(q)


# ---------------------------------------------------------------------------
# TRE, inverse consistency, and canonical physical-grid Jacobian distortion
# ---------------------------------------------------------------------------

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


def inverse_consistency_um(fwd_xy, roundtrip_xy, orig_xy, um_moving):
    """Median round-trip inverse consistency error `||T^{-1}(T(p)) - p||` in µm."""
    if roundtrip_xy is None or fwd_xy is None:
        return None
    rt = np.asarray(roundtrip_xy, dtype=np.float64)
    orig = np.asarray(orig_xy, dtype=np.float64)
    d = np.hypot(rt[:, 0] - orig[:, 0], rt[:, 1] - orig[:, 1]) * float(um_moving)
    valid = d[np.isfinite(d)]
    return float(np.median(valid)) if len(valid) else None


def canonical_distortion(
    disp_fn,
    shape_hw,
    um_fixed,
    tissue_mask_1_8=None,
    ignore_mask_1_8=None,
    grid_um=CANONICAL_GRID_UM,
):
    """Tool-agnostic Jacobian distortion on a canonical physical grid (default 16 µm).

    `disp_fn(q_xy_px)` maps `(..., 2)` fixed level-0 pixel coordinates to pure
    non-rigid backward displacements `u(q)` in fixed level-0 pixels such that
    `f(q) = q + u(q)`.

    Returns `fold_pct`, `area_p95_pct`, `max_shear_p95`, and `valid_nodes`.
    """
    h, w = int(shape_hw[0]), int(shape_hw[1])
    um = float(um_fixed)
    step_px = float(grid_um) / um
    xs = np.arange(step_px * 0.5, w, step_px, dtype=np.float64)
    ys = np.arange(step_px * 0.5, h, step_px, dtype=np.float64)
    if len(xs) < 3 or len(ys) < 3:
        return dict(fold_pct=0.0, area_p95_pct=0.0, max_shear_p95=0.0, valid_nodes=0)

    yy, xx = np.meshgrid(ys, xs, indexing='ij')
    q_px = np.stack([xx, yy], axis=-1)
    u_px = np.asarray(disp_fn(q_px), dtype=np.float64)
    ux_um = u_px[..., 0] * um
    uy_um = u_px[..., 1] * um

    dux_dy, dux_dx = np.gradient(ux_um, grid_um, grid_um)
    duy_dy, duy_dx = np.gradient(uy_um, grid_um, grid_um)

    j00 = 1.0 + dux_dx
    j01 = dux_dy
    j10 = duy_dx
    j11 = 1.0 + duy_dy

    # Valid interior nodes (exclude 1-node border so central diffs are symmetric).
    valid = np.zeros(xx.shape, dtype=bool)
    valid[1:-1, 1:-1] = True

    if tissue_mask_1_8 is not None:
        mh, mw = tissue_mask_1_8.shape
        ix = np.clip((xx / 8.0).astype(np.int64), 0, mw - 1)
        iy = np.clip((yy / 8.0).astype(np.int64), 0, mh - 1)
        in_tissue = tissue_mask_1_8[iy, ix].astype(bool)
        if ignore_mask_1_8 is not None:
            igh, igw = ignore_mask_1_8.shape
            igx = np.clip((xx / 8.0).astype(np.int64), 0, igw - 1)
            igy = np.clip((yy / 8.0).astype(np.int64), 0, igh - 1)
            in_tissue = in_tissue & (~ignore_mask_1_8[igy, igx].astype(bool))
        # Require node and 4-neighbors to lie in valid tissue so central diffs don't cross tissue/cut boundaries.
        strict = (
            in_tissue[1:-1, 1:-1]
            & in_tissue[:-2, 1:-1]
            & in_tissue[2:, 1:-1]
            & in_tissue[1:-1, :-2]
            & in_tissue[1:-1, 2:]
        )
        valid_strict = np.zeros_like(valid)
        valid_strict[1:-1, 1:-1] = strict
        if valid_strict.sum() >= 9:
            valid = valid_strict
        else:
            valid = valid & in_tissue

    det = j00 * j11 - j01 * j10
    valid = valid & np.isfinite(det) & np.isfinite(j00) & np.isfinite(j01) & np.isfinite(j10) & np.isfinite(j11)
    n_valid = int(valid.sum())
    if n_valid == 0:
        return dict(fold_pct=0.0, area_p95_pct=0.0, max_shear_p95=0.0, valid_nodes=0)

    det_v = det[valid]
    fold_pct = float(np.mean(det_v <= 0.0) * 100.0)
    area_p95_pct = float(np.quantile(np.abs(det_v - 1.0), 0.95) * 100.0)

    # Exact closed-form 2x2 singular values for J^T J eigenvalues.
    a, b, c, d = j00[valid], j01[valid], j10[valid], j11[valid]
    s1_sq_plus_s2_sq = a * a + b * b + c * c + d * d
    disc = np.maximum((a * a + b * b - c * c - d * d) ** 2 + 4.0 * (a * c + b * d) ** 2, 0.0)
    sqrt_disc = np.sqrt(disc)
    lam1 = np.maximum(0.5 * (s1_sq_plus_s2_sq + sqrt_disc), 0.0)
    lam2 = np.maximum(0.5 * (s1_sq_plus_s2_sq - sqrt_disc), 0.0)
    sig1 = np.sqrt(lam1)
    sig2 = np.sqrt(lam2)
    pos = det_v > 0.0
    if np.any(pos):
        shear = sig1[pos] / np.maximum(sig2[pos], 1e-6) - 1.0
        max_shear_p95 = float(np.quantile(shear, 0.95))
    else:
        max_shear_p95 = float('inf')

    return dict(
        fold_pct=fold_pct,
        area_p95_pct=area_p95_pct,
        max_shear_p95=max_shear_p95,
        valid_nodes=n_valid,
    )


def tear_ignore_mask_1_8(pair_meta, shape_hw, um_fixed, buffer_um=64.0):
    """Reconstruct the tear-line + hole ignore mask at 1/8 scale for Part A `torn` pairs."""
    if pair_meta.get('kind') != 'torn':
        return None
    from make import SEED, KINDS, Move
    rng = np.random.default_rng([SEED, *map(ord, pair_meta['id'])])
    kw = KINDS['torn'](rng)
    mv = Move(rng, shape_hw, um_fixed, **kw)
    t = mv.tear
    if not t:
        return None
    h, w = shape_hw
    mh, mw = max(1, h // 8), max(1, w // 8)
    yy, xx = np.mgrid[0:mh, 0:mw] * 8.0 + 4.0
    pts = np.stack([xx, yy], axis=-1)
    buf_px = buffer_um / float(um_fixed)
    # Distance to tear plane in fixed space + tear hole radius + buffer.
    dist_line = np.abs((pts - t['at']) @ t['n'])
    in_tear = dist_line <= (buf_px + t['gap'] * 0.5)
    in_hole = np.hypot(pts[..., 0] - t['hole'][0], pts[..., 1] - t['hole'][1]) <= (t['radius'] + buf_px)
    return in_tear | in_hole


# ---------------------------------------------------------------------------
# Calibration, sharpness, risk-coverage, CIs & schema validation
# ---------------------------------------------------------------------------

def bounded_sharpness(stated_um, true_um, eps=SHARPNESS_EPS_UM):
    """Bounded log2 sharpness: `log2((stated + eps) / (true + eps))`.

    0 means exact; +1 means stated is ~2x too loose; negative means under-stated.
    Avoids division-by-zero blowup on synthetic 0.0 um pairs.
    """
    return math.log2((float(stated_um) + eps) / (float(true_um) + eps))


def clopper_pearson(k, n, alpha=0.05):
    """Exact binomial Clopper-Pearson intervals (both one-sided upper and two-sided)."""
    from scipy.stats import beta
    if n <= 0:
        return dict(one_sided_upper=1.0, two_sided=(0.0, 1.0))
    one_upper = 1.0 if k >= n else float(beta.ppf(1.0 - alpha, k + 1, n - k))
    two_lo = 0.0 if k <= 0 else float(beta.ppf(alpha / 2.0, k, n - k + 1))
    two_hi = 1.0 if k >= n else float(beta.ppf(1.0 - alpha / 2.0, k + 1, n - k))
    return dict(one_sided_upper=one_upper, two_sided=(two_lo, two_hi))


def cluster_bootstrap_ci(items, cluster_fn, stat_fn, n_boot=2000, alpha=0.05, seed=20261230):
    """Cluster-resampled percentile bootstrap CI (resamples whole patient clusters)."""
    if not items:
        return (None, None)
    clusters = {}
    for item in items:
        clusters.setdefault(cluster_fn(item), []).append(item)
    keys = sorted(clusters.keys())
    if len(keys) < 2:
        val = stat_fn(items)
        return (val, val)
    rng = np.random.default_rng(seed)
    boots = []
    for _ in range(n_boot):
        draw = rng.integers(0, len(keys), size=len(keys))
        sample = []
        for idx in draw:
            sample.extend(clusters[keys[idx]])
        v = stat_fn(sample)
        if v is not None and np.isfinite(v):
            boots.append(float(v))
    if not boots:
        return (None, None)
    lo = float(np.quantile(boots, alpha / 2.0))
    hi = float(np.quantile(boots, 1.0 - alpha / 2.0))
    return (lo, hi)


def _safe_quantile(vals, q):
    """Quantile that handles +inf entries cleanly without producing NaN."""
    s = sorted(float(v) for v in vals)
    n = len(s)
    if n == 0:
        return None
    if n == 1:
        return s[0]
    pos = float(q) * (n - 1)
    lo = int(math.floor(pos))
    hi = int(math.ceil(pos))
    if math.isinf(s[lo]) or math.isinf(s[hi]):
        return float('inf')
    if lo == hi:
        return s[lo]
    t = pos - lo
    return s[lo] * (1.0 - t) + s[hi] * t


def risk_coverage_curve(rows, stated_key, true_key, coverages=(0.5, 0.75, 0.9, 1.0)):
    """Selective prediction risk-coverage curve sorted by ascending stated error.

    Rows missing `stated_key` or `true_key` are placed at the end (worst certainty)
    with infinite true error when `true_key` is missing so failures are never hidden.
    """
    n = len(rows)
    if n == 0:
        return []
    ordered = sorted(
        rows,
        key=lambda r: (
            r.get(stated_key) is None,
            float(r[stated_key]) if r.get(stated_key) is not None else float('inf'),
        ),
    )
    out = []
    for cov in coverages:
        k = max(1, int(math.ceil(cov * n)))
        sub = ordered[:k]
        vals = [
            float(r[true_key]) if (r.get(true_key) is not None and np.isfinite(r[true_key])) else float('inf')
            for r in sub
        ]
        out.append(
            dict(
                coverage=k / n,
                n=k,
                median_tre=_safe_quantile(vals, 0.5),
                p90_tre=_safe_quantile(vals, 0.9),
            )
        )
    return out


def survivorship_summary(rows, key):
    """Report failure rate, conditional median/p90, and worst-case imputed median/p90."""
    n = len(rows)
    if n == 0:
        return dict(n=0, n_ok=0, fail_pct=0.0, cond_median=None, cond_p90=None, imputed_median=None, imputed_p90=None)
    ok = [float(r[key]) for r in rows if r.get(key) is not None and np.isfinite(r[key])]
    imputed = [float(r[key]) if (r.get(key) is not None and np.isfinite(r[key])) else float('inf') for r in rows]
    return dict(
        n=n,
        n_ok=len(ok),
        fail_pct=100.0 * (n - len(ok)) / n,
        cond_median=_safe_quantile(ok, 0.5) if ok else None,
        cond_p90=_safe_quantile(ok, 0.9) if ok else None,
        imputed_median=_safe_quantile(imputed, 0.5),
        imputed_p90=_safe_quantile(imputed, 0.9),
    )


def map_patina_status(raw_status):
    """Map Patina binary status string to the v2.1 unambiguous status enum."""
    if raw_status == 'verified':
        return 'verified'
    if raw_status == 'not_verified':
        return 'not_verified'
    if raw_status == 'failed':
        return 'refused'
    return 'error_internal'


def validate_record(rec):
    """Validate a v2.1 per-pair benchmark JSON record; raises ValueError on violation."""
    required = (
        'id',
        'part',
        'kind',
        'slides',
        'tool',
        'stage',
        'status',
        'has_transform',
        'seconds',
        'peak_rss_mb',
    )
    for k in required:
        if k not in rec:
            raise ValueError(f'Missing required field: {k}')
    if rec['status'] not in STATUSES:
        raise ValueError(f"Invalid status {rec['status']!r}; expected one of {STATUSES}")
    if not isinstance(rec['has_transform'], bool):
        raise ValueError('has_transform must be bool')
    for num_k in ('seconds', 'peak_rss_mb'):
        v = rec[num_k]
        if v is not None and (not isinstance(v, (int, float)) or not np.isfinite(v) or v < 0):
            raise ValueError(f'Invalid {num_k}: {v!r}')
    return True
