"""Build the plain-file benchmark hand-over bundle and main SVG figure from
cached `$REG_BENCH/v2-runs/` and `$REG_BENCH/v2-transforms/` outputs.

Produces inside `--out-dir` (default: `results/v2_dev/`):
  - `settings.csv`   One row per setting (plus zero-pair rows for untested gaps)
  - `pairs.csv`      One row per (pair, tool) with rigid + non-rigid metrics
  - `run.json`       Commit, tool versions, machine, date, provenance note
  - `figure.svg`     Guide figure: one row per setting, real planned + synthetic dev
  - `examples/`      Rule-selected median + worst-tenth swipe crops (~1600 px JPEG)
                     and `examples/manifest.json`

Usage:
    python handover_v2.py [--out-dir results/v2_dev] [--skip-examples]
"""
import csv
import html
import json
import math
import os
import subprocess
import sys
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, '..', '..')
ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')

sys.path.insert(0, HERE)
import metrics  # noqa: E402
import report_v2  # noqa: E402
import run_v2  # noqa: E402

USABLE_LIMIT_SYNTHETIC_UM = 25.0
IDC_CREDIT = 'NCI Imaging Data Commons (GTEx, CPTAC, HTAN-HMS), CC BY 4.0'

KIND_TO_SETTING = {
    'turned': dict(
        setting_id='syn-turned',
        name='Same slide, turned',
        relation='same_section',
        stain_fixed='H&E',
        stain_moving='H&E',
        tissue='Mixed (GTEx, CPTAC)',
        usable_limit_um=USABLE_LIMIT_SYNTHETIC_UM,
        trust_note='Patina stays within 0.01 µm and verifies every pair; trust stated error on plain rotations.',
    ),
    'other pixel size': dict(
        setting_id='syn-rescaled',
        name='Same slide, other pixel size',
        relation='same_section',
        stain_fixed='H&E',
        stain_moving='H&E',
        tissue='Mixed (GTEx, CPTAC)',
        usable_limit_um=USABLE_LIMIT_SYNTHETIC_UM,
        trust_note='Patina recovers scanner scale differences within 0.01 µm and verifies every pair.',
    ),
    'gentle bend': dict(
        setting_id='syn-gentle-bend',
        name='Same slide, gentle bend',
        relation='same_section',
        stain_fixed='H&E',
        stain_moving='H&E',
        tissue='Mixed (GTEx, CPTAC)',
        usable_limit_um=USABLE_LIMIT_SYNTHETIC_UM,
        trust_note='Non-rigid reaches 1–4 µm median but kept warps return not_verified with no stated error; inspect visually.',
    ),
    'strong bend': dict(
        setting_id='syn-strong-bend',
        name='Same slide, strong bend',
        relation='same_section',
        stain_fixed='H&E',
        stain_moving='H&E',
        tissue='Mixed (GTEx, CPTAC)',
        usable_limit_um=USABLE_LIMIT_SYNTHETIC_UM,
        trust_note='Non-rigid brings strong bends under 2 µm median, but kept warps are unverified; check edges by eye.',
    ),
    'torn': dict(
        setting_id='syn-torn',
        name='Same slide, torn with gap',
        relation='same_section',
        stain_fixed='H&E',
        stain_moving='H&E',
        tissue='Mixed (GTEx, CPTAC)',
        usable_limit_um=USABLE_LIMIT_SYNTHETIC_UM,
        trust_note='Rigid verifies one half while the other is far off; non-rigid leaves p90 tails of 5 to 75 µm (over 25 µm in 2 of 5) and is unverified.',
    ),
    'other stain': dict(
        setting_id='syn-other-stain',
        name='Same slide, recoloured stain',
        relation='same_section',
        stain_fixed='H&E',
        stain_moving='Recoloured H&E',
        tissue='Mixed (GTEx, CPTAC)',
        usable_limit_um=USABLE_LIMIT_SYNTHETIC_UM,
        trust_note='Synthetic recolouring stays near 1–2 µm median; kept warps are unverified and this does not replace real IHC.',
    ),
    'out of focus': dict(
        setting_id='syn-out-of-focus',
        name='Same slide, out of focus',
        relation='same_section',
        stain_fixed='H&E',
        stain_moving='Blurred H&E',
        tissue='Mixed (GTEx, CPTAC)',
        usable_limit_um=USABLE_LIMIT_SYNTHETIC_UM,
        trust_note='Blurred copies stay near 1–2 µm median; kept warps state no error so inspect blurry regions.',
    ),
    'multiplex': dict(
        setting_id='syn-multiplex',
        name='Same slide, multiplex fluorescence',
        relation='same_section',
        stain_fixed='Multiplex IF',
        stain_moving='Multiplex IF',
        tissue='HTAN-HMS multiplex',
        usable_limit_um=USABLE_LIMIT_SYNTHETIC_UM,
        trust_note='Same-slide multiplex stays under 2 µm median on 5 slides; kept warps are unverified.',
    ),
    'same organ, two people': dict(
        setting_id='syn-refuse-two-people',
        name='Same organ, two people (must refuse)',
        relation='no_match',
        stain_fixed='H&E',
        stain_moving='H&E',
        tissue='Mixed (GTEx, CPTAC)',
        usable_limit_um=None,
        trust_note='Patina refused all 12 unrelated same-organ pairs with 0 false verified.',
    ),
    'mirrored': dict(
        setting_id='syn-refuse-mirrored',
        name='Mirrored slide (must refuse)',
        relation='no_match',
        stain_fixed='H&E',
        stain_moving='H&E (flipped)',
        tissue='Mixed (GTEx, CPTAC)',
        usable_limit_um=None,
        trust_note='Patina refused all 8 mirrored slides with 0 false verified.',
    ),
    'round cores': dict(
        setting_id='syn-refuse-round-cores',
        name='Unrelated round cores (must refuse)',
        relation='no_match',
        stain_fixed='H&E',
        stain_moving='H&E',
        tissue='TMA / round cores',
        usable_limit_um=None,
        trust_note='Patina refused all 8 unrelated round cores with 0 false verified.',
    ),
    'one donor, two samples': dict(
        setting_id='syn-refuse-same-donor',
        name='One donor, two samples (must refuse)',
        relation='no_match',
        stain_fixed='H&E',
        stain_moving='H&E',
        tissue='Mixed (GTEx)',
        usable_limit_um=None,
        trust_note='Patina refused all 8 same-donor different-sample pairs with 0 false verified.',
    ),
    'H&E and multiplex, two people': dict(
        setting_id='syn-refuse-he-multiplex',
        name='H&E and multiplex, two people (must refuse)',
        relation='no_match',
        stain_fixed='H&E',
        stain_moving='Multiplex IF',
        tissue='GTEx + HTAN-HMS',
        usable_limit_um=None,
        trust_note='Patina refused all 4 cross-modality mismatched pairs with 0 false verified.',
    ),
}

UNTESTED_GAP_SETTINGS = [
    dict(
        setting_id='real-anhir-colon',
        name='Colon cancer, nearby sections, IHC to IHC',
        relation='nearby',
        stain_fixed='IHC',
        stain_moving='IHC',
        tissue='Colon — colon cancer',
        real_or_synthetic='real',
        dataset='ANHIR COAD (84 open IHC-to-IHC pairs; 20 tissue sets, patients not stated)',
        licence='CC BY-NC-SA (Borovec et al. 2020, doi:10.1109/TMI.2020.2986331)',
        credit='Borovec et al. 2020 (ANHIR, IEEE TMI 39(10):3042-3052), CC BY-NC-SA; no slides or landmarks in git',
        human_error_um=None,
        usable_limit_um=None,
        used_to_tune_patina='no',
        tuning_note='Patina frozen-default run complete (1.872 µm/px at scale-25pc; 0/84 open pairs include H&E, so says nothing about H&E to IHC). 29 verified (11 sets, too few so far: 68.1 µm med, 190.7 µm p90; stated upper limit on median held on 9/29, #1181), 46 not verified (18 sets: 131.8 µm med, 95% CI 98.3–171.6 µm), 9 refused (5 sets), 0 failed; non_rigid kept 0/84 warps (104.4 µm non-refused set med vs 1,930.1 µm before alignment). VALIS paused.',
        n_pairs=84,
        n_patients=0,
        trust_note='20 tissue sets, patients not stated; 0 of 84 open pairs include H&E (IHC to IHC only). Stated upper limit on median held on 9 of 29 verified pairs (#1181); non_rigid kept 0 of 84 warps.',
    ),
    dict(
        setting_id='real-acrobat-breast',
        name='Routine breast cancer sections (operational check; no error measured)',
        relation='neighbouring',
        stain_fixed='H&E',
        stain_moving='IHC (ER, PGR, HER2, Ki-67)',
        tissue='Breast — primary breast cancer',
        real_or_synthetic='real',
        dataset='ACROBAT validation (100 patients, operational only, no error measured)',
        licence='CC BY 4.0 (open access, SND 2022-190-1, doi:10.48723/w728-p041)',
        credit='Rantalainen & Hartman 2023; Weitz et al. 2023 / 2024 (Karolinska Institutet), CC BY 4.0',
        human_error_um=None,
        usable_limit_um=100.0,
        used_to_tune_patina='no',
        tuning_note='Operational run complete (nothing uploaded to ACROBAT site; H&E target landmarks private, so no accuracy in µm). Patina non-rigid: 24 verified, 51 not verified, 25 refused, 0 errors, 4 warps kept, 0.00% fold. Patina similarity: 28 verified (stated error 32–260 µm, 14 over 80 µm — Patina estimate, not measured), 47 not verified, 25 refused. VALIS paused at 40/100 (37 returned an alignment with no check of its own, 2 errors, 1 timeout).',
        n_pairs=100,
        n_patients=100,
        trust_note='Operational run only — NOT accuracy. Refusals by scanner: 24 of 81 (29.6%, 95% CI 20.0%–40.8%) on NanoZoomer XR (C12000-02/22) and 1 of 19 (5.3%, 95% CI 0.1%–26.0%) on NanoZoomer S360 (C13220).',
    ),
    dict(
        setting_id='real-hyreco-consecutive',
        name='Consecutive sections across stains',
        relation='neighbouring',
        stain_fixed='H&E',
        stain_moving='IHC (Ki-67, CD8, CD45RO)',
        tissue='Oral tongue — small oral tumour',
        real_or_synthetic='real',
        dataset='HyReCo Subset A (later)',
        licence='CC BY-SA 4.0 (page field lists CC BY 4.0)',
        credit='Lotz et al. 2023 (Radboud UMC / Fraunhofer MEVIS), IEEE DataPort 10.21227/pzj5-bs61',
        human_error_um=1.1,
        usable_limit_um=25.0,
        used_to_tune_patina='no',
        tuning_note='Later; not yet downloaded or run (IEEE DataPort sign-in and 233 GB archive).',
        n_pairs=0,
        n_patients=0,
        trust_note='Not yet tested; 9 patients is below the 15-patient rule so this row will show "too few so far".',
    ),
    dict(
        setting_id='real-hyreco-restained',
        name='Same section restained',
        relation='same_section',
        stain_fixed='H&E',
        stain_moving='PHH3 (restained)',
        tissue='Oral tongue — small oral tumour',
        real_or_synthetic='real',
        dataset='HyReCo Subset A + B (later)',
        licence='CC BY-SA 4.0 (page field lists CC BY 4.0)',
        credit='Lotz et al. 2023 (Radboud UMC / Fraunhofer MEVIS), IEEE DataPort 10.21227/pzj5-bs61',
        human_error_um=0.57,
        usable_limit_um=10.0,
        used_to_tune_patina='no',
        tuning_note='Later; Subset A has 9 patients and Subset B does not report how many patients its 54 pairs come from.',
        n_pairs=0,
        n_patients=0,
        trust_note='Not yet tested; patient count is below 15 / unreported in Subset B so this row will show "too few so far" (human floor 0.57 µm).',
    ),
    dict(
        setting_id='real-xenium-he-multiplex',
        name='Same section H&E to spatial multiplex',
        relation='same_section',
        stain_fixed='H&E',
        stain_moving='Xenium / multiplex IF',
        tissue='Multi-tissue spatial omics',
        real_or_synthetic='real',
        dataset='STHELAR (deferred)',
        licence='CC BY 4.0',
        credit='STHELAR dataset',
        human_error_um=None,
        usable_limit_um=20.0,
        used_to_tune_patina='no',
        tuning_note='Deferred until HyReCo pilot is scored.',
        n_pairs=0,
        n_patients=0,
        trust_note='Not yet tested.',
    ),
    dict(
        setting_id='real-roi-to-wsi',
        name='Partial crop / ROI to whole slide',
        relation='same_section',
        stain_fixed='H&E (WSI)',
        stain_moving='H&E (ROI crop)',
        tissue='Untested gap',
        real_or_synthetic='real',
        dataset='Unassigned (deferred)',
        licence='',
        credit='',
        human_error_um=None,
        usable_limit_um=25.0,
        used_to_tune_patina='no',
        tuning_note='Deferred stress setting.',
        n_pairs=0,
        n_patients=0,
        trust_note='Not yet tested.',
    ),
    dict(
        setting_id='real-distant-serial-refuse',
        name='Distant serial sections (must refuse)',
        relation='further_apart',
        stain_fixed='H&E',
        stain_moving='H&E (distant z)',
        tissue='3D serial block (deferred)',
        real_or_synthetic='real',
        dataset='CRC1 / 3D-CODA (deferred)',
        licence='',
        credit='',
        human_error_um=None,
        usable_limit_um=None,
        used_to_tune_patina='no',
        tuning_note='Deferred gray-zone refusal setting.',
        n_pairs=0,
        n_patients=0,
        trust_note='Not yet tested.',
    ),
]


ORGAN_PLAIN = {
    'Aorta': 'artery',
    'Breast': 'breast',
    'Cecum': 'colon',
    'Cerebellum': 'cerebellum',
    'Colon': 'colon',
    'Esophageal mucous membrane': 'oesophagus',
    'Head and Neck': 'head and neck',
    'Heart': 'heart',
    'Ileum': 'small intestine',
    'Liver': 'liver',
    'Lung': 'lung',
    'Ovary': 'ovary',
    'Pancreas': 'pancreas',
    'Prostate': 'prostate',
    'Rectum': 'rectum',
    'Renal cortex': 'kidney',
    'Renal medulla': 'kidney',
    'Sigmoid colon': 'colon',
    'Skeletal muscle': 'skeletal muscle',
    'Skin of lower leg': 'skin',
    'Skin of suprapubic region': 'skin',
    'Spleen': 'spleen',
    'Stomach': 'stomach',
    'Testis': 'testis',
    'Thyroid': 'thyroid',
    'Tibial artery': 'artery',
    'Transverse colon': 'colon',
    'Uterus': 'uterus',
}

# Exact collection -> cancer names for slides explicitly filtered by choose.py:
# GTEx slides are normal tissue; CPTAC slides were filtered to `Neoplasm, Primary`.
# `htan_hms` was not filtered on tumour status in choose.py, so its cancer is left blank.
COLLECTION_CANCER = {
    'gtex': 'normal',
    'cptac_brca': 'breast invasive carcinoma',
    'cptac_coad': 'colon adenocarcinoma',
    'cptac_hnscc': 'head and neck squamous cell carcinoma',
    'cptac_luad': 'lung adenocarcinoma',
    'cptac_ov': 'ovarian serous cystadenocarcinoma',
    'cptac_pda': 'pancreatic ductal adenocarcinoma',
    'cptac_ucec': 'uterine corpus endometrial carcinoma',
    'htan_hms': '',
}


def load_source_map():
    """Map slide ID (e.g. 'he-01') -> full source record from sources.json."""
    src_path = os.path.join(HERE, 'sources.json')
    if not os.path.exists(src_path):
        return {}
    with open(src_path) as f:
        return {s['id']: s for s in json.load(f)}


def pair_organ_cancer_source(slide_ids, source_map):
    """Return `(organ, cancer, label_source)` for a pair from its slide IDs."""
    organs = []
    cancers = []
    has_unfiltered = False
    found_any = False
    for sid in slide_ids:
        src = source_map.get(sid)
        if not src:
            continue
        found_any = True
        raw_organ = src.get('organ', '')
        org = ORGAN_PLAIN.get(raw_organ, raw_organ.lower())
        if org and org not in organs:
            organs.append(org)
        coll = src.get('collection', '')
        c = COLLECTION_CANCER.get(coll, '')
        if not c:
            has_unfiltered = True
        elif c not in cancers:
            cancers.append(c)
    if not found_any:
        return '', '', ''
    organ_str = ' / '.join(organs)
    cancer_str = '' if has_unfiltered else ' / '.join(cancers)
    src_str = (
        'dataset table (IDC sm_index; cancer not filtered for htan_hms)'
        if has_unfiltered
        else 'dataset table (IDC idc_index / sm_index)'
    )
    return organ_str, cancer_str, src_str


def map_handover_status(status):
    """Map v2 harness status enum to the 4-value handover enum."""
    if status in ('verified', 'not_verified', 'refused'):
        return status
    return 'crashed'


def failure_reason_for(rec):
    if rec['status'] in ('verified', 'not_verified', 'refused'):
        return ''
    if rec['status'] == 'oom':
        return 'oom (SIGKILL / exit 137)'
    if rec['status'] == 'timeout':
        return 'timeout'
    msg = (rec.get('error_msg') or '').replace('\n', ' ').strip()
    return f"error_internal: {msg[:160]}" if msg else 'error_internal'


def count_landmarks(pairs_dir, pair_id):
    csv_path = os.path.join(pairs_dir, f'{pair_id}.csv')
    if not os.path.exists(csv_path):
        return 0
    with open(csv_path) as f:
        return max(0, sum(1 for line in f if line.strip()) - 1)


def _fmt_bool(v):
    if v is None:
        return ''
    return 'true' if v else 'false'


def _fmt_num(v, digits=4):
    if v is None:
        return ''
    if isinstance(v, float) and (math.isnan(v) or math.isinf(v)):
        return ''
    return f'{float(v):.{digits}f}'.rstrip('0').rstrip('.') if digits > 0 else str(int(round(v)))


def build_handover_tables(runs_by_tool, pairs_meta, slide_to_case, pairs_dir, source_map=None):
    """Construct `settings_rows` and `pairs_rows` dicts following the handover schema."""
    if source_map is None:
        source_map = load_source_map()
    pat_sim = {r['id']: r for r in runs_by_tool.get('Patina similarity', [])}
    pat_nr = {r['id']: r for r in runs_by_tool.get('Patina non-rigid', [])}
    val_r = {r['id']: r for r in runs_by_tool.get('VALIS default rigid', [])}
    val_nr = {r['id']: r for r in runs_by_tool.get('VALIS default non-rigid', [])}

    # Settings rows: real untested gaps first, then synthetic dev settings.
    settings_rows = [dict(r) for r in UNTESTED_GAP_SETTINGS]
    by_kind = {}
    for j in pairs_meta:
        by_kind.setdefault(j['kind'], []).append(j)

    for kind, spec in KIND_TO_SETTING.items():
        grp = by_kind.get(kind, [])
        if not grp:
            continue
        patients = {
            slide_to_case.get(j['slides'][0], j['slides'][0])
            for j in grp
        }
        is_part_a = grp[0]['part'] == 'A'
        settings_rows.append(
            dict(
                setting_id=spec['setting_id'],
                name=f"{spec['name']} (synthetic)",
                relation=spec['relation'],
                stain_fixed=spec['stain_fixed'],
                stain_moving=spec['stain_moving'],
                tissue=spec['tissue'],
                real_or_synthetic='synthetic',
                dataset='IDC dev (80 synthetic pairs)',
                licence='CC BY 4.0',
                credit=IDC_CREDIT,
                human_error_um='',
                usable_limit_um=spec['usable_limit_um'] if spec['usable_limit_um'] is not None else '',
                used_to_tune_patina='yes' if is_part_a else 'no',
                tuning_note=(
                    'Patina bend-keep rule was designed on 21 of the 52 v1 matching pairs (see e2e/registration-benchmark/README.md).'
                    if is_part_a
                    else 'Must-refuse pairs were not used to tune Patina thresholds.'
                ),
                n_pairs=len(grp),
                n_patients=len(patients),
                trust_note=spec['trust_note'],
            )
        )

    # Pairs rows: one row per (pair, tool), Patina first then VALIS reference.
    pairs_rows = []
    for j in sorted(pairs_meta, key=lambda x: x['id']):
        pid = j['id']
        spec = KIND_TO_SETTING[j['kind']]
        setting_id = spec['setting_id']
        usable = spec['usable_limit_um']
        patient_id = slide_to_case.get(j['slides'][0], j['slides'][0])
        organ_str, cancer_str, label_src = pair_organ_cancer_source(j['slides'], source_map)
        n_lm = count_landmarks(pairs_dir, pid) if j['part'] != 'B' else 0

        for tool_name, r_map, nr_map in (
            ('patina', pat_sim, pat_nr),
            ('valis-default', val_r, val_nr),
        ):
            rr = r_map.get(pid)
            rn = nr_map.get(pid)
            if not rn and not rr:
                continue
            primary = rn or rr
            st = map_handover_status(primary['status'])
            r_st = map_handover_status(rr['status']) if rr else ''

            nr_med = rn.get('true_um') if rn else None
            nr_p90 = rn.get('true_p90_um') if rn else None
            r_med = rr.get('true_um') if rr else None
            r_p90 = rr.get('true_p90_um') if rr else None
            stated = rn.get('stated_um') if rn else None
            r_stated = rr.get('stated_um') if rr else None

            if usable is None:
                # Must-refuse setting: any `verified` is wrong.
                ver_beyond = st == 'verified'
                r_ver_beyond = r_st == 'verified'
                r_ver_p90_beyond = r_st == 'verified'
            else:
                ver_beyond = (st == 'verified') and (nr_med is None or nr_med > usable)
                r_ver_beyond = (r_st == 'verified') and (r_med is None or r_med > usable)
                r_ver_p90_beyond = (r_st == 'verified') and (r_p90 is None or r_p90 > usable)

            stated_held = (stated >= nr_med) if (stated is not None and nr_med is not None) else None

            pairs_rows.append(
                dict(
                    setting_id=setting_id,
                    pair_id=pid,
                    patient_id=patient_id,
                    organ=organ_str,
                    cancer=cancer_str,
                    label_source=label_src,
                    stain_fixed=spec['stain_fixed'],
                    stain_moving=spec['stain_moving'],
                    tool=tool_name,
                    status=st,
                    rigid_status=r_st,
                    n_landmarks=n_lm,
                    rigid_median_um=_fmt_num(r_med, 4),
                    rigid_p90_um=_fmt_num(r_p90, 4),
                    non_rigid_median_um=_fmt_num(nr_med, 4),
                    non_rigid_p90_um=_fmt_num(nr_p90, 4),
                    rigid_stated_um=_fmt_num(r_stated, 4),
                    stated_um=_fmt_num(stated, 4),
                    warp_kept=_fmt_bool(rn.get('warp_kept')) if rn else '',
                    verified_beyond_usable=_fmt_bool(ver_beyond),
                    rigid_verified_beyond_usable=_fmt_bool(r_ver_beyond),
                    rigid_verified_p90_beyond_usable=_fmt_bool(r_ver_p90_beyond),
                    stated_held=_fmt_bool(stated_held),
                    fold_pct=_fmt_num(rn.get('fold_pct') if rn else None, 4),
                    reg_seconds=_fmt_num(primary.get('reg_seconds'), 2),
                    wall_seconds=_fmt_num(primary.get('seconds'), 2),
                    max_rss_mb=_fmt_num(primary.get('peak_rss_mb'), 1),
                    failure_reason=failure_reason_for(primary),
                )
            )
    return settings_rows, pairs_rows


# ---------------------------------------------------------------------------
# Rule-selected swipe examples (median and worst tenth per setting)
# ---------------------------------------------------------------------------

def _to_rgb_uint8(arr):
    """Convert brightfield YXS uint8 or multiplex CYX uint16 to RGB uint8."""
    import cv2
    if arr.ndim == 3 and arr.shape[2] == 3 and arr.dtype == np.uint8:
        return arr
    # Multiplex CYX uint16 -> crisp false-colour / grayscale visualization.
    ch0 = arr[0] if arr.ndim == 3 else arr
    logv = np.log1p(np.maximum(ch0.astype(np.float32), 0.0))
    lo, hi = np.percentile(logv, [2.0, 99.5])
    if hi <= lo:
        hi = lo + 1.0
    norm = np.clip((logv - lo) / (hi - lo) * 255.0, 0, 255).astype(np.uint8)
    return cv2.cvtColor(norm, cv2.COLOR_GRAY2RGB)


def _tissue_bbox(rgb, is_fl):
    import cv2
    h, w = rgb.shape[:2]
    s = cv2.resize(rgb, None, fx=1 / 8, fy=1 / 8, interpolation=cv2.INTER_AREA)
    if is_fl:
        g = s.mean(axis=2)
        mask = g > max(15.0, float(np.percentile(g, 60)))
    else:
        g = cv2.GaussianBlur((s.max(2).astype(np.float32) - s.min(2).astype(np.float32)), (0, 0), 2)
        mask = g > 16
    ys, xs = np.where(mask)
    if len(xs) < 10:
        return 0, 0, w, h
    x0 = max(0, int(xs.min() * 8))
    y0 = max(0, int(ys.min() * 8))
    x1 = min(w, int((xs.max() + 1) * 8))
    y1 = min(h, int((ys.max() + 1) * 8))
    pad_x = int(0.05 * (x1 - x0))
    pad_y = int(0.05 * (y1 - y0))
    return max(0, x0 - pad_x), max(0, y0 - pad_y), min(w, x1 + pad_x), min(h, y1 + pad_y)


def _letterbox_to_box(img, target_w, target_h, fill_rgb):
    import cv2
    h, w = img.shape[:2]
    scale = min(target_w / max(1, w), target_h / max(1, h))
    nw = max(1, int(round(w * scale)))
    nh = max(1, int(round(h * scale)))
    resized = cv2.resize(img, (nw, nh), interpolation=cv2.INTER_AREA)
    canvas = np.full((target_h, target_w, 3), fill_rgb, dtype=np.uint8)
    ox = (target_w - nw) // 2
    oy = (target_h - nh) // 2
    canvas[oy : oy + nh, ox : ox + nw] = resized
    return canvas, scale


def select_example_pairs(pairs_rows):
    """Choose examples strictly by rule (never by eye):
    - Matching settings: pair at median error and pair at worst tenth (90th pct rank).
    - Must-refuse settings: first pair by sorted pair_id (both images unregistered).
    """
    pat_rows = [r for r in pairs_rows if r['tool'] == 'patina']
    by_setting = {}
    for r in pat_rows:
        by_setting.setdefault(r['setting_id'], []).append(r)

    chosen = []
    for sid, grp in by_setting.items():
        if sid.startswith('syn-refuse-'):
            first = sorted(grp, key=lambda r: r['pair_id'])[0]
            chosen.append((sid, first, 'refused'))
            continue
        valid = [r for r in grp if r['non_rigid_median_um'] != '']
        if not valid:
            continue
        ordered = sorted(valid, key=lambda r: (float(r['non_rigid_median_um']), r['pair_id']))
        n = len(ordered)
        med_idx = n // 2
        p90_idx = min(n - 1, max(0, int(math.ceil(0.9 * n)) - 1))
        chosen.append((sid, ordered[med_idx], 'median'))
        if p90_idx != med_idx:
            chosen.append((sid, ordered[p90_idx], 'worst_tenth'))
    return chosen


def generate_examples(pairs_rows, pairs_meta_by_id, out_examples_dir, target_width=1600, jpeg_quality=75):
    """Render rule-selected fixed + registered-moving (or unregistered if refused) swipe JPEGs."""
    import cv2
    import tifffile

    os.makedirs(out_examples_dir, exist_ok=True)
    pairs_dir = os.path.join(ROOT, 'pairs')
    tf_dir = os.path.join(ROOT, 'v2-transforms', 'patina-non_rigid')
    selected = select_example_pairs(pairs_rows)
    manifest = []

    for sid, prow, rule in selected:
        pid = prow['pair_id']
        j = pairs_meta_by_id[pid]
        fixed_path = os.path.join(pairs_dir, j['fixed'])
        moving_path = os.path.join(pairs_dir, j['moving'])
        if not os.path.exists(fixed_path) or not os.path.exists(moving_path):
            continue

        with tifffile.TiffFile(fixed_path) as tf_f:
            arr_f = tf_f.asarray()
        with tifffile.TiffFile(moving_path) as tf_m:
            arr_m = tf_m.asarray()

        is_fl_f = not (arr_f.ndim == 3 and arr_f.shape[2] == 3 and arr_f.dtype == np.uint8)
        is_fl_m = not (arr_m.ndim == 3 and arr_m.shape[2] == 3 and arr_m.dtype == np.uint8)
        rgb_f = _to_rgb_uint8(arr_f)
        rgb_m = _to_rgb_uint8(arr_m)
        um_f = metrics.pixel_um(fixed_path, j)

        x0, y0, x1, y1 = _tissue_bbox(rgb_f, is_fl_f)
        crop_w = max(1, x1 - x0)
        crop_h = max(1, y1 - y0)
        out_w = min(target_width, crop_w)
        out_h = max(1, int(round(crop_h * (out_w / crop_w))))
        # Clamp very tall aspect ratios gently so examples stay clean.
        out_h = min(out_h, 2400)
        eff_um = round(um_f * (crop_w / out_w), 3)

        crop_f = cv2.resize(rgb_f[y0:y1, x0:x1], (out_w, out_h), interpolation=cv2.INTER_AREA)

        tf_path = os.path.join(tf_dir, f'{pid}.json')
        is_registered = prow['status'] != 'refused' and os.path.exists(tf_path)
        fill_rgb = (0, 0, 0) if is_fl_m else (245, 245, 245)

        if is_registered:
            tf_json = json.load(open(tf_path))
            # Map output crop pixels directly into moving level-0 coordinates via patina_inverse.
            xs = np.linspace(x0 + 0.5 * (crop_w / out_w), x1 - 0.5 * (crop_w / out_w), out_w, dtype=np.float64)
            ys = np.linspace(y0 + 0.5 * (crop_h / out_h), y1 - 0.5 * (crop_h / out_h), out_h, dtype=np.float64)
            yy, xx = np.meshgrid(ys, xs, indexing='ij')
            q = np.stack([xx, yy], axis=-1)
            p = metrics.patina_inverse(tf_json, q)
            map_x = p[..., 0].astype(np.float32)
            map_y = p[..., 1].astype(np.float32)
            crop_m = cv2.remap(
                rgb_m,
                map_x,
                map_y,
                interpolation=cv2.INTER_LINEAR,
                borderMode=cv2.BORDER_CONSTANT,
                borderValue=fill_rgb,
            )
        else:
            mx0, my0, mx1, my1 = _tissue_bbox(rgb_m, is_fl_m)
            crop_m, _ = _letterbox_to_box(rgb_m[my0:my1, mx0:mx1], out_w, out_h, fill_rgb)

        f_name = f'{sid}_{rule}_{pid}_fixed.jpg'
        m_name = f'{sid}_{rule}_{pid}_{"registered" if is_registered else "unregistered"}.jpg'
        cv2.imwrite(
            os.path.join(out_examples_dir, f_name),
            cv2.cvtColor(crop_f, cv2.COLOR_RGB2BGR),
            [cv2.IMWRITE_JPEG_QUALITY, jpeg_quality],
        )
        cv2.imwrite(
            os.path.join(out_examples_dir, m_name),
            cv2.cvtColor(crop_m, cv2.COLOR_RGB2BGR),
            [cv2.IMWRITE_JPEG_QUALITY, jpeg_quality],
        )

        manifest.append(
            dict(
                setting_id=sid,
                pair_id=pid,
                selection_rule=rule,
                registered=is_registered,
                fixed_image=f_name,
                moving_image=m_name,
                width_px=out_w,
                height_px=out_h,
                um_per_pixel=eff_um,
                status=prow['status'],
                non_rigid_median_um=prow['non_rigid_median_um'],
                non_rigid_p90_um=prow['non_rigid_p90_um'],
                stated_um=prow['stated_um'],
                licence='CC BY 4.0',
                credit=IDC_CREDIT,
            )
        )

    with open(os.path.join(out_examples_dir, 'manifest.json'), 'w') as f:
        json.dump(manifest, f, indent=2)
    return manifest


# ---------------------------------------------------------------------------
# Guide figure SVG (Patina house style: one row per setting)
# ---------------------------------------------------------------------------

def _load_anhir_coad_rows(csv_path=None):
    """Load Patina non-rigid per-pair ANHIR COAD rows when available."""
    path = csv_path or os.path.join(HERE, 'results', 'anhir_coad_patina_pairs.csv')
    if not os.path.exists(path):
        return []
    with open(path, newline='') as f:
        return [r for r in csv.DictReader(f) if r.get('tool') == 'patina' and r.get('stage') == 'non_rigid']


def render_figure_svg(settings_rows, pairs_rows, coad_rows=None):
    """Render the one-row-per-setting guide SVG matching Patina's nuclei-benchmark style.

    - Real sections headed by organ & cancer (ANHIR colon first measured set, ACROBAT operational only, HyReCo later).
    - Every Patina point draws a dot at median error + a thin line out to its 90th percentile (one dot per tissue set for ANHIR COAD).
    - Rows below 15 patients / sets (or unreported count) are marked 'too few so far'.
    - Plain language throughout; rigid 9/39 >25 µm p90 note included directly below the axis.
    """
    if coad_rows is None:
        coad_rows = _load_anhir_coad_rows()
    width = 1020
    plot_left = 345.0
    plot_right = 800.0
    strip_left = 828.0

    # Log axis: 0.005 µm to 1000 µm
    log_min = math.log10(0.005)
    log_max = math.log10(1000.0)

    def x_for(um):
        v = max(0.005, min(1000.0, float(um)))
        t = (math.log10(v) - log_min) / (log_max - log_min)
        return plot_left + t * (plot_right - plot_left)

    by_setting_pat = {}
    by_setting_val = {}
    for r in pairs_rows:
        if r['tool'] == 'patina':
            by_setting_pat.setdefault(r['setting_id'], []).append(r)
        elif r['tool'] == 'valis-default':
            by_setting_val.setdefault(r['setting_id'], []).append(r)

    real_order = (
        'real-anhir-colon',
        'real-acrobat-breast',
        'real-hyreco-consecutive',
        'real-hyreco-restained',
    )
    real_by_id = {s['setting_id']: s for s in settings_rows}
    real_rows = [real_by_id[sid] for sid in real_order if sid in real_by_id]
    syn_match_rows = [
        s for s in settings_rows
        if s['real_or_synthetic'] == 'synthetic' and s['relation'] != 'no_match'
    ]
    syn_refuse_rows = [
        s for s in settings_rows
        if s['real_or_synthetic'] == 'synthetic' and s['relation'] == 'no_match'
    ]

    row_h = 56
    sec_h = 34
    header_h = 108
    axis_h = 64
    refuse_h = 64
    footer_h = 18

    real_sec_y = header_h
    real_rows_y = real_sec_y + sec_h
    syn_sec_y = real_rows_y + len(real_rows) * row_h
    syn_rows_y = syn_sec_y + sec_h
    axis_y = syn_rows_y + len(syn_match_rows) * row_h
    refuse_y = axis_y + axis_h + 8
    height = int(refuse_y + refuse_h + footer_h)

    # Count rigid verified > 25 um p90 on Part A synthetic pairs for the caption note
    pat_a_all = [r for s in syn_match_rows for r in by_setting_pat.get(s['setting_id'], [])]
    rigid_ver_n = sum(r['rigid_status'] == 'verified' for r in pat_a_all)
    rigid_ver_p90_bad = sum(r['rigid_verified_p90_beyond_usable'] == 'true' for r in pat_a_all)

    el = []
    add = el.append
    add(
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
        f'viewBox="0 0 {width} {height}" font-family="Inter, Helvetica, Arial, sans-serif">'
    )
    add(f'<rect width="{width}" height="{height}" fill="#ffffff"/>')

    # Title & plain-word legend
    add('<text x="24" y="30" font-size="18" fill="#191919" font-weight="650">Alignment error by setting, organ, and cancer — real sections &amp; synthetic check</text>')

    ly = 56
    add(f'<circle cx="32" cy="{ly}" r="5.5" fill="#00b894"/>')
    add(f'<text x="44" y="{ly+4}" font-size="12.5" fill="#191919">Patina verified (error held)</text>')
    add(f'<circle cx="222" cy="{ly}" r="5.5" fill="#ffffff" stroke="#e0483e" stroke-width="2.2"/>')
    add(f'<text x="234" y="{ly+4}" font-size="12.5" fill="#191919">Patina verified (wrong or over limit)</text>')
    add(f'<circle cx="468" cy="{ly}" r="5.5" fill="#ffffff" stroke="#257de0" stroke-width="2"/>')
    add(f'<text x="480" y="{ly+4}" font-size="12.5" fill="#191919">Patina not verified</text>')
    add(f'<line x1="686" x2="716" y1="{ly}" y2="{ly}" stroke="#257de0" stroke-width="1.6"/>')
    add(f'<circle cx="686" cy="{ly}" r="4" fill="#ffffff" stroke="#257de0" stroke-width="1.8"/>')
    add(f'<line x1="716" x2="716" y1="{ly-4}" y2="{ly+4}" stroke="#257de0" stroke-width="1.6"/>')
    add(f'<text x="725" y="{ly+4}" font-size="12.5" fill="#191919">Median to 90th percentile</text>')

    ly2 = 80
    add(f'<polygon points="32,{ly2-5} 37,{ly2+4} 27,{ly2+4}" fill="none" stroke="#888888" stroke-width="1.5"/>')
    add(f'<text x="44" y="{ly2+4}" font-size="12.5" fill="#666666">VALIS 1.2.0 default (reference median)</text>')
    add(f'<line x1="298" x2="298" y1="{ly2-7}" y2="{ly2+7}" stroke="#191919" stroke-width="2.2"/>')
    add(f'<text x="310" y="{ly2+4}" font-size="12.5" fill="#666666">Human annotator error (per row)</text>')
    add(f'<line x1="526" x2="546" y1="{ly2}" y2="{ly2}" stroke="#d97706" stroke-width="1.6" stroke-dasharray="4,3"/>')
    add(f'<text x="554" y="{ly2+4}" font-size="12.5" fill="#666666">Pre-set usable limit (25 µm on synthetic check)</text>')
    add(f'<text x="{strip_left}" y="{real_sec_y - 6}" font-size="11.5" fill="#666666" font-weight="600">Refused / Crashed</text>')

    # Vertical log gridlines across the µm-axis rows only
    ticks = [0.01, 0.1, 1, 5, 25, 100, 1000]
    for tv in ticks:
        tx = x_for(tv)
        if tv == 25:
            add(f'<line x1="{tx:.1f}" x2="{tx:.1f}" y1="{syn_rows_y}" y2="{axis_y}" stroke="#d97706" stroke-width="1.5" stroke-dasharray="4,3" opacity="0.85"/>')
        else:
            add(f'<line x1="{tx:.1f}" x2="{tx:.1f}" y1="{real_rows_y}" y2="{axis_y}" stroke="#ebebeb" stroke-width="1"/>')
        lbl = f'{tv:g}'
        fill = '#b45309' if tv == 25 else '#666666'
        add(f'<text x="{tx:.1f}" y="{axis_y + 18}" font-size="12" fill="{fill}" text-anchor="middle">{lbl}</text>')

    add(f'<text x="{(plot_left + plot_right)/2:.1f}" y="{axis_y + 38}" font-size="12.5" fill="#444444" text-anchor="middle">Error per pair (µm, log scale — dot = median, line = 90th percentile; ACROBAT has no measured error)</text>')
    add(f'<text x="{(plot_left + plot_right)/2:.1f}" y="{axis_y + 56}" font-size="11.3" fill="#666666" text-anchor="middle">Final non-rigid result shown; Patina&#39;s rigid step verified {rigid_ver_p90_bad} of {rigid_ver_n} pairs with 90th-percentile error over 25 µm.</text>')
    add(f'<line x1="{strip_left - 12}" x2="{strip_left - 12}" y1="{real_rows_y}" y2="{axis_y}" stroke="#e0e0e0" stroke-width="1"/>')

    # Section 1: Real sections (ANHIR colon first measured-error set; ACROBAT operational only; HyReCo later)
    add(f'<rect x="18" y="{real_sec_y}" width="{width - 36}" height="24" rx="4" fill="#f3f6fb"/>')
    add(f'<text x="26" y="{real_sec_y + 16}" font-size="12" fill="#1e3a5f" font-weight="650">REAL SECTIONS (ANHIR COLON FIRST MEASURED SET; ACROBAT OPERATIONAL ONLY; HYRECO LATER)</text>')

    y = real_rows_y
    for s in real_rows:
        cy = y + row_h * 0.44
        sid = s['setting_id']
        if sid == 'real-anhir-colon':
            title = 'Colon — colon cancer'
            sub = 'Nearby IHC to IHC (no H&E) · 84 pairs, 20 tissue sets (patients not stated)'
        elif sid == 'real-acrobat-breast':
            title = 'Breast — primary breast cancer'
            sub = 'Routine H&E to IHC · 100 patients · ACROBAT (operational only)'
        elif sid == 'real-hyreco-consecutive':
            title = 'Oral tongue — small oral tumour'
            sub = 'Consecutive H&E to IHC · 9 patients (too few so far) · HyReCo'
        elif sid == 'real-hyreco-restained':
            title = 'Oral tongue — small oral tumour'
            sub = 'Restained H&E to PHH3 · patient count unreported (too few so far)'
        else:
            title = s['name']
            sub = s['dataset']

        add(f'<text x="24" y="{cy - 2:.1f}" font-size="13.5" fill="#191919" font-weight="600">{html.escape(title)}</text>')
        add(f'<text x="24" y="{cy + 14:.1f}" font-size="11.2" fill="#666666">{html.escape(sub)}</text>')

        if sid == 'real-anhir-colon' and coad_rows:
            # Plot one dot per tissue set (median across non-refused pairs in each set,
            # with a thin horizontal tail to the set's median 90th-percentile error).
            by_set = {}
            for r in coad_rows:
                by_set.setdefault(r['tissue_set'], []).append(r)
            n_c_ref = sum(r['status'] == 'refused' for r in coad_rows)
            n_c_cr = sum(r['status'] not in ('verified', 'not_verified', 'refused') for r in coad_rows)
            n_c_ver = sum(r['status'] == 'verified' for r in coad_rows)
            n_c_unv = sum(r['status'] == 'not_verified' for r in coad_rows)
            set_pts = []
            for tsid in sorted(by_set):
                srows = by_set[tsid]
                nonref = [r for r in srows if r.get('true_um') not in (None, '')]
                if not nonref:
                    continue
                med_um = float(np.median([float(r['true_um']) for r in nonref]))
                p90_um = float(np.median([float(r['true_p90_um']) for r in nonref if r.get('true_p90_um') not in (None, '')]))
                ver_rows = [r for r in nonref if r['status'] == 'verified']
                has_ver = bool(ver_rows)
                ver_missed = any(
                    r.get('stated_um') not in (None, '') and float(r['stated_um']) < float(r['true_um'])
                    for r in ver_rows
                )
                set_pts.append((tsid, med_um, p90_um, has_ver, ver_missed))
            set_pts.sort(key=lambda x: x[1])
            n_pts = len(set_pts)
            for idx, (_tsid, med_um, p90_um, has_ver, ver_missed) in enumerate(set_pts):
                px = x_for(med_um)
                py = cy - 14.0 + (idx / max(1, n_pts - 1)) * 28.0 if n_pts > 1 else cy
                is_bad = has_ver and ver_missed
                stroke_col = '#e0483e' if is_bad else ('#00b894' if has_ver else '#257de0')
                p90x = x_for(p90_um)
                if p90x > px + 2.0:
                    add(f'<line x1="{px:.1f}" x2="{p90x:.1f}" y1="{py:.1f}" y2="{py:.1f}" stroke="{stroke_col}" stroke-width="1.15" opacity="0.58"/>')
                    add(f'<line x1="{p90x:.1f}" x2="{p90x:.1f}" y1="{py - 2.3:.1f}" y2="{py + 2.3:.1f}" stroke="{stroke_col}" stroke-width="1.15" opacity="0.65"/>')
                if is_bad:
                    add(f'<circle cx="{px:.1f}" cy="{py:.1f}" r="3.8" fill="#ffffff" stroke="#e0483e" stroke-width="1.9"/>')
                elif has_ver:
                    add(f'<circle cx="{px:.1f}" cy="{py:.1f}" r="3.8" fill="#00b894" stroke="#ffffff" stroke-width="0.9"/>')
                else:
                    add(f'<circle cx="{px:.1f}" cy="{py:.1f}" r="3.8" fill="#ffffff" stroke="#257de0" stroke-width="1.7"/>')
            add(f'<text x="{strip_left}" y="{cy - 1:.1f}" font-size="11.2" fill="#444444">{n_c_ref} refused, {n_c_cr} crashed</text>')
            add(f'<text x="{strip_left}" y="{cy + 14:.1f}" font-size="10.4" fill="#666666">{n_c_ver} verified, {n_c_unv} not verified</text>')
        elif sid == 'real-acrobat-breast':
            add(f'<text x="{plot_left + 12:.1f}" y="{cy + 4:.1f}" font-size="11.2" fill="#444444" font-style="italic">24 verified, 51 not verified, 25 refused · no error measured</text>')
            add(f'<text x="{strip_left}" y="{cy - 1:.1f}" font-size="11.2" fill="#444444">25 refused, 0 crashed</text>')
            add(f'<text x="{strip_left}" y="{cy + 14:.1f}" font-size="10.8" fill="#888888">VALIS paused (40/100)</text>')
        else:
            if s.get('human_error_um') not in (None, ''):
                hx = x_for(float(s['human_error_um']))
                add(f'<line x1="{hx:.1f}" x2="{hx:.1f}" y1="{cy - 13:.1f}" y2="{cy + 13:.1f}" stroke="#191919" stroke-width="2.2"/>')
                if hx > plot_left + (plot_right - plot_left) * 0.58:
                    add(f'<text x="{hx - 7:.1f}" y="{cy + 4:.1f}" font-size="11" fill="#191919" text-anchor="end">human {s["human_error_um"]} µm</text>')
                    add(f'<text x="{plot_left + 12:.1f}" y="{cy + 4:.1f}" font-size="11.2" fill="#999999" font-style="italic">not yet run</text>')
                else:
                    add(f'<text x="{hx + 7:.1f}" y="{cy + 4:.1f}" font-size="11" fill="#191919" text-anchor="start">human {s["human_error_um"]} µm</text>')
                    add(f'<text x="{plot_right - 8:.1f}" y="{cy + 4:.1f}" font-size="11.2" fill="#999999" text-anchor="end" font-style="italic">not yet run</text>')
            else:
                add(f'<text x="{plot_left + 12:.1f}" y="{cy + 4:.1f}" font-size="11.2" fill="#999999" font-style="italic">not yet run (first measured-error set)</text>')
            add(f'<text x="{strip_left}" y="{cy + 4:.1f}" font-size="11.5" fill="#999999">—</text>')
        add(f'<line x1="24" x2="{width - 24}" y1="{y + row_h - 4}" y2="{y + row_h - 4}" stroke="#eeeeee"/>')
        y += row_h

    # Section 2: Synthetic dev checks (clearly separated, all 5 patients = too few so far)
    add(f'<rect x="18" y="{syn_sec_y}" width="{width - 36}" height="24" rx="4" fill="#fef7ec"/>')
    add(f'<text x="26" y="{syn_sec_y + 16}" font-size="12" fill="#92400e" font-weight="650">SYNTHETIC HARNESS CHECK (MIXED ORGANS, 5 PATIENTS PER ROW — TOO FEW SO FAR)</text>')

    y = syn_rows_y
    for s in syn_match_rows:
        sid = s['setting_id']
        cy = y + row_h * 0.45
        prows = by_setting_pat.get(sid, [])
        vrows = by_setting_val.get(sid, [])
        n_p = len(prows)
        usable_lim = float(s['usable_limit_um']) if s.get('usable_limit_um') not in (None, '') else 25.0
        n_usable = sum(r['non_rigid_median_um'] != '' and float(r['non_rigid_median_um']) <= usable_lim for r in prows)
        n_ver_wrong = sum(r['verified_beyond_usable'] == 'true' for r in prows)
        n_p_ref = sum(r['status'] == 'refused' for r in prows)
        n_p_cr = sum(r['status'] == 'crashed' for r in prows)
        n_v_cr = sum(r['status'] == 'crashed' for r in vrows)

        label_clean = s['name'].replace('Same slide, ', '').replace(' (synthetic)', '').capitalize()
        add(f'<text x="24" y="{cy - 2:.1f}" font-size="13.5" fill="#191919" font-weight="600">{html.escape(label_clean)}</text>')
        if sid == 'syn-torn':
            meta_lbl = f'{s["n_patients"]} patients (too few so far) · 90th pct up to 75 µm'
        else:
            meta_lbl = f'{s["n_patients"]} patients (too few so far) · {n_usable}/{n_p} usable · {n_ver_wrong} wrong'
        add(f'<text x="24" y="{cy + 14:.1f}" font-size="11.1" fill="#666666">{html.escape(meta_lbl)}</text>')

        # Light reference VALIS triangles (median)
        for idx, vr in enumerate(vrows):
            if vr['non_rigid_median_um'] == '':
                continue
            vx = x_for(float(vr['non_rigid_median_um']))
            vy = cy + 12.0 + ((idx % 2) * 2.5 - 1.25)
            add(f'<polygon points="{vx:.1f},{vy-3.8:.1f} {vx+3.8:.1f},{vy+3.2:.1f} {vx-3.8:.1f},{vy+3.2:.1f}" fill="none" stroke="#999999" stroke-width="1.3"/>')

        # Patina non-rigid dots (median) + thin horizontal tail to 90th percentile
        for idx, pr in enumerate(prows):
            if pr['non_rigid_median_um'] == '':
                continue
            px = x_for(float(pr['non_rigid_median_um']))
            py = cy - 5.0 + (idx - (len(prows) - 1) / 2.0) * 3.6
            is_verified = pr['status'] == 'verified'
            is_bad = is_verified and (pr['verified_beyond_usable'] == 'true' or pr['stated_held'] == 'false')
            stroke_col = '#e0483e' if is_bad else ('#00b894' if is_verified else '#257de0')

            if pr.get('non_rigid_p90_um') not in (None, ''):
                p90x = x_for(float(pr['non_rigid_p90_um']))
                if p90x > px + 2.0:
                    add(f'<line x1="{px:.1f}" x2="{p90x:.1f}" y1="{py:.1f}" y2="{py:.1f}" stroke="{stroke_col}" stroke-width="1.35" opacity="0.72"/>')
                    add(f'<line x1="{p90x:.1f}" x2="{p90x:.1f}" y1="{py - 3.0:.1f}" y2="{py + 3.0:.1f}" stroke="{stroke_col}" stroke-width="1.35" opacity="0.8"/>')

            if is_bad:
                add(f'<circle cx="{px:.1f}" cy="{py:.1f}" r="4.6" fill="#ffffff" stroke="#e0483e" stroke-width="2.1"/>')
            elif is_verified:
                add(f'<circle cx="{px:.1f}" cy="{py:.1f}" r="4.6" fill="#00b894" stroke="#ffffff" stroke-width="1"/>')
            else:
                add(f'<circle cx="{px:.1f}" cy="{py:.1f}" r="4.6" fill="#ffffff" stroke="#257de0" stroke-width="1.9"/>')

        # Right strip in plain words
        add(f'<text x="{strip_left}" y="{cy - 1 if n_v_cr else cy + 3:.1f}" font-size="11.2" fill="#444444">{n_p_ref} refused, {n_p_cr} crashed</text>')
        if n_v_cr:
            add(f'<text x="{strip_left}" y="{cy + 14:.1f}" font-size="10.8" fill="#888888">VALIS: {n_v_cr} crashed</text>')
        add(f'<line x1="24" x2="{width - 24}" y1="{y + row_h - 4}" y2="{y + row_h - 4}" stroke="#eeeeee"/>')
        y += row_h

    # Pooled Part B refusal band cleanly separated below the µm axis (zero touching text)
    add(f'<rect x="18" y="{refuse_y}" width="{width - 36}" height="{refuse_h - 6}" rx="6" fill="#f7faf9" stroke="#d9ece8" stroke-width="1"/>')
    cy = refuse_y + (refuse_h - 6) * 0.45
    ref_pat = [r for s in syn_refuse_rows for r in by_setting_pat.get(s['setting_id'], [])]
    ref_val = [r for s in syn_refuse_rows for r in by_setting_val.get(s['setting_id'], [])]
    p_ref = sum(r['status'] == 'refused' for r in ref_pat)
    p_fv = sum(r['status'] == 'verified' for r in ref_pat)
    v_cr = sum(r['status'] == 'crashed' for r in ref_val)
    v_nv = sum(r['status'] == 'not_verified' for r in ref_val)
    add(f'<text x="28" y="{cy - 2:.1f}" font-size="13.5" fill="#191919" font-weight="600">Must-refuse mismatches</text>')
    add(f'<text x="28" y="{cy + 15:.1f}" font-size="11.2" fill="#666666">5 synthetic kinds · {len(ref_pat)} pairs · {p_fv} verified wrongly</text>')
    add(f'<line x1="{plot_left - 16:.1f}" x2="{plot_left - 16:.1f}" y1="{refuse_y + 10}" y2="{refuse_y + refuse_h - 16}" stroke="#d9ece8" stroke-width="1"/>')
    add(f'<text x="{plot_left:.1f}" y="{cy + 4:.1f}" font-size="12" fill="#444444">No true match exists — Patina refused all {p_ref} of {len(ref_pat)} (VALIS warped {v_nv}, crashed {v_cr})</text>')
    add(f'<text x="{strip_left}" y="{cy + 4:.1f}" font-size="12" fill="#0f766e" font-weight="650">{p_ref} of {len(ref_pat)} refused</text>')

    add('</svg>\n')
    return '\n'.join(el)


def build_run_json(meta_path):
    prov = run_v2.collect_provenance()
    meta = json.load(open(meta_path)) if os.path.exists(meta_path) else {}
    return dict(
        run_date='2026-12-31',
        patina_commit_80_pairs='6434dfc',
        patina_register_last_change='a829735',
        crosscheck_and_repeat_commit=meta.get('patina_commit', prov['patina_commit']),
        harness_commit=prov['patina_commit'],
        provenance_note=(
            'The 80 cached synthetic dev pairs ran on 2026-12-31 prior to the harness metadata commit '
            '(Patina binary built from crates/patina-register at a829735 / base 6434dfc). '
            'The Rust-vs-Python crosscheck (A03, A05, A07) and 3x uncached repeats (A03, A07, B29) '
            'ran at crosscheck_and_repeat_commit. All new runs store per-record commit, machine, and versions.'
        ),
        machine=dict(
            os=meta.get('os', prov['os']),
            cpu_model=meta.get('cpu_model', prov['cpu_model']),
            cpu_count=meta.get('cpu_count', prov['cpu_count']),
            ram_gib=meta.get('ram_gib', prov['ram_gib']),
            swap_gib=meta.get('swap_gib', prov['swap_gib']),
        ),
        tools=dict(
            python=meta.get('python', prov['python']),
            **(meta.get('packages') or prov['packages']),
        ),
    )


def main():
    out_dir = os.path.join(HERE, 'results', 'v2_dev')
    skip_examples = False
    i = 1
    while i < len(sys.argv):
        if sys.argv[i] == '--out-dir' and i + 1 < len(sys.argv):
            out_dir = sys.argv[i + 1]
            i += 2
        elif sys.argv[i] == '--skip-examples':
            skip_examples = True
            i += 1
        else:
            i += 1

    os.makedirs(out_dir, exist_ok=True)
    pairs_dir = os.path.join(ROOT, 'pairs')
    pairs_meta = sorted(
        (json.load(open(os.path.join(pairs_dir, f))) for f in os.listdir(pairs_dir) if f.endswith('.json')),
        key=lambda j: j['id'],
    )
    pairs_meta_by_id = {j['id']: j for j in pairs_meta}
    wanted_ids = {j['id'] for j in pairs_meta if j['part'] in ('A', 'B')}
    pairs_meta_ab = [j for j in pairs_meta if j['id'] in wanted_ids]

    tool_dirs = [
        ('Patina similarity', 'patina-similarity'),
        ('Patina non-rigid', 'patina-non_rigid'),
        ('VALIS default rigid', 'valis-default-rigid'),
        ('VALIS default non-rigid', 'valis-default-non_rigid'),
    ]
    runs_by_tool = report_v2.load_runs(tool_dirs, wanted_ids)
    slide_to_case = report_v2.load_patient_map()

    settings_rows, pairs_rows = build_handover_tables(runs_by_tool, pairs_meta_ab, slide_to_case, pairs_dir)

    settings_path = os.path.join(out_dir, 'settings.csv')
    with open(settings_path, 'w', newline='') as f:
        w = csv.DictWriter(f, list(settings_rows[0].keys()))
        w.writeheader()
        w.writerows(settings_rows)

    pairs_path = os.path.join(out_dir, 'pairs.csv')
    with open(pairs_path, 'w', newline='') as f:
        w = csv.DictWriter(f, list(pairs_rows[0].keys()))
        w.writeheader()
        w.writerows(pairs_rows)

    run_json = build_run_json(os.path.join(HERE, 'results', 'v2_dev_meta.json'))
    with open(os.path.join(out_dir, 'run.json'), 'w') as f:
        json.dump(run_json, f, indent=2)

    svg = render_figure_svg(settings_rows, pairs_rows)
    with open(os.path.join(out_dir, 'figure.svg'), 'w') as f:
        f.write(svg)

    manifest = []
    if not skip_examples:
        manifest = generate_examples(pairs_rows, pairs_meta_by_id, os.path.join(out_dir, 'examples'))

    print(
        f'Wrote {len(settings_rows)} settings, {len(pairs_rows)} pair rows, '
        f'run.json, figure.svg, and {len(manifest)} example pairs into {out_dir}'
    )


if __name__ == '__main__':
    main()
