"""Blind, fault-isolated ANHIR colon cancer (COAD) pre-run inspector, runner, and scorer.

Dataset:
    ANHIR (Automatic Non-rigid Histological Image Registration), COAD subset
    Borovec et al., IEEE TMI 39(10):3042-3052 (2020), doi:10.1109/TMI.2020.2986331
    Licence: CC BY-NC-SA (no slides or landmark files may be committed to git;
    ask before putting any ANHIR slide picture in the repository).

Key benchmark rules implemented here:
    - Open pairs only: include only pairs with landmarks on both slides (hidden
      evaluation pairs without target landmarks are excluded).
    - Full-scale pixel spacing is 0.468 um/px (Borovec et al. 2020, Table I for
      COAD); when running on an ANHIR downscaled folder (e.g. scale-25pc),
      effective um/px is scaled accordingly (0.468 * 100 / scale_pct) and
      verified visually on landmarks before any run.
    - Frozen Patina settings (zero tuning before/during scoring).
    - Report median and 90th-percentile landmark error in um right next to error
      before alignment, keeping refused/failed/timed-out pairs in the counts.
    - Aggregate and compute 95% CIs by tissue set (not by pair, and never call
      tissue sets "patients" unless source documentation explicitly states so).
      Fewer than 15 open tissue sets are marked "too few so far".
    - Explicitly disclose beside VALIS numbers that VALIS's authors had the
      ANHIR images while developing VALIS.

Usage:
    python run_anhir_coad.py inspect <anhir_dir> [--csv <dataset.csv>] [--scale <scale>] [--pair <pair_id>]
    python run_anhir_coad.py patina <anhir_dir> [--csv <dataset.csv>] [--scale <scale>] [pair_id ...]
    python run_anhir_coad.py patina-similarity <anhir_dir> [--csv <dataset.csv>] [--scale <scale>] [pair_id ...]
    python run_anhir_coad.py patina-non_rigid <anhir_dir> [--csv <dataset.csv>] [--scale <scale>] [pair_id ...]
    python run_anhir_coad.py valis-default <anhir_dir> [--csv <dataset.csv>] [--scale <scale>] [pair_id ...]
    python run_anhir_coad.py report [--out-md <path>] [--out-csv <path>]

Environment:
    REG_BENCH    Benchmark data root (default: /tmp/registration-benchmark)
    REGISTER     Path to Patina register binary
    TIMEOUT_S    Per-pair timeout in seconds (default: 600)
"""
import csv
import json
import math
import os
import re
import shutil
import sys
import tempfile
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, '..', '..')
ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')
ANHIR_OUT_ROOT = os.path.join(ROOT, 'anhir-coad')
RUN = os.environ.get('REGISTER', os.path.join(REPO, 'target', 'release', 'examples', 'register'))
DEFAULT_TIMEOUT_S = int(os.environ.get('TIMEOUT_S', '600'))

sys.path.insert(0, HERE)
import metrics      # noqa: E402
import run_acrobat  # noqa: E402
import run_v2       # noqa: E402

DATASET_ID = 'anhir-coad'
ORGAN = 'colon'
CANCER = 'colon cancer'
FULL_SCALE_UM_PER_PX = 0.468
MIN_CLUSTER_FOR_SUMMARY = 15
CITATION = 'Borovec et al. 2020 (ANHIR, IEEE TMI 39(10):3042-3052, doi:10.1109/TMI.2020.2986331)'
LICENCE = 'CC BY-NC-SA'
VALIS_OVERLAP_DISCLOSURE = (
    "VALIS's authors had the ANHIR images while developing VALIS (Gatenbee et al. 2023), "
    "so VALIS numbers on ANHIR COAD are not an unseen-data test."
)


# ---------------------------------------------------------------------------
# Scale, stain, and landmark parsing
# ---------------------------------------------------------------------------

def parse_scale_pct(path_str):
    """Extract ANHIR scale percentage from a path like 'scale-25pc' or 'scale-100pc'."""
    m = re.search(r'scale-(\d+(?:\.\d+)?)pc', str(path_str), re.IGNORECASE)
    return float(m.group(1)) if m else None


def effective_um_per_px(scale_pct=None, full_scale_um=FULL_SCALE_UM_PER_PX):
    """Return effective um/px at the requested ANHIR scale percentage."""
    if scale_pct is None or scale_pct <= 0:
        return float(full_scale_um)
    return float(full_scale_um) * (100.0 / float(scale_pct))


def infer_stain_from_filename(filename):
    """Extract stain token from an ANHIR COAD filename (e.g. 'S1.jpg' or 'HE_01.png')."""
    base = os.path.splitext(os.path.basename(filename))[0]
    u = base.upper()
    if re.search(r'(^|[_\-\s])(H&E|H_E|HE)([_\-\s\d]|$)', u):
        return 'H&E'
    # Common IHC / stain tokens in ANHIR COAD filenames (e.g., S1..S6, CD31, ER, etc.)
    m = re.search(r'(?:^|[_\-\s])(S\d+|CD\d+|KI67|CK\d+|PAS|MASSON|ER|PR|HER2|PGR|C[A-Z0-9]+)(?:$|[_\-\s])', u)
    if m:
        return m.group(1)
    return base


def classify_pair_stains(stain_fixed, stain_moving):
    """Classify a pair as 'H&E-to-H&E', 'H&E-to-IHC', or 'IHC-to-IHC'."""
    sf = stain_fixed.upper() in ('H&E', 'HE', 'H_E')
    sm = stain_moving.upper() in ('H&E', 'HE', 'H_E')
    if sf and sm:
        return 'H&E-to-H&E'
    if sf or sm:
        return 'H&E-to-IHC'
    return 'IHC-to-IHC'


def extract_tissue_set_id(path_str):
    """Extract COAD tissue set ID such as 'COAD_01' from a path or filename."""
    m = re.search(r'(COAD[_\-]?\d+)', str(path_str), re.IGNORECASE)
    if not m:
        return None
    raw = m.group(1).upper().replace('-', '_')
    m2 = re.match(r'COAD_?(\d+)$', raw)
    return f'COAD_{int(m2.group(1)):02d}' if m2 else raw


def load_landmarks_csv(csv_path):
    """Load ANHIR landmark CSV (',X,Y' or 'X,Y') into an (N, 2) float64 array of (x, y) px."""
    pts = []
    with open(csv_path, newline='') as f:
        reader = csv.reader(f)
        header = None
        x_idx, y_idx = None, None
        for row in reader:
            if not row or all(not c.strip() for c in row):
                continue
            if header is None:
                lower = [c.strip().lower() for c in row]
                if 'x' in lower and 'y' in lower:
                    header = lower
                    x_idx = lower.index('x')
                    y_idx = lower.index('y')
                    continue
                # Headerless fallback: 2 columns (x, y) or 3 columns (idx, x, y)
                header = []
                if len(row) >= 3:
                    x_idx, y_idx = 1, 2
                else:
                    x_idx, y_idx = 0, 1
            try:
                xv = float(row[x_idx].strip())
                yv = float(row[y_idx].strip())
            except (ValueError, IndexError):
                continue
            if math.isfinite(xv) and math.isfinite(yv):
                pts.append((xv, yv))
    return np.asarray(pts, dtype=np.float64).reshape(-1, 2)


# ---------------------------------------------------------------------------
# ANHIR COAD dataset discovery (CSV-driven)
# ---------------------------------------------------------------------------

def _resolve_rel(data_dir, rel_path):
    if not rel_path:
        return None
    rel_clean = rel_path.strip().lstrip('./')
    p = os.path.join(data_dir, rel_clean)
    if os.path.exists(p):
        return p
    # Sometimes archives nest one extra top-level folder
    for entry in os.listdir(data_dir):
        cand = os.path.join(data_dir, entry, rel_clean)
        if os.path.exists(cand):
            return cand
    return p


def find_dataset_csv(data_dir, explicit_csv=None):
    """Locate ANHIR's dataset CSV (dataset_medium.csv, dataset_small.csv, etc.)."""
    if explicit_csv:
        if not os.path.exists(explicit_csv):
            raise FileNotFoundError(f'Dataset CSV not found: {explicit_csv}')
        return explicit_csv
    preferred = ('dataset_medium.csv', 'dataset_large.csv', 'dataset_small.csv', 'dataset_full.csv')
    for root, _dirs, files in os.walk(data_dir):
        for name in preferred:
            if name in files:
                return os.path.join(root, name)
    for root, _dirs, files in os.walk(data_dir):
        for name in sorted(files):
            if name.lower().endswith('.csv') and 'dataset' in name.lower():
                return os.path.join(root, name)
    raise FileNotFoundError(f'No ANHIR dataset_*.csv found under {data_dir}')


def _rewrite_scale_path(rel_path, target_scale):
    if not target_scale or not rel_path:
        return rel_path
    norm = target_scale if target_scale.startswith('scale-') else f'scale-{target_scale}'
    if not norm.endswith('pc'):
        norm = f'{norm}pc'
    return re.sub(r'scale-\d+(?:\.\d+)?pc', norm, rel_path, flags=re.IGNORECASE)


def load_coad_pairs(data_dir, dataset_csv=None, scale_override=None):
    """Load ANHIR COAD pairs from dataset CSV, separating open vs hidden pairs.

    In ANHIR, registration warps `Source image` (moving) onto `Target image` (fixed).
    A pair is considered OPEN iff both `Source landmarks` and `Target landmarks`
    are specified, exist on disk, and contain the same non-zero number of landmarks.
    Hidden evaluation pairs (missing/empty target landmarks) are excluded from `open_pairs`.

    Returns `(open_pairs, hidden_pairs, metadata_dict)`.
    """
    csv_path = find_dataset_csv(data_dir, dataset_csv)
    csv_dir = os.path.dirname(os.path.abspath(csv_path))

    open_pairs = []
    hidden_pairs = []
    seen_sets = set()

    with open(csv_path, newline='') as f:
        reader = csv.DictReader(f)
        # Normalize column names case-insensitively
        for idx, raw_row in enumerate(reader):
            row = {k.strip().lower(): (v.strip() if isinstance(v, str) else v) for k, v in raw_row.items() if k is not None}
            src_img_rel = row.get('source image', '')
            tgt_img_rel = row.get('target image', '')
            if not src_img_rel or not tgt_img_rel:
                continue
            tissue_set = extract_tissue_set_id(src_img_rel) or extract_tissue_set_id(tgt_img_rel)
            if not tissue_set:
                continue
            seen_sets.add(tissue_set)

            src_lm_rel = row.get('source landmarks', '')
            tgt_lm_rel = row.get('target landmarks', '')
            if scale_override:
                src_img_rel = _rewrite_scale_path(src_img_rel, scale_override)
                tgt_img_rel = _rewrite_scale_path(tgt_img_rel, scale_override)
                src_lm_rel = _rewrite_scale_path(src_lm_rel, scale_override)
                tgt_lm_rel = _rewrite_scale_path(tgt_lm_rel, scale_override)

            src_img = _resolve_rel(csv_dir, src_img_rel) or _resolve_rel(data_dir, src_img_rel)
            tgt_img = _resolve_rel(csv_dir, tgt_img_rel) or _resolve_rel(data_dir, tgt_img_rel)
            src_lm = (_resolve_rel(csv_dir, src_lm_rel) or _resolve_rel(data_dir, src_lm_rel)) if src_lm_rel else None
            tgt_lm = (_resolve_rel(csv_dir, tgt_lm_rel) or _resolve_rel(data_dir, tgt_lm_rel)) if tgt_lm_rel else None

            scale_pct = parse_scale_pct(tgt_img_rel) or parse_scale_pct(src_img_rel)
            um_px = effective_um_per_px(scale_pct)

            stain_fixed = infer_stain_from_filename(tgt_img_rel)
            stain_moving = infer_stain_from_filename(src_img_rel)
            stain_class = classify_pair_stains(stain_fixed, stain_moving)
            row_status = row.get('status', '')

            n_src, n_tgt = 0, 0
            is_open = False
            if src_lm and tgt_lm and os.path.exists(src_lm) and os.path.exists(tgt_lm):
                p_src = load_landmarks_csv(src_lm)
                p_tgt = load_landmarks_csv(tgt_lm)
                n_src, n_tgt = len(p_src), len(p_tgt)
                if n_src > 0 and n_src == n_tgt:
                    is_open = True

            pair = dict(
                id=f'{tissue_set}-P{idx:03d}',
                csv_index=idx,
                tissue_set=tissue_set,
                part='real',
                kind='anhir-coad',
                organ=ORGAN,
                cancer=CANCER,
                label_source=f'ANHIR COAD ({os.path.basename(csv_path)}; {CITATION})',
                stain_fixed=stain_fixed,
                stain_moving=stain_moving,
                stain_class=stain_class,
                anhir_status=row_status,
                scale_pct=scale_pct,
                um_per_px=round(um_px, 6),
                fixed_path=tgt_img,
                moving_path=src_img,
                fixed_landmarks=tgt_lm,
                moving_landmarks=src_lm,
                n_landmarks=n_src if is_open else 0,
                slides=[os.path.basename(tgt_img_rel), os.path.basename(src_img_rel)],
            )
            if is_open:
                open_pairs.append(pair)
            else:
                hidden_pairs.append(pair)

    open_pairs.sort(key=lambda p: (p['tissue_set'], p['csv_index']))
    hidden_pairs.sort(key=lambda p: (p['tissue_set'], p['csv_index']))
    meta = dict(
        csv_path=csv_path,
        n_total_coad_sets=len(seen_sets),
        all_coad_sets=sorted(seen_sets),
        n_open_pairs=len(open_pairs),
        n_hidden_pairs=len(hidden_pairs),
    )
    return open_pairs, hidden_pairs, meta


# ---------------------------------------------------------------------------
# Pre-run inspection (3 mandatory collaborator checks)
# ---------------------------------------------------------------------------

def scan_patient_wording(data_dir):
    """Scan README / text / metadata files in data_dir for patient vs tissue-set wording."""
    hits = []
    pat = re.compile(r'\b(patient|patients|subject|subjects|donor|donors|case|cases|tissue\s+set|specimen|block)\b', re.IGNORECASE)
    for root, _dirs, files in os.walk(data_dir):
        for name in sorted(files):
            low = name.lower()
            if not (low.endswith(('.txt', '.md', '.rst', '.json')) or 'readme' in low or 'license' in low or 'licence' in low):
                continue
            path = os.path.join(root, name)
            try:
                if os.path.getsize(path) > 2 * 1024 * 1024:
                    continue
                with open(path, 'r', errors='replace') as f:
                    for lineno, line in enumerate(f, 1):
                        if pat.search(line):
                            hits.append(dict(file=os.path.relpath(path, data_dir), line=lineno, text=line.strip()[:200]))
            except OSError:
                continue
    return hits


def render_landmark_check_png(pair, out_png):
    """Draw one open pair's landmarks on the fixed & moving images at the run scale for visual QA."""
    import cv2

    fixed_img = cv2.imread(pair['fixed_path'], cv2.IMREAD_COLOR)
    moving_img = cv2.imread(pair['moving_path'], cv2.IMREAD_COLOR)
    if fixed_img is None or moving_img is None:
        raise RuntimeError(f"Could not read images for {pair['id']}: {pair['fixed_path']}, {pair['moving_path']}")

    fixed_pts = load_landmarks_csv(pair['fixed_landmarks'])
    moving_pts = load_landmarks_csv(pair['moving_landmarks'])
    um = float(pair['um_per_px'])

    def _draw_panel(img, pts, title):
        h, w = img.shape[:2]
        max_dim = 1200.0
        sc = min(1.0, max_dim / max(h, w))
        panel = cv2.resize(img, (max(1, int(round(w * sc))), max(1, int(round(h * sc)))), interpolation=cv2.INTER_AREA)
        for i, (x, y) in enumerate(pts):
            px, py = int(round(x * sc)), int(round(y * sc))
            cv2.circle(panel, (px, py), 7, (0, 255, 255), 2, cv2.LINE_AA)
            cv2.circle(panel, (px, py), 2, (0, 0, 255), -1, cv2.LINE_AA)
            if i < 20 or i % 5 == 0:
                cv2.putText(panel, str(i + 1), (px + 8, py - 4), cv2.FONT_HERSHEY_SIMPLEX, 0.42, (0, 0, 180), 1, cv2.LINE_AA)
        # 500 um scale bar at bottom-left
        bar_px = int(round((500.0 / um) * sc))
        bar_px = max(20, min(bar_px, panel.shape[1] // 3))
        y0 = panel.shape[0] - 24
        cv2.rectangle(panel, (16, y0 - 18), (16 + bar_px + 120, y0 + 10), (255, 255, 255), -1)
        cv2.line(panel, (22, y0), (22 + bar_px, y0), (20, 20, 20), 3)
        cv2.putText(panel, f'500 um ({um:.3f} um/px)', (28 + bar_px, y0 + 4), cv2.FONT_HERSHEY_SIMPLEX, 0.45, (20, 20, 20), 1, cv2.LINE_AA)
        # Header banner
        banner = np.full((38, panel.shape[1], 3), 245, dtype=np.uint8)
        cv2.putText(banner, f'{title}  ({w}x{h} px, {len(pts)} pts)', (10, 25), cv2.FONT_HERSHEY_SIMPLEX, 0.55, (25, 25, 25), 1, cv2.LINE_AA)
        return np.vstack([banner, panel])

    p_fix = _draw_panel(fixed_img, fixed_pts, f"Fixed (Target): {pair['id']} [{pair['stain_fixed']}]")
    p_mov = _draw_panel(moving_img, moving_pts, f"Moving (Source): {pair['id']} [{pair['stain_moving']}]")

    # Pad heights to match for side-by-side contact sheet
    max_h = max(p_fix.shape[0], p_mov.shape[0])
    def _pad(p):
        if p.shape[0] < max_h:
            pad = np.full((max_h - p.shape[0], p.shape[1], 3), 255, dtype=np.uint8)
            return np.vstack([p, pad])
        return p

    sep = np.full((max_h, 12, 3), 220, dtype=np.uint8)
    canvas = np.hstack([_pad(p_fix), sep, _pad(p_mov)])
    os.makedirs(os.path.dirname(os.path.abspath(out_png)), exist_ok=True)
    cv2.imwrite(out_png, canvas)
    return dict(
        out_png=out_png,
        pair_id=pair['id'],
        fixed_shape_hw=list(fixed_img.shape[:2]),
        moving_shape_hw=list(moving_img.shape[:2]),
        n_landmarks=len(fixed_pts),
        um_per_px=um,
        fixed_pts_min=[round(float(fixed_pts[:, 0].min()), 1), round(float(fixed_pts[:, 1].min()), 1)],
        fixed_pts_max=[round(float(fixed_pts[:, 0].max()), 1), round(float(fixed_pts[:, 1].max()), 1)],
        moving_pts_min=[round(float(moving_pts[:, 0].min()), 1), round(float(moving_pts[:, 1].min()), 1)],
        moving_pts_max=[round(float(moving_pts[:, 0].max()), 1), round(float(moving_pts[:, 1].max()), 1)],
    )


def inspect_coad_dataset(data_dir, dataset_csv=None, scale_override=None, qa_pair_id=None, qa_png=None):
    """Run all 3 mandatory pre-run checks before any registration or scoring."""
    open_pairs, hidden_pairs, meta = load_coad_pairs(data_dir, dataset_csv=dataset_csv, scale_override=scale_override)

    open_sets = sorted({p['tissue_set'] for p in open_pairs})
    pairs_per_set = {}
    for p in open_pairs:
        pairs_per_set[p['tissue_set']] = pairs_per_set.get(p['tissue_set'], 0) + 1

    stain_class_counts = {}
    stain_pair_counts = {}
    for p in open_pairs:
        sc = p['stain_class']
        stain_class_counts[sc] = stain_class_counts.get(sc, 0) + 1
        sp = f"{p['stain_fixed']} <- {p['stain_moving']}"
        stain_pair_counts[sp] = stain_pair_counts.get(sp, 0) + 1

    n_he_pairs = stain_class_counts.get('H&E-to-IHC', 0) + stain_class_counts.get('H&E-to-H&E', 0)
    n_ihc_ihc = stain_class_counts.get('IHC-to-IHC', 0)
    if n_he_pairs > 0 and n_ihc_ihc > 0:
        suggested_setting_name = 'Colon cancer, nearby sections, H&E-to-IHC and IHC-to-IHC'
    elif n_he_pairs > 0:
        suggested_setting_name = 'Colon cancer, nearby sections, H&E to IHC'
    else:
        suggested_setting_name = 'Colon cancer, nearby sections, IHC to IHC'

    patient_hits = scan_patient_wording(data_dir)
    patient_label = (
        f'{len(open_sets)} tissue sets, patients not stated (verify source docs manually)'
    )

    qa_info = None
    if qa_png and open_pairs:
        chosen = None
        if qa_pair_id:
            chosen = next((p for p in open_pairs if p['id'] == qa_pair_id), None)
        if chosen is None:
            # Prefer an H&E-containing pair whose images exist on disk
            chosen = next(
                (p for p in open_pairs if p['stain_class'] != 'IHC-to-IHC' and os.path.exists(p['fixed_path']) and os.path.exists(p['moving_path'])),
                None,
            )
        if chosen is None:
            chosen = next((p for p in open_pairs if os.path.exists(p['fixed_path']) and os.path.exists(p['moving_path'])), None)
        if chosen is not None:
            qa_info = render_landmark_check_png(chosen, qa_png)

    return dict(
        dataset=DATASET_ID,
        csv_path=meta['csv_path'],
        check_1_sets_and_stains=dict(
            n_total_coad_sets=meta['n_total_coad_sets'],
            n_open_sets=len(open_sets),
            open_sets=open_sets,
            n_open_pairs=len(open_pairs),
            n_hidden_pairs_excluded=len(hidden_pairs),
            too_few_so_far=len(open_sets) < MIN_CLUSTER_FOR_SUMMARY,
            pairs_per_open_set=pairs_per_set,
            stain_class_counts=stain_class_counts,
            stain_pair_counts=stain_pair_counts,
            suggested_setting_name=suggested_setting_name,
        ),
        check_2_patient_wording=dict(
            default_label=patient_label,
            doc_hits=patient_hits[:30],
        ),
        check_3_visual_landmark_qa=qa_info,
    )


# ---------------------------------------------------------------------------
# Lossless OME-TIFF wrapper for non-TIFF ANHIR images + offline TRE scoring
# ---------------------------------------------------------------------------

def prepare_ome_tiff(src_path, dst_ome_path, um_per_px):
    """Wrap a JPG/PNG/TIFF ANHIR slide into a tiled lossless OME-TIFF with exact um/px."""
    import cv2
    import tifffile

    ext = os.path.splitext(src_path)[1].lower()
    if ext in ('.tif', '.tiff'):
        with tifffile.TiffFile(src_path) as tf:
            if tf.ome_metadata and 'PhysicalSizeX=' in tf.ome_metadata:
                shutil.copyfile(src_path, dst_ome_path)
                return
            arr = tf.asarray()
    else:
        bgr = cv2.imread(src_path, cv2.IMREAD_COLOR)
        if bgr is None:
            raise RuntimeError(f'Failed to decode image {src_path}')
        arr = cv2.cvtColor(bgr, cv2.COLOR_BGR2RGB)

    if arr.ndim == 2:
        arr = np.repeat(arr[..., None], 3, axis=2)
    elif arr.ndim == 3 and arr.shape[2] == 4:
        arr = arr[..., :3]
    arr = np.ascontiguousarray(arr, dtype=np.uint8)

    h, w = arr.shape[:2]
    tile = (512, 512) if (h >= 512 and w >= 512) else None
    tifffile.imwrite(
        dst_ome_path,
        arr,
        ome=True,
        tile=tile,
        compression='zlib',
        photometric='rgb',
        metadata=dict(axes='YXS', PhysicalSizeX=float(um_per_px), PhysicalSizeY=float(um_per_px)),
    )


def score_landmarks_um(moving_pts_px, fixed_pts_px, mapped_pts_px, um_per_px):
    """Compute before-alignment and after-alignment landmark errors (median, p90, max) in um."""
    mov = np.asarray(moving_pts_px, dtype=np.float64)
    fix = np.asarray(fixed_pts_px, dtype=np.float64)
    before_um = np.hypot(mov[:, 0] - fix[:, 0], mov[:, 1] - fix[:, 1]) * float(um_per_px)
    res = dict(
        n_landmarks=int(len(fix)),
        before_median_um=round(float(np.median(before_um)), 4),
        before_p90_um=round(float(np.percentile(before_um, 90)), 4),
        before_max_um=round(float(np.max(before_um)), 4),
        true_um=None,
        true_p90_um=None,
        true_max_um=None,
    )
    if mapped_pts_px is not None:
        mp = np.asarray(mapped_pts_px, dtype=np.float64)
        after_um = np.hypot(mp[:, 0] - fix[:, 0], mp[:, 1] - fix[:, 1]) * float(um_per_px)
        res['true_um'] = round(float(np.median(after_um)), 4)
        res['true_p90_um'] = round(float(np.percentile(after_um, 90)), 4)
        res['true_max_um'] = round(float(np.max(after_um)), 4)
    return res


def _base_coad_record(pair, tool, stage):
    rec = run_v2._base_record(pair, tool=tool, stage=stage)
    rec['dataset'] = DATASET_ID
    rec['tissue_set'] = pair['tissue_set']
    rec['organ'] = pair['organ']
    rec['cancer'] = pair['cancer']
    rec['label_source'] = pair['label_source']
    rec['stain_fixed'] = pair['stain_fixed']
    rec['stain_moving'] = pair['stain_moving']
    rec['stain_class'] = pair['stain_class']
    rec['scale_pct'] = pair['scale_pct']
    rec['um_per_px'] = pair['um_per_px']
    rec['n_landmarks'] = pair['n_landmarks']
    rec['before_median_um'] = None
    rec['before_p90_um'] = None
    rec['before_max_um'] = None
    return rec


# ---------------------------------------------------------------------------
# Blind isolated runners (Patina frozen settings; VALIS default)
# ---------------------------------------------------------------------------

def run_patina_pair(pair, method, out_root=ANHIR_OUT_ROOT, timeout_s=DEFAULT_TIMEOUT_S):
    """Run Patina (`similarity` or `non_rigid`, frozen settings) blind on one open COAD pair."""
    tool_key = f'anhir-coad-patina-{method}'
    out_dir = os.path.join(out_root, 'v2-runs', tool_key)
    out_path = os.path.join(out_dir, f'{pair["id"]}.json')
    if os.path.exists(out_path):
        with open(out_path) as f:
            return json.load(f)

    rec = _base_coad_record(pair, tool='patina', stage=method)
    mov_pts = load_landmarks_csv(pair['moving_landmarks'])
    fix_pts = load_landmarks_csv(pair['fixed_landmarks'])
    um = float(pair['um_per_px'])
    before_only = score_landmarks_um(mov_pts, fix_pts, None, um)
    rec.update(before_only)

    tmp_root = os.path.join(out_root, 'v2-tmp')
    os.makedirs(tmp_root, exist_ok=True)
    work = tempfile.mkdtemp(prefix='anhir-patina-', dir=tmp_root)
    try:
        fixed_ome = os.path.join(work, 'slide_fixed.ome.tif')
        moving_ome = os.path.join(work, 'slide_moving.ome.tif')
        prepare_ome_tiff(pair['fixed_path'], fixed_ome, um)
        prepare_ome_tiff(pair['moving_path'], moving_ome, um)
        tf_path = os.path.join(work, 'transform.json')

        env = os.environ | {'PATINA_SAVE_TRANSFORM': tf_path}
        res = run_v2.run_isolated([RUN, fixed_ome, moving_ome, method], env=env, timeout_s=timeout_s)
        rec['seconds'] = res['seconds']
        rec['peak_rss_mb'] = res['peak_rss_mb']

        if res['outcome'] != 'ok':
            rec['status'] = res['outcome']
            rec['error_msg'] = (res['stderr'] or f"exit={res['returncode']}")[-300:]
        else:
            raw = json.loads(res['stdout'])
            rec['reg_seconds'] = run_v2._float_or_none(raw.get('seconds'))
            rec['status'] = metrics.map_patina_status(raw.get('status'))
            scale_um = 1.0 if raw.get('unit') == 'um' else um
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
                tf_archive = os.path.join(out_root, 'v2-transforms', tool_key)
                os.makedirs(tf_archive, exist_ok=True)
                shutil.copyfile(tf_path, os.path.join(tf_archive, f'{pair["id"]}.json'))

                mapped = metrics.patina_forward(tf, mov_pts)
                rec.update(score_landmarks_um(mov_pts, fix_pts, mapped, um))

                inv = metrics.patina_inverse(tf, mapped)
                rec['inverse_consistency_um'] = round(metrics.inverse_consistency_um(mapped, inv, mov_pts, um), 4)

                h, w, um_f, mask, _ = metrics.slide_shape_and_mask(fixed_ome, um_override=um)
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
        f"{rec['tissue_set']}/{rec['stain_class']}",
        rec['status'],
        f"before={rec['before_median_um']}um",
        f"after={rec['true_um']}um (p90={rec['true_p90_um']}um)",
        f"reg={rec['reg_seconds']}s rss={rec['peak_rss_mb']}MB",
        flush=True,
    )
    return rec


def run_valis_pair(pair, out_root=ANHIR_OUT_ROOT, timeout_s=DEFAULT_TIMEOUT_S):
    """Run VALIS 1.2.0 default blind on one open COAD pair and score offline."""
    tool_key = 'anhir-coad-valis-default'
    out_dir = os.path.join(out_root, 'v2-runs', tool_key)
    out_path = os.path.join(out_dir, f'{pair["id"]}.json')
    if os.path.exists(out_path):
        with open(out_path) as f:
            return json.load(f)

    rec = _base_coad_record(pair, tool='valis-default', stage='non_rigid')
    mov_pts = load_landmarks_csv(pair['moving_landmarks'])
    fix_pts = load_landmarks_csv(pair['fixed_landmarks'])
    um = float(pair['um_per_px'])
    rec.update(score_landmarks_um(mov_pts, fix_pts, None, um))

    tmp_root = os.path.join(out_root, 'v2-tmp')
    os.makedirs(tmp_root, exist_ok=True)
    work = tempfile.mkdtemp(prefix='anhir-valis-', dir=tmp_root)
    try:
        src_dir = os.path.join(work, 'src')
        dst_dir = os.path.join(work, 'dst')
        os.makedirs(src_dir)
        fixed_ome = os.path.join(src_dir, 'slide_fixed.ome.tif')
        moving_ome = os.path.join(src_dir, 'slide_moving.ome.tif')
        prepare_ome_tiff(pair['fixed_path'], fixed_ome, um)
        prepare_ome_tiff(pair['moving_path'], moving_ome, um)

        tf_archive = os.path.join(out_root, 'v2-transforms', tool_key)
        os.makedirs(tf_archive, exist_ok=True)
        npz_path = os.path.join(tf_archive, f'{pair["id"]}.npz')
        worker_out = os.path.join(work, 'worker.json')

        worker_code = f"""
import json, os, sys, time
import numpy as np
sys.path.insert(0, {HERE!r})
import run_acrobat
from valis import registration
t0 = time.perf_counter()
reg = registration.Valis(
    {src_dir!r}, {dst_dir!r},
    reference_img_f='slide_fixed.ome.tif',
    align_to_reference=True,
    imgs_ordered=True,
    img_list=[{fixed_ome!r}, {moving_ome!r}],
)
_, _, error_df = reg.register()
reg_s = round(time.perf_counter() - t0, 3)
ms = reg.get_slide('slide_moving')
fs = reg.get_slide('slide_fixed')
run_acrobat.save_valis_transform_npz({npz_path!r}, ms, fs, {um!r}, {um!r})
stated = None
if error_df is not None and len(error_df):
    for col in ('non_rigid_D', 'mean_non_rigid_D', 'rigid_D'):
        if col in error_df.columns:
            vals = [float(v) for v in error_df[col].dropna() if float(v) > 0]
            if vals:
                stated = round(vals[-1], 4)
                break
with open({worker_out!r}, 'w') as f:
    json.dump(dict(reg_seconds=reg_s, stated_um=stated), f)
registration.kill_jvm()
"""
        res = run_v2.run_isolated([sys.executable, '-c', worker_code], timeout_s=timeout_s)
        rec['seconds'] = res['seconds']
        rec['peak_rss_mb'] = res['peak_rss_mb']
        if res['outcome'] != 'ok' or not os.path.exists(worker_out) or not os.path.exists(npz_path):
            rec['status'] = res['outcome'] if res['outcome'] != 'ok' else 'error_internal'
            rec['error_msg'] = (res['stderr'] or f"exit={res['returncode']}")[-300:]
        else:
            wdata = json.load(open(worker_out))
            rec['reg_seconds'] = wdata.get('reg_seconds')
            rec['stated_um'] = wdata.get('stated_um')
            rec['status'] = 'not_verified'
            rec['has_transform'] = True
            rec['warp_kept'] = True
            rec['transform_kind'] = 'warp'

            mapped = run_acrobat.warp_valis_npz(npz_path, mov_pts, non_rigid=True)
            rec.update(score_landmarks_um(mov_pts, fix_pts, mapped, um))

            h, w, um_f, mask, _ = metrics.slide_shape_and_mask(fixed_ome, um_override=um)
            dist = metrics.canonical_distortion(
                lambda q: run_acrobat._valis_nonrigid_disp_px(npz_path, q),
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
        f"{rec['tissue_set']}/{rec['stain_class']}",
        rec['status'],
        f"before={rec['before_median_um']}um",
        f"after={rec['true_um']}um (p90={rec['true_p90_um']}um)",
        f"reg={rec['reg_seconds']}s rss={rec['peak_rss_mb']}MB",
        flush=True,
    )
    return rec


# ---------------------------------------------------------------------------
# Tissue-set-level aggregation & Markdown report
# ---------------------------------------------------------------------------

def bootstrap_set_median_ci(set_values, n_boot=2000, seed=42):
    """Percentile 95% bootstrap CI over per-tissue-set summary values.

    Resamples the per-set numbers directly with replacement so that a tissue set
    drawn k times in a bootstrap replicate carries weight k (never re-grouped by
    set ID).
    """
    arr = np.asarray([float(v) for v in set_values if v is not None and math.isfinite(float(v))], dtype=np.float64)
    if arr.size < 2:
        return None
    rng = np.random.default_rng(seed)
    idx = rng.integers(0, arr.size, size=(int(n_boot), arr.size))
    boot = np.median(arr[idx], axis=1)
    lo, hi = np.percentile(boot, [2.5, 97.5])
    return (round(float(lo), 2), round(float(hi), 2))


def _summarize_subset_by_set(subset_records, n_boot=2000, seed=42):
    """Compute per-tissue-set median & p90 (with set-resampled 95% CI when >= 15 sets)."""
    by_set = {}
    for r in subset_records:
        if r.get('true_um') is None:
            continue
        by_set.setdefault(r['tissue_set'], []).append(r)
    n_pairs = sum(len(v) for v in by_set.values())
    n_sets = len(by_set)
    too_few = n_sets < MIN_CLUSTER_FOR_SUMMARY

    before_set_meds = []
    before_set_p90s = []
    after_set_meds = []
    after_set_p90s = []
    for _sid, rows in sorted(by_set.items()):
        bvals = [float(r['before_median_um']) for r in rows if r.get('before_median_um') is not None]
        bp90s = [float(r['before_p90_um']) for r in rows if r.get('before_p90_um') is not None]
        avals = [float(r['true_um']) for r in rows if r.get('true_um') is not None]
        ap90s = [float(r['true_p90_um']) for r in rows if r.get('true_p90_um') is not None]
        if bvals:
            before_set_meds.append(float(np.median(bvals)))
        if bp90s:
            before_set_p90s.append(float(np.median(bp90s)))
        if avals:
            after_set_meds.append(float(np.median(avals)))
        if ap90s:
            after_set_p90s.append(float(np.median(ap90s)))

    def _med(xs):
        return round(float(np.median(xs)), 2) if xs else None

    med_ci = None if too_few else bootstrap_set_median_ci(after_set_meds, n_boot=n_boot, seed=seed)
    p90_ci = None if too_few else bootstrap_set_median_ci(after_set_p90s, n_boot=n_boot, seed=seed + 1)

    stated = [float(r['stated_um']) for r in subset_records if r.get('stated_um') is not None]
    stated_checked = [
        (float(r['stated_um']), float(r['true_um']))
        for r in subset_records
        if r.get('stated_um') is not None and r.get('true_um') is not None
    ]
    stated_held = sum(1 for st, tr in stated_checked if st >= tr)

    return dict(
        n_pairs=n_pairs,
        n_sets=n_sets,
        too_few_so_far=too_few,
        before_median_um=_med(before_set_meds),
        before_p90_um=_med(before_set_p90s),
        after_median_um=_med(after_set_meds),
        after_median_ci95=med_ci,
        after_p90_um=_med(after_set_p90s),
        after_p90_ci95=p90_ci,
        stated_um_min=round(min(stated), 1) if stated else None,
        stated_um_med=round(float(np.median(stated)), 1) if stated else None,
        stated_um_max=round(max(stated), 1) if stated else None,
        stated_held_n=stated_held,
        stated_checked_n=len(stated_checked),
    )


def aggregate_by_tissue_set(records, n_boot=2000, seed=42):
    """Aggregate ANHIR COAD pair records by tissue set with 95% set-resampled CIs.

    Refused, failed, and timed-out pairs stay in the counts (`n_pairs`, `n_verified`,
    `n_unverified`, `n_refused`, `n_failed`, `imputed_median_um`). One summary number
    is computed per tissue set first, then those per-set numbers are resampled with
    replacement so a set drawn twice weighs twice. Verified and unverified pairs are
    also summarised separately.
    """
    n_total = len(records)
    by_set = {}
    for r in records:
        by_set.setdefault(r['tissue_set'], []).append(r)
    n_sets = len(by_set)
    too_few = n_sets < MIN_CLUSTER_FOR_SUMMARY

    ver_recs = [r for r in records if r['status'] == 'verified']
    unver_recs = [r for r in records if r['status'] == 'not_verified']
    ref_recs = [r for r in records if r['status'] == 'refused']
    fail_recs = [r for r in records if r['status'] in ('error_internal', 'oom', 'timeout', 'error_io', 'crashed')]

    n_verified = len(ver_recs)
    n_unverified = len(unver_recs)
    n_aligned = n_verified + n_unverified
    n_refused = len(ref_recs)
    n_failed = len(fail_recs)
    n_warp_kept = sum(bool(r.get('warp_kept')) for r in records)

    sets_with_verified = len({r['tissue_set'] for r in ver_recs})
    sets_with_unverified = len({r['tissue_set'] for r in unver_recs})
    sets_with_refused = len({r['tissue_set'] for r in ref_recs})
    sets_with_failed = len({r['tissue_set'] for r in fail_recs})
    sets_all_refused_or_failed = sum(
        1 for rows in by_set.values() if all(r.get('true_um') is None for r in rows)
    )

    # Per-tissue-set medians across ALL pairs (before alignment & survivorship-safe imputed)
    before_set_meds = []
    before_set_p90s = []
    imputed_set_meds = []
    for _sid, rows in sorted(by_set.items()):
        bvals = [float(r['before_median_um']) for r in rows if r.get('before_median_um') is not None]
        bp90s = [float(r['before_p90_um']) for r in rows if r.get('before_p90_um') is not None]
        if bvals:
            before_set_meds.append(float(np.median(bvals)))
        if bp90s:
            before_set_p90s.append(float(np.median(bp90s)))
        imp = [float(r['true_um']) if r.get('true_um') is not None else float('inf') for r in rows]
        if imp:
            imputed_set_meds.append(float(np.median(imp)))

    def _med(xs):
        return round(float(np.median(xs)), 2) if xs else None

    before_med_um = _med(before_set_meds)
    before_med_ci = None if too_few else bootstrap_set_median_ci(before_set_meds, n_boot=n_boot, seed=seed + 10)
    before_p90_um = _med(before_set_p90s)
    before_p90_ci = None if too_few else bootstrap_set_median_ci(before_set_p90s, n_boot=n_boot, seed=seed + 11)

    imputed_med_um = None
    if imputed_set_meds:
        m = float(np.median(imputed_set_meds))
        imputed_med_um = round(m, 2) if math.isfinite(m) else float('inf')

    non_refused_summary = _summarize_subset_by_set(ver_recs + unver_recs, n_boot=n_boot, seed=seed)
    verified_summary = _summarize_subset_by_set(ver_recs, n_boot=n_boot, seed=seed + 2)
    unverified_summary = _summarize_subset_by_set(unver_recs, n_boot=n_boot, seed=seed + 4)

    reg_s = [float(r['reg_seconds']) for r in records if r.get('reg_seconds') is not None]
    rss = [float(r['peak_rss_mb']) for r in records if r.get('peak_rss_mb') is not None]
    folds = [float(r['fold_pct']) for r in records if r.get('fold_pct') is not None]

    return dict(
        n_pairs=n_total,
        n_tissue_sets=n_sets,
        too_few_so_far=too_few,
        n_aligned=n_aligned,
        n_non_refused_sets=non_refused_summary['n_sets'],
        n_verified=n_verified,
        n_unverified=n_unverified,
        n_refused=n_refused,
        n_failed=n_failed,
        n_warp_kept=n_warp_kept,
        sets_with_verified=sets_with_verified,
        sets_with_unverified=sets_with_unverified,
        sets_with_refused=sets_with_refused,
        sets_with_failed=sets_with_failed,
        sets_all_refused_or_failed=sets_all_refused_or_failed,
        before_median_um=before_med_um,
        before_median_ci95=before_med_ci,
        before_p90_um=before_p90_um,
        before_p90_ci95=before_p90_ci,
        after_median_um=non_refused_summary['after_median_um'],
        after_median_ci95=non_refused_summary['after_median_ci95'],
        after_p90_um=non_refused_summary['after_p90_um'],
        after_p90_ci95=non_refused_summary['after_p90_ci95'],
        verified_summary=verified_summary,
        unverified_summary=unverified_summary,
        imputed_median_um=imputed_med_um,
        fold_median_pct=round(float(np.median(folds)), 2) if folds else None,
        fold_max_pct=round(float(np.max(folds)), 2) if folds else None,
        reg_median_s=round(float(np.median(reg_s)), 1) if reg_s else None,
        rss_median_mb=round(float(np.median(rss)), 0) if rss else None,
        rss_max_mb=round(float(np.max(rss)), 0) if rss else None,
    )


def _fmt_um_ci(val, ci, too_few=False):
    if val is None:
        return '—'
    if ci is not None:
        return f'{val:.2f} ({ci[0]:.2f}–{ci[1]:.2f})'
    return f'{val:.2f} (too few so far)' if too_few else f'{val:.2f}'


def export_coad_pairs_csv(runs_by_tool, out_csv):
    """Export per-pair ANHIR COAD results CSV (no slide pixels or landmark coordinates)."""
    cols = [
        'pair_id', 'tissue_set', 'organ', 'cancer', 'label_source',
        'stain_fixed', 'stain_moving', 'stain_class', 'scale_pct', 'um_per_px',
        'n_landmarks', 'tool', 'stage', 'patina_commit', 'status', 'has_transform',
        'transform_kind', 'warp_kept', 'before_median_um', 'before_p90_um', 'before_max_um',
        'true_um', 'true_p90_um', 'true_max_um', 'stated_um', 'stated_p90_um',
        'inverse_consistency_um', 'places_checked', 'places_matched', 'inliers',
        'fold_pct', 'area_p95_pct', 'max_shear_p95', 'valid_grid_nodes',
        'reg_seconds', 'seconds', 'peak_rss_mb', 'error_msg',
    ]
    rows = []
    for _label, recs in runs_by_tool.items():
        for r in recs:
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


def build_coad_report(
    runs_by_tool,
    patient_label='20 tissue sets, patients not stated',
    setting_name='Colon cancer, nearby sections, IHC to IHC',
):
    """Build plain-language Markdown report for ANHIR COAD open pairs."""
    all_recs = [r for recs in runs_by_tool.values() for r in recs]
    n_he = sum(1 for r in all_recs if r.get('stain_class') and r.get('stain_class') != 'IHC-to-IHC')
    no_he_note = (
        'None of the open pairs includes H&E (all H&E pairs are hidden evaluation pairs), '
        'so this run says nothing about aligning H&E to IHC.'
        if n_he == 0
        else 'Includes both H&E-containing and IHC-to-IHC open pairs.'
    )

    lines = [
        f'# {setting_name} — ANHIR COAD benchmark',
        '',
        f'> **Caption:** {setting_name} ({patient_label}; open pairs with landmarks on both slides only; '
        f'hidden pairs excluded). {no_he_note} '
        'Per-set scores take the median across open pairs in each tissue set first, then the median and '
        '95% range across tissue sets by resampling sets with replacement (so a set drawn twice weighs twice). '
        'Refused, failed, and timed-out pairs stay in the counts; medians over non-refused pairs say so explicitly. '
        'Patina\'s stated error claims to be an upper limit on the median error (checked against true median only).',
        '',
        f'- **Dataset & units:** ANHIR COAD ({patient_label}).',
        f'- **Citation & licence:** {CITATION}; licence **{LICENCE}** (no slides or landmark files in git; ask before adding any slide picture).',
        f'- **Pixel scale:** `{FULL_SCALE_UM_PER_PX} µm/px` at full scale (`1.872 µm/px` at `scale-25pc`, verified visually on landmarks).',
        '- **Settings:** Frozen Patina defaults (no tuning on these pairs).',
        '',
        '## 1. Counts and overall error by tissue set',
        '',
        '| Method | Pairs (sets) | Verified (pairs / sets) | Not verified (pairs / sets) | Refused (pairs / sets) | Failed (pairs / sets) | Before align med (µm, 95% CI) | Before align p90 (µm, 95% CI) | Non-refused med (µm, 95% CI) | Non-refused p90 (µm, 95% CI) | Imputed med (µm) | Fold med / max | Reg med (s) | Peak RSS med / max (MB) |',
        '|---|---:|---:|---:|---:|---:|---|---|---|---|---:|---:|---:|---:|',
    ]

    has_valis = False
    summaries = []
    for label, recs in runs_by_tool.items():
        if not recs:
            continue
        if 'valis' in label.lower():
            has_valis = True
        s = aggregate_by_tissue_set(recs)
        summaries.append((label, s))
        note_tf = ' (too few so far)' if s['too_few_so_far'] else ''
        nr_sets = s['n_non_refused_sets']
        nr_pairs = s['n_aligned']
        nr_note = f' [{nr_pairs}/{s["n_pairs"]} pairs, {nr_sets}/{s["n_tissue_sets"]} sets]'
        bmed_str = _fmt_um_ci(s['before_median_um'], s['before_median_ci95'], s['too_few_so_far'])
        bp90_str = _fmt_um_ci(s['before_p90_um'], s['before_p90_ci95'], s['too_few_so_far'])
        med_str = _fmt_um_ci(s['after_median_um'], s['after_median_ci95'], nr_sets < MIN_CLUSTER_FOR_SUMMARY) + nr_note
        p90_str = _fmt_um_ci(s['after_p90_um'], s['after_p90_ci95'], nr_sets < MIN_CLUSTER_FOR_SUMMARY)
        imp_str = '—' if s['imputed_median_um'] is None else ('∞' if not math.isfinite(s['imputed_median_um']) else f"{s['imputed_median_um']:.2f}")
        fold_str = '—' if s['fold_median_pct'] is None else f"{s['fold_median_pct']:.2f}% / {s['fold_max_pct']:.2f}%"
        rss_str = '—' if s['rss_median_mb'] is None else f"{s['rss_median_mb']:.0f} / {s['rss_max_mb']:.0f}"
        reg_str = '—' if s['reg_median_s'] is None else f"{s['reg_median_s']:.1f}"
        lines.append(
            f"| {label} | {s['n_pairs']} ({s['n_tissue_sets']}{note_tf}) | "
            f"{s['n_verified']} / {s['sets_with_verified']} | "
            f"{s['n_unverified']} / {s['sets_with_unverified']} | "
            f"{s['n_refused']} / {s['sets_with_refused']} | "
            f"{s['n_failed']} / {s['sets_with_failed']} | "
            f"{bmed_str} | {bp90_str} | {med_str} | {p90_str} | {imp_str} | {fold_str} | {reg_str} | {rss_str} |"
        )

    lines.extend([
        '',
        '## 2. Verified vs unverified error apart (by tissue set)',
        '',
        '| Method | Status group | Pairs | Tissue sets | Before align med (µm) | After align med (µm, 95% CI) | After align p90 (µm, 95% CI) | Patina stated error (µm, min / med / max) | Stated ≥ true med |',
        '|---|---|---:|---:|---:|---|---|---|---:|',
    ])
    for label, s in summaries:
        for group_name, sub in (('Verified', s['verified_summary']), ('Not verified', s['unverified_summary'])):
            if sub['n_pairs'] == 0:
                lines.append(f"| {label} | {group_name} | 0 | 0 | — | — | — | — | — |")
                continue
            set_lbl = f"{sub['n_sets']} (too few so far)" if sub['too_few_so_far'] else f"{sub['n_sets']}"
            b_str = '—' if sub['before_median_um'] is None else f"{sub['before_median_um']:.2f}"
            m_str = _fmt_um_ci(sub['after_median_um'], sub['after_median_ci95'], sub['too_few_so_far'])
            p_str = _fmt_um_ci(sub['after_p90_um'], sub['after_p90_ci95'], sub['too_few_so_far'])
            if sub['stated_um_min'] is not None:
                st_str = f"{sub['stated_um_min']:.1f} / {sub['stated_um_med']:.1f} / {sub['stated_um_max']:.1f}"
            else:
                st_str = '—'
            held_str = f"{sub['stated_held_n']}/{sub['stated_checked_n']}" if sub['stated_checked_n'] else '—'
            lines.append(f"| {label} | {group_name} | {sub['n_pairs']} | {set_lbl} | {b_str} | {m_str} | {p_str} | {st_str} | {held_str} |")

    if has_valis:
        lines.extend([
            '',
            f'> **VALIS disclosure:** {VALIS_OVERLAP_DISCLOSURE}',
        ])
    lines.append('')
    return '\n'.join(lines)


def _load_runs(out_root, tool_key):
    d = os.path.join(out_root, 'v2-runs', tool_key)
    if not os.path.isdir(d):
        return []
    recs = []
    for name in sorted(os.listdir(d)):
        if name.endswith('.json'):
            with open(os.path.join(d, name)) as f:
                recs.append(json.load(f))
    return recs


def _parse_cli(argv):
    cmd = argv[1] if len(argv) > 1 else 'help'
    pos = []
    opts = {}
    i = 2
    while i < len(argv):
        if argv[i] in ('--csv', '--scale', '--pair', '--qa-png', '--out-md', '--out-csv', '--out-root') and i + 1 < len(argv):
            opts[argv[i]] = argv[i + 1]
            i += 2
        else:
            pos.append(argv[i])
            i += 1
    return cmd, pos, opts


def main():
    cmd, pos, opts = _parse_cli(sys.argv)
    out_root = opts.get('--out-root', ANHIR_OUT_ROOT)

    if cmd == 'inspect':
        if not pos:
            print('usage: run_anhir_coad.py inspect <anhir_dir> [--csv <dataset.csv>] [--scale <scale>] [--pair <id>] [--qa-png <path>]')
            sys.exit(2)
        qa_png = opts.get('--qa-png', os.path.join(out_root, 'qa_landmarks_check.png'))
        info = inspect_coad_dataset(
            pos[0],
            dataset_csv=opts.get('--csv'),
            scale_override=opts.get('--scale'),
            qa_pair_id=opts.get('--pair'),
            qa_png=qa_png,
        )
        print(json.dumps(info, indent=2))
        return

    if cmd in ('patina', 'patina-similarity', 'patina-non_rigid', 'valis-default'):
        if not pos:
            print(f'usage: run_anhir_coad.py {cmd} <anhir_dir> [--csv <dataset.csv>] [--scale <scale>] [pair_id ...]')
            sys.exit(2)
        data_dir = pos[0]
        wanted = set(pos[1:])
        open_pairs, _hidden, _meta = load_coad_pairs(data_dir, dataset_csv=opts.get('--csv'), scale_override=opts.get('--scale'))
        if wanted:
            open_pairs = [p for p in open_pairs if p['id'] in wanted or p['tissue_set'] in wanted]
        if cmd in ('patina', 'patina-similarity'):
            for p in open_pairs:
                run_patina_pair(p, 'similarity', out_root=out_root)
        if cmd in ('patina', 'patina-non_rigid'):
            for p in open_pairs:
                run_patina_pair(p, 'non_rigid', out_root=out_root)
        if cmd == 'valis-default':
            for p in open_pairs:
                run_valis_pair(p, out_root=out_root)
        return

    if cmd == 'report':
        runs = {
            'Patina similarity': _load_runs(out_root, 'anhir-coad-patina-similarity'),
            'Patina non-rigid': _load_runs(out_root, 'anhir-coad-patina-non_rigid'),
            'VALIS default (non-rigid)': _load_runs(out_root, 'anhir-coad-valis-default'),
        }
        md = build_coad_report(runs)
        out_md = opts.get('--out-md')
        if out_md:
            os.makedirs(os.path.dirname(os.path.abspath(out_md)), exist_ok=True)
            with open(out_md, 'w') as f:
                f.write(md)
            print(f'Wrote {out_md}')
        else:
            print(md)
        out_csv = opts.get('--out-csv')
        if out_csv:
            n_rows = export_coad_pairs_csv(runs, out_csv)
            print(f'Wrote {n_rows} rows to {out_csv}')
        return

    print(__doc__)


if __name__ == '__main__':
    main()
