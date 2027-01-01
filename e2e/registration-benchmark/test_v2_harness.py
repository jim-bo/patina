"""Unit tests for the v2.1 registration benchmark metrics and blind harness."""
import math
import os
import sys
import unittest
import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import metrics  # noqa: E402


class MetricsV2Tests(unittest.TestCase):
    def test_patina_forward_and_inverse_affine_and_warp(self):
        # 90-degree rotation + translation
        aff = {'kind': 'affine', 'matrix': [0.0, -1.0, 100.0, 1.0, 0.0, 20.0]}
        pts = np.array([[10.0, 5.0], [30.0, 40.0]])
        fwd = metrics.patina_forward(aff, pts)
        np.testing.assert_allclose(fwd, [[95.0, 30.0], [60.0, 50.0]], atol=1e-9)
        inv = metrics.patina_inverse(aff, fwd)
        np.testing.assert_allclose(inv, pts, atol=1e-9)

        # Smooth constant shift warp: q + u(q) = affine(p) => q = affine(p) - u
        warp = {
            'kind': 'warp',
            'affine': [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            'field': {
                'cols': 4,
                'rows': 4,
                'origin': [0.0, 0.0],
                'spacing': [50.0, 50.0],
                'dx': [3.0] * 16,
                'dy': [-2.0] * 16,
            },
        }
        fwd_w = metrics.patina_forward(warp, pts)
        np.testing.assert_allclose(fwd_w, pts - np.array([3.0, -2.0]), atol=1e-4)
        inv_w = metrics.patina_inverse(warp, fwd_w)
        np.testing.assert_allclose(inv_w, pts, atol=1e-4)
        ic = metrics.inverse_consistency_um(fwd_w, inv_w, pts, um_moving=2.0)
        self.assertLess(ic, 1e-3)

    def test_canonical_distortion_identity_stretch_fold_and_ignore_mask(self):
        um = 2.0
        shape = (512, 512)  # 1024 x 1024 um -> 64 x 64 canonical 16 um nodes
        tissue = np.ones((64, 64), dtype=bool)

        # Identity: 0% fold, 0% area change, 0 shear.
        d0 = metrics.canonical_distortion(lambda q: np.zeros_like(q), shape, um, tissue)
        self.assertEqual(d0['fold_pct'], 0.0)
        self.assertAlmostEqual(d0['area_p95_pct'], 0.0, places=6)
        self.assertAlmostEqual(d0['max_shear_p95'], 0.0, places=6)
        self.assertGreater(d0['valid_nodes'], 1000)

        # Uniform 10% linear stretch in x: det J = 1.10 -> 10% area change, shear = 0.10.
        d1 = metrics.canonical_distortion(
            lambda q: np.stack([0.10 * q[..., 0], np.zeros_like(q[..., 1])], axis=-1),
            shape,
            um,
            tissue,
        )
        self.assertEqual(d1['fold_pct'], 0.0)
        self.assertAlmostEqual(d1['area_p95_pct'], 10.0, places=2)
        self.assertAlmostEqual(d1['max_shear_p95'], 0.10, places=3)

        # Grid-scale invariance: same physical field sampled at 1.0 um/px vs 4.0 um/px gives identical metrics.
        d1_fine = metrics.canonical_distortion(
            lambda q: np.stack([0.10 * q[..., 0], np.zeros_like(q[..., 1])], axis=-1),
            (1024, 1024),
            1.0,
            np.ones((128, 128), dtype=bool),
        )
        self.assertAlmostEqual(d1['area_p95_pct'], d1_fine['area_p95_pct'], places=2)
        self.assertAlmostEqual(d1['max_shear_p95'], d1_fine['max_shear_p95'], places=3)

        # Localized fold in left half (x < 256 px): ignored when ignore_mask covers left half.
        def fold_disp(q):
            ux = np.where(q[..., 0] < 200.0, -2.5 * q[..., 0], 0.0)
            return np.stack([ux, np.zeros_like(ux)], axis=-1)

        d_fold = metrics.canonical_distortion(fold_disp, shape, um, tissue)
        self.assertGreater(d_fold['fold_pct'], 10.0)
        ignore = np.zeros((64, 64), dtype=bool)
        ignore[:, :32] = True  # covers x < 256 px
        d_masked = metrics.canonical_distortion(fold_disp, shape, um, tissue, ignore_mask_1_8=ignore)
        self.assertEqual(d_masked['fold_pct'], 0.0)
        self.assertAlmostEqual(d_masked['area_p95_pct'], 0.0, places=6)

        # Regression test: ignore_mask_1_8 may be 1 pixel smaller due to floor vs cv2.resize rounding.
        d_mismatch = metrics.canonical_distortion(
            fold_disp, shape, um, np.ones((65, 65), dtype=bool), ignore_mask_1_8=ignore
        )
        self.assertEqual(d_mismatch['fold_pct'], 0.0)

    def test_clopper_pearson_one_and_two_sided(self):
        cp40 = metrics.clopper_pearson(0, 40)
        self.assertAlmostEqual(cp40['one_sided_upper'], 0.07216, places=4)
        self.assertAlmostEqual(cp40['two_sided'][0], 0.0, places=6)
        self.assertAlmostEqual(cp40['two_sided'][1], 0.08810, places=4)

        cp300 = metrics.clopper_pearson(0, 300)
        self.assertLess(cp300['one_sided_upper'], 0.01)
        self.assertGreater(cp300['two_sided'][1], 0.012)

    def test_bounded_sharpness_and_survivorship_and_risk_coverage(self):
        # True = 0.0 um does not blow up!
        s0 = metrics.bounded_sharpness(0.0, 0.0)
        self.assertAlmostEqual(s0, 0.0, places=6)
        s1 = metrics.bounded_sharpness(1.0, 0.0)
        self.assertAlmostEqual(s1, 1.0, places=6)

        rows = [
            {'id': '1', 'patient': 'p1', 'stated': 2.0, 'true': 1.0},
            {'id': '2', 'patient': 'p2', 'stated': 5.0, 'true': 4.0},
            {'id': '3', 'patient': 'p3', 'stated': 10.0, 'true': 8.0},
            {'id': '4', 'patient': 'p4', 'stated': None, 'true': None},  # crashed!
        ]
        surv = metrics.survivorship_summary(rows, 'true')
        self.assertEqual(surv['n_ok'], 3)
        self.assertAlmostEqual(surv['fail_pct'], 25.0)
        self.assertAlmostEqual(surv['cond_median'], 4.0)
        self.assertAlmostEqual(surv['imputed_median'], 6.0)  # median of [1, 4, 8, inf] = (4+8)/2 = 6

        rc = metrics.risk_coverage_curve(rows, 'stated', 'true', coverages=(0.5, 1.0))
        self.assertAlmostEqual(rc[0]['median_tre'], 2.5)
        self.assertEqual(rc[1]['p90_tre'], float('inf'))

        lo, hi = metrics.cluster_bootstrap_ci(
            rows[:3],
            lambda r: r['patient'],
            lambda sub: float(np.median([x['true'] for x in sub])),
            n_boot=200,
        )
        self.assertLessEqual(lo, 4.0)
        self.assertGreaterEqual(hi, 4.0)

    def test_status_mapping_and_record_validation(self):
        self.assertEqual(metrics.map_patina_status('verified'), 'verified')
        self.assertEqual(metrics.map_patina_status('not_verified'), 'not_verified')
        self.assertEqual(metrics.map_patina_status('failed'), 'refused')
        rec = dict(
            id='A01',
            part='A',
            kind='turned',
            slides='he-01',
            tool='patina',
            stage='non_rigid',
            status='not_verified',
            has_transform=True,
            seconds=12.5,
            peak_rss_mb=512.0,
        )
        self.assertTrue(metrics.validate_record(rec))
        bad = dict(rec, status='bogus')
        with self.assertRaises(ValueError):
            metrics.validate_record(bad)

    def test_run_isolated_captures_ok_error_oom_timeout_and_rss(self):
        import run_v2

        ok = run_v2.run_isolated([sys.executable, '-c', 'print("hello")'], timeout_s=10)
        self.assertEqual(ok['outcome'], 'ok')
        self.assertEqual(ok['stdout'].strip(), 'hello')
        self.assertGreater(ok['peak_rss_mb'], 0.0)

        err = run_v2.run_isolated([sys.executable, '-c', 'import sys; sys.exit(2)'], timeout_s=10)
        self.assertEqual(err['outcome'], 'error_internal')
        self.assertEqual(err['returncode'], 2)

        oom = run_v2.run_isolated([sys.executable, '-c', 'import os, signal; os.kill(os.getpid(), signal.SIGKILL)'], timeout_s=10)
        self.assertEqual(oom['outcome'], 'oom')

        to = run_v2.run_isolated([sys.executable, '-c', 'import time; time.sleep(5)'], timeout_s=0.3)
        self.assertEqual(to['outcome'], 'timeout')

    def test_collect_provenance_has_no_personal_fields(self):
        import run_v2

        meta = run_v2.collect_provenance()
        self.assertIn('patina_commit', meta)
        self.assertIn('os', meta)
        self.assertGreaterEqual(meta['cpu_count'], 1)
        self.assertIsInstance(meta['packages'], dict)
        for forbidden in ('hostname', 'node', 'user', 'username', 'home', 'email'):
            self.assertNotIn(forbidden, meta)

    def test_known_transform_oracle_and_report_v2_sections(self):
        import report_v2

        oracle = report_v2.evaluate_known_transform_oracle()
        self.assertEqual(oracle['n_points'], 300)
        self.assertLess(oracle['max_tre_um'], 1e-3)
        self.assertLess(oracle['inverse_consistency_um'], 1e-3)
        self.assertAlmostEqual(oracle['stretch_area_p95_pct'], 10.0, places=2)
        self.assertEqual(oracle['stretch_fold_pct'], 0.0)

        def mk(pid, part, kind, tool, stage, status, has_tf, stated, true_m, true_p90, fold=0.0, warp_kept=None, reg_s=None):
            if warp_kept is None:
                warp_kept = stage == 'non_rigid' and has_tf
            return dict(
                id=pid,
                part=part,
                kind=kind,
                slides='he-01',
                tool=tool,
                stage=stage,
                status=status,
                has_transform=has_tf,
                transform_kind='warp' if warp_kept else ('affine' if has_tf else None),
                warp_kept=warp_kept if stage == 'non_rigid' else None,
                stated_um=stated,
                stated_p90_um=None,
                true_um=true_m,
                true_p90_um=true_p90,
                true_max_um=true_p90,
                inverse_consistency_um=0.05 if has_tf else None,
                fold_pct=fold if has_tf else None,
                area_p95_pct=1.2 if has_tf else None,
                max_shear_p95=0.05 if has_tf else None,
                valid_grid_nodes=100,
                reg_seconds=reg_s,
                seconds=10.0,
                peak_rss_mb=500.0,
                error_msg=None,
            )

        runs = {
            'Patina similarity': [
                mk('A01', 'A', 'turned', 'patina', 'similarity', 'verified', True, 2.0, 0.01, 0.02),
                mk('A05', 'A', 'torn', 'patina', 'similarity', 'verified', True, 5.0, 2.0, 90.0),
                mk('B01', 'B', 'two people', 'patina', 'similarity', 'refused', False, None, None, None),
            ],
            'Patina non-rigid': [
                mk('A01', 'A', 'turned', 'patina', 'non_rigid', 'verified', True, 2.0, 0.01, 0.02, 0.0, warp_kept=False, reg_s=8.0),
                mk('A05', 'A', 'torn', 'patina', 'non_rigid', 'not_verified', True, None, 0.33, 74.5, 0.01, warp_kept=True, reg_s=9.0),
                mk('B01', 'B', 'two people', 'patina', 'non_rigid', 'refused', False, None, None, None, warp_kept=False, reg_s=3.0),
            ],
            'VALIS default non-rigid': [
                mk('A01', 'A', 'turned', 'valis-default', 'non_rigid', 'not_verified', True, 5.0, 1.1, 2.0, 0.0, warp_kept=True, reg_s=20.0),
                mk('A05', 'A', 'torn', 'valis-default', 'non_rigid', 'not_verified', True, 4.0, 0.9, 1.8, 0.02, warp_kept=True, reg_s=22.0),
                mk('B01', 'B', 'two people', 'valis-default', 'non_rigid', 'not_verified', True, 400.0, None, None, 1.5, warp_kept=True, reg_s=25.0),
            ],
        }
        ident = [dict(id='A01', slides='he-01', true_um=500.0, true_p90_um=800.0)]
        meta = dict(
            patina_commit='abc1234',
            os='Linux 6.8 (x86_64)',
            cpu_model='Test CPU',
            cpu_count=4,
            ram_gib=15.6,
            swap_gib=8.0,
            python='3.12.3',
            packages={'valis-wsi': '1.2.0', 'numpy': '2.0.0'},
            rust_vs_python_crosscheck=[
                dict(id='A05', method='non_rigid', rust_median_um=0.33, python_median_um=0.33, median_diff_um=0.0, rust_p90_um=74.5, python_p90_um=74.5, p90_diff_um=0.0),
            ],
        )
        repeat_rows = [
            dict(id='A05', part='A', kind='torn', tool='patina', stage='non_rigid', repeat=1, status='not_verified', true_um=0.33, true_p90_um=74.5, stated_um=None, fold_pct=0.01, reg_seconds=9.0, wall_seconds=10.0, peak_rss_mb=500.0),
            dict(id='A05', part='A', kind='torn', tool='valis-default', stage='non_rigid', repeat=1, status='not_verified', true_um=0.9, true_p90_um=1.8, stated_um=4.0, fold_pct=0.02, reg_seconds=22.0, wall_seconds=60.0, peak_rss_mb=1200.0),
        ]
        md = report_v2.build_report(runs, ident, oracle, {'he-01': 'CASE1'}, meta=meta, repeat_rows=repeat_rows)
        self.assertIn('## Run provenance', md)
        self.assertIn('## 1. Sanity & scorer checks', md)
        self.assertIn('Known-transform offline oracle', md)
        self.assertIn('Live Rust (`examples/register`) vs. Python offline scorer', md)
        self.assertIn('## 2. Part A: accuracy & biological usability tiers', md)
        self.assertIn('### Plain copies vs. deformed / changed pairs', md)
        self.assertIn('### Torn slides (median and p90 tail errors)', md)
        self.assertIn('## 3. Part A: honest error calibration & selective prediction', md)
        self.assertIn('0/1 kept warps', md)
        self.assertIn('### How often `verified` was wrong', md)
        self.assertIn('## 4. Part A: canonical 16 µm physical-grid tissue distortion', md)
        self.assertIn('## 5. Part B: refusal safety', md)
        self.assertIn('15.6 GiB RAM + 8.0 GiB swap', md)
        self.assertIn('## 6. Compute, memory & repeatability', md)
        self.assertIn('Max single-process RSS med / max (MB)', md)
        self.assertIn('### Repeatability & registration-only timing', md)
        self.assertNotIn('register_micro', md)

    def test_base_record_attaches_per_run_provenance_and_handover_bundle(self):
        import handover_v2
        import run_v2

        rec = run_v2._base_record(
            dict(id='A01', part='A', kind='turned', slides=['he-01']),
            tool='patina',
            stage='non_rigid',
        )
        self.assertIn('patina_commit', rec)
        self.assertIn('run_date', rec)
        self.assertIn('machine', rec)
        self.assertIn('tools', rec)

        self.assertEqual(handover_v2.map_handover_status('verified'), 'verified')
        self.assertEqual(handover_v2.map_handover_status('not_verified'), 'not_verified')
        self.assertEqual(handover_v2.map_handover_status('refused'), 'refused')
        self.assertEqual(handover_v2.map_handover_status('oom'), 'crashed')
        self.assertEqual(handover_v2.map_handover_status('error_internal'), 'crashed')

        runs = {
            'Patina similarity': [
                dict(id='A01', part='A', kind='turned', slides='he-01', tool='patina', stage='similarity', status='verified', has_transform=True, stated_um=2.0, true_um=0.01, true_p90_um=0.02, seconds=10.0, peak_rss_mb=500.0),
                dict(id='A05', part='A', kind='torn', slides='he-02', tool='patina', stage='similarity', status='verified', has_transform=True, stated_um=5.0, true_um=30.0, true_p90_um=90.0, seconds=12.0, peak_rss_mb=510.0),
                dict(id='B01', part='B', kind='same organ, two people', slides='he-01 he-02', tool='patina', stage='similarity', status='refused', has_transform=False, stated_um=None, true_um=None, true_p90_um=None, seconds=5.0, peak_rss_mb=400.0),
            ],
            'Patina non-rigid': [
                dict(id='A01', part='A', kind='turned', slides='he-01', tool='patina', stage='non_rigid', status='verified', has_transform=True, warp_kept=False, stated_um=2.0, true_um=0.01, true_p90_um=0.02, fold_pct=0.0, seconds=11.0, peak_rss_mb=520.0),
                dict(id='A05', part='A', kind='torn', slides='he-02', tool='patina', stage='non_rigid', status='not_verified', has_transform=True, warp_kept=True, stated_um=None, true_um=0.4, true_p90_um=74.5, fold_pct=0.0, seconds=20.0, peak_rss_mb=600.0),
                dict(id='B01', part='B', kind='same organ, two people', slides='he-01 he-02', tool='patina', stage='non_rigid', status='refused', has_transform=False, warp_kept=False, stated_um=None, true_um=None, true_p90_um=None, fold_pct=None, seconds=6.0, peak_rss_mb=410.0),
            ],
            'VALIS default non-rigid': [
                dict(id='A01', part='A', kind='turned', slides='he-01', tool='valis-default', stage='non_rigid', status='not_verified', has_transform=True, warp_kept=True, stated_um=5.0, true_um=1.1, true_p90_um=2.0, fold_pct=0.0, seconds=60.0, peak_rss_mb=1500.0),
                dict(id='A05', part='A', kind='torn', slides='he-02', tool='valis-default', stage='non_rigid', status='not_verified', has_transform=True, warp_kept=True, stated_um=20.0, true_um=1.8, true_p90_um=4.7, fold_pct=0.0, seconds=70.0, peak_rss_mb=1600.0),
                dict(id='B01', part='B', kind='same organ, two people', slides='he-01 he-02', tool='valis-default', stage='non_rigid', status='oom', has_transform=False, warp_kept=False, stated_um=None, true_um=None, true_p90_um=None, fold_pct=None, seconds=90.0, peak_rss_mb=15000.0),
            ],
        }
        pairs_meta = [
            dict(id='A01', part='A', kind='turned', slides=['he-01']),
            dict(id='A05', part='A', kind='torn', slides=['he-02']),
            dict(id='B01', part='B', kind='same organ, two people', slides=['he-01', 'he-02']),
        ]
        settings_rows, pairs_rows = handover_v2.build_handover_tables(
            runs, pairs_meta, {'he-01': 'CASE1', 'he-02': 'CASE2'}, pairs_dir='/nonexistent'
        )
        # Real rows: ANHIR colon is measured (84 pairs, 20 tissue sets); ACROBAT is operational-only (100 patients, CC BY 4.0)
        self.assertEqual(settings_rows[0]['setting_id'], 'real-anhir-colon')
        self.assertIn('CC BY-NC-SA', settings_rows[0]['licence'])
        self.assertEqual(settings_rows[0]['n_pairs'], 84)
        acrobat_row = next(s for s in settings_rows if s['setting_id'] == 'real-acrobat-breast')
        self.assertIn('CC BY 4.0', acrobat_row['licence'])
        self.assertEqual(acrobat_row['n_pairs'], 100)
        self.assertTrue(any(s['setting_id'] == 'real-hyreco-consecutive' and s['n_pairs'] == 0 for s in settings_rows))
        # Per-pair organ, cancer, label_source, and stains are populated from sources.json
        a01_pat = next(r for r in pairs_rows if r['pair_id'] == 'A01' and r['tool'] == 'patina')
        self.assertEqual(a01_pat['organ'], 'colon')
        self.assertEqual(a01_pat['cancer'], 'normal')
        self.assertEqual(a01_pat['stain_fixed'], 'H&E')
        self.assertEqual(a01_pat['stain_moving'], 'H&E')
        self.assertIn('dataset table', a01_pat['label_source'])
        org_mx, can_mx, src_mx = handover_v2.pair_organ_cancer_source(['mx-01'], handover_v2.load_source_map())
        self.assertEqual(org_mx, 'colon')
        self.assertEqual(can_mx, '')
        self.assertIn('htan_hms', src_mx)
        org_ca, can_ca, _ = handover_v2.pair_organ_cancer_source(['he-26'], handover_v2.load_source_map())
        self.assertEqual(org_ca, 'lung')
        self.assertEqual(can_ca, 'lung adenocarcinoma')
        # Rigid verified beyond 25 um is flagged on A05
        a05_pat = next(r for r in pairs_rows if r['pair_id'] == 'A05' and r['tool'] == 'patina')
        self.assertEqual(a05_pat['rigid_verified_beyond_usable'], 'true')
        self.assertEqual(a05_pat['verified_beyond_usable'], 'false')
        # OOM maps to crashed with failure_reason
        b01_val = next(r for r in pairs_rows if r['pair_id'] == 'B01' and r['tool'] == 'valis-default')
        self.assertEqual(b01_val['status'], 'crashed')
        self.assertIn('oom', b01_val['failure_reason'])
        # Figure SVG renders cleanly with ANHIR colon first, ACROBAT operational-only, median-to-p90 tails, and rigid note
        svg = handover_v2.render_figure_svg(settings_rows, pairs_rows)
        self.assertTrue(svg.startswith('<svg'))
        self.assertIn('Colon — colon cancer', svg)
        self.assertIn('84 pairs, 20 tissue sets (patients not stated)', svg)
        self.assertIn('9 refused, 0 crashed', svg)
        self.assertNotIn('not yet run (first measured-error set)', svg)
        self.assertIn('24 verified, 51 not verified, 25 refused · no error measured', svg)
        self.assertNotIn('75/100 aligned', svg)
        self.assertIn('25 refused, 0 crashed', svg)
        self.assertNotIn('human 67', svg)
        self.assertIn('human 1.1 µm', svg)
        self.assertIn('human 0.57 µm', svg)
        self.assertIn('Median to 90th percentile', svg)
        self.assertIn('too few so far', svg)
        self.assertIn('rigid step verified', svg)
        self.assertNotIn('0 ver. wrong', svg)
        self.assertNotIn('not_verified', svg)

    def test_acrobat_load_val_pairs_and_landmark_only_csv_export(self):
        import csv
        import json
        import tempfile
        import run_acrobat

        with tempfile.TemporaryDirectory() as tmp:
            meta_csv = os.path.join(tmp, 'df_acrobat_meta.csv')
            with open(meta_csv, 'w', newline='') as f:
                w = csv.writer(f)
                w.writerow(['anon_id', 'stain', 'filename', 'mpp_lvl_0', 'vendor', 'model', 'set'])
                w.writerow(['1', 'HE', '1_HE_val.tif', '0.91', 'hamamatsu', 'C12000-22', 'val'])
                w.writerow(['1', 'ER', '1_ER_val.tif', '0.92', 'hamamatsu', 'C12000-22', 'val'])
                w.writerow(['0', 'HE', '0_HE_val.tif', '0.90', 'hamamatsu', 'C13220', 'val'])
                w.writerow(['0', 'KI67', '0_KI67_val.tif', '0.92', 'hamamatsu', 'C13220', 'val'])
                w.writerow(['5', 'HE', '5_HE_train.tif', '0.91', 'hamamatsu', 'C13220', 'train'])

            pairs = run_acrobat.load_val_pairs(tmp)
            self.assertEqual([p['id'] for p in pairs], ['ACROBAT-000', 'ACROBAT-001'])
            self.assertEqual(pairs[0]['stain_moving'], 'KI67')
            self.assertEqual(pairs[0]['organ'], 'breast')
            self.assertEqual(pairs[0]['cancer'], 'primary breast cancer')
            self.assertAlmostEqual(pairs[0]['mpp_he'], 0.90)
            self.assertAlmostEqual(pairs[0]['mpp_ihc'], 0.92)

            # Save a Patina affine transform for case 0 (shift +10 px in x, -5 px in y); leave case 1 missing (refused).
            tf_dir = os.path.join(tmp, 'transforms', 'acrobat-patina-non_rigid')
            os.makedirs(tf_dir)
            with open(os.path.join(tf_dir, 'ACROBAT-000.json'), 'w') as f:
                json.dump({'kind': 'affine', 'matrix': [1.0, 0.0, 10.0, 0.0, 1.0, -5.0]}, f)

            pts_csv = os.path.join(tmp, 'points.csv')
            with open(pts_csv, 'w', newline='') as f:
                w = csv.writer(f)
                w.writerow(['point_id', 'anon_id', 'ihc_x', 'ihc_y', 'mpp_ihc_10X', 'mpp_he_10X'])
                # Case 0: ihc_x=92.0 um / 0.92 = 100 px -> +10 = 110 px * 0.90 = 99.0 um
                #         ihc_y=184.0 um / 0.92 = 200 px -> -5 = 195 px * 0.90 = 175.5 um
                w.writerow(['p0', '0', '92.0', '184.0', '0.92', '0.90'])
                # Case 1: missing transform -> falls back to (ihc_x, ihc_y)
                w.writerow(['p1', '1', '500.0', '600.0', '0.92', '0.91'])

            out_csv = os.path.join(tmp, 'pred.csv')
            summary = run_acrobat.export_landmark_csv(
                'patina-non_rigid', pts_csv, out_csv, transforms_root=os.path.join(tmp, 'transforms')
            )
            self.assertEqual(summary['transformed_cases'], 1)
            self.assertEqual(summary['fallback_cases'], 1)

            with open(out_csv, newline='') as f:
                rows = list(csv.reader(f))
            # Strictly landmark positions only
            self.assertEqual(rows[0], ['point_id', 'he_x', 'he_y'])
            self.assertEqual(len(rows), 3)
            self.assertEqual(rows[1][0], 'p0')
            self.assertAlmostEqual(float(rows[1][1]), 99.0, places=4)
            self.assertAlmostEqual(float(rows[1][2]), 175.5, places=4)
            self.assertEqual(summary['fallback_case_ids'], ['ACROBAT-001'])
            self.assertEqual(rows[2][0], 'p1')
            self.assertAlmostEqual(float(rows[2][1]), 500.0 / 0.92 * 0.91, places=4)
            self.assertAlmostEqual(float(rows[2][2]), 600.0 / 0.92 * 0.91, places=4)

            import report_acrobat
            v = report_acrobat.validate_prediction_csv(pts_csv, out_csv)
            self.assertTrue(v['valid'])
            self.assertEqual(v['n_points'], 2)

            # Reject bad headers, duplicates, empty values, or missing point_ids
            bad_csv = os.path.join(tmp, 'bad.csv')
            with open(bad_csv, 'w', newline='') as f:
                csv.writer(f).writerows([['point_id', 'he_x', 'he_y'], ['p0', '1.0', '2.0'], ['p0', '1.0', '2.0']])
            with self.assertRaises(ValueError):
                report_acrobat.validate_prediction_csv(pts_csv, bad_csv)

            # Grand Challenge metrics.json parsing & >=15 patient rule
            gc_path = os.path.join(tmp, 'metrics.json')
            gc_raw = {'medianp90s': 72.0, 'meanp90s': 85.0, 'meanofmeans': 50.0}
            recs = []
            for i in range(20):
                gc_raw[f'p90-{i}'] = 60.0 if i < 15 else 150.0
                recs.append(dict(
                    id=f'ACROBAT-{i:03d}',
                    anon_id=i,
                    stain_moving='ER' if i < 16 else 'HER2',
                    scanner_model='C13220',
                    status='verified' if i in (0, 16) else 'not_verified',
                    warp_kept=(i == 1),
                    reg_seconds=30.0,
                    seconds=31.0,
                    peak_rss_mb=300.0,
                    fold_pct=0.0,
                    area_p95_pct=1.0,
                    max_shear_p95=0.05,
                ))
            with open(gc_path, 'w') as f:
                json.dump(gc_raw, f)
            gc = report_acrobat.parse_gc_metrics(gc_path)
            self.assertEqual(len(gc['per_case_p90']), 20)
            summary_all = report_acrobat.summarize_group(recs, gc['per_case_p90'])
            self.assertFalse(summary_all['too_few_so_far'])
            self.assertEqual(summary_all['usable_n'], 15)
            # Case 16 was verified with p90=150 > 100 um -> 1/2 verified beyond usable
            self.assertEqual(summary_all['verified_beyond_usable'], 1)
            md = report_acrobat.build_acrobat_report({'Patina non-rigid': recs}, {'Patina non-rigid': gc})
            self.assertIn('| Patina non-rigid | ER | 16 | ok |', md)
            self.assertIn('| Patina non-rigid | HER2 | 4 | too few so far |', md)

    def test_anhir_coad_inspect_scoring_and_tissue_set_aggregation(self):
        import csv
        import tempfile
        import cv2
        import tifffile
        import run_anhir_coad

        self.assertAlmostEqual(run_anhir_coad.effective_um_per_px(100), 0.468, places=6)
        self.assertAlmostEqual(run_anhir_coad.effective_um_per_px(25), 1.872, places=6)
        self.assertEqual(run_anhir_coad.extract_tissue_set_id('COAD_03/scale-25pc/S1.jpg'), 'COAD_03')
        self.assertEqual(run_anhir_coad.classify_pair_stains('H&E', 'S1'), 'H&E-to-IHC')
        self.assertEqual(run_anhir_coad.classify_pair_stains('S1', 'S2'), 'IHC-to-IHC')

        with tempfile.TemporaryDirectory() as tmp:
            # Build a tiny synthetic ANHIR COAD layout with 2 open pairs and 1 hidden pair
            img_dir = os.path.join(tmp, 'COAD_01', 'scale-25pc')
            os.makedirs(img_dir)
            img = np.full((128, 160, 3), 230, dtype=np.uint8)
            cv2.rectangle(img, (20, 20), (140, 108), (180, 120, 160), -1)
            for name in ('HE.jpg', 'S1.jpg', 'S2.jpg'):
                cv2.imwrite(os.path.join(img_dir, name), img)

            def _write_lm(path, pts):
                with open(path, 'w', newline='') as f:
                    w = csv.writer(f)
                    w.writerow(['', 'X', 'Y'])
                    for idx, (x, y) in enumerate(pts):
                        w.writerow([idx, x, y])

            _write_lm(os.path.join(img_dir, 'HE.csv'), [(30.0, 30.0), (120.0, 30.0), (120.0, 90.0), (30.0, 90.0)])
            _write_lm(os.path.join(img_dir, 'S1.csv'), [(40.0, 30.0), (130.0, 30.0), (130.0, 90.0), (40.0, 90.0)])
            _write_lm(os.path.join(img_dir, 'S2.csv'), [(45.0, 35.0), (135.0, 35.0), (135.0, 95.0), (45.0, 95.0)])

            with open(os.path.join(tmp, 'README.txt'), 'w') as f:
                f.write('ANHIR COAD consists of 20 colon tissue sets.\n')

            with open(os.path.join(tmp, 'dataset_medium.csv'), 'w', newline='') as f:
                w = csv.writer(f)
                w.writerow(['', 'Source image', 'Source landmarks', 'Target image', 'Target landmarks', 'status'])
                w.writerow([0, 'COAD_01/scale-25pc/S1.jpg', 'COAD_01/scale-25pc/S1.csv', 'COAD_01/scale-25pc/HE.jpg', 'COAD_01/scale-25pc/HE.csv', 'training'])
                w.writerow([1, 'COAD_01/scale-25pc/S2.jpg', 'COAD_01/scale-25pc/S2.csv', 'COAD_01/scale-25pc/S1.jpg', 'COAD_01/scale-25pc/S1.csv', 'training'])
                w.writerow([2, 'COAD_01/scale-25pc/S2.jpg', 'COAD_01/scale-25pc/S2.csv', 'COAD_01/scale-25pc/HE.jpg', '', 'evaluation'])
                # Non-COAD row should be ignored
                w.writerow([3, 'lung-lesion_1/scale-25pc/HE.jpg', '', 'lung-lesion_1/scale-25pc/S1.jpg', '', 'evaluation'])

            qa_png = os.path.join(tmp, 'qa.png')
            info = run_anhir_coad.inspect_coad_dataset(tmp, qa_png=qa_png)
            c1 = info['check_1_sets_and_stains']
            self.assertEqual(c1['n_open_pairs'], 2)
            self.assertEqual(c1['n_hidden_pairs_excluded'], 1)
            self.assertEqual(c1['n_open_sets'], 1)
            self.assertTrue(c1['too_few_so_far'])
            self.assertEqual(c1['stain_class_counts'], {'H&E-to-IHC': 1, 'IHC-to-IHC': 1})
            self.assertIn('H&E-to-IHC and IHC-to-IHC', c1['suggested_setting_name'])
            self.assertTrue(os.path.exists(qa_png))
            self.assertEqual(info['check_3_visual_landmark_qa']['n_landmarks'], 4)
            self.assertAlmostEqual(info['check_3_visual_landmark_qa']['um_per_px'], 1.872, places=4)

            # Lossless OME-TIFF wrapper sets exact PhysicalSizeX
            ome_out = os.path.join(tmp, 'wrapped.ome.tif')
            run_anhir_coad.prepare_ome_tiff(os.path.join(img_dir, 'HE.jpg'), ome_out, 1.872)
            with tifffile.TiffFile(ome_out) as tf:
                self.assertIn('PhysicalSizeX="1.872"', tf.ome_metadata or '')

            # Before vs after landmark scoring in um (shift by 10 px at 1.872 um/px = 18.72 um before, 0 after)
            fix_pts = run_anhir_coad.load_landmarks_csv(os.path.join(img_dir, 'HE.csv'))
            mov_pts = run_anhir_coad.load_landmarks_csv(os.path.join(img_dir, 'S1.csv'))
            scored = run_anhir_coad.score_landmarks_um(mov_pts, fix_pts, fix_pts, 1.872)
            self.assertAlmostEqual(scored['before_median_um'], 18.72, places=3)
            self.assertAlmostEqual(scored['true_um'], 0.0, places=6)

            # Tissue-set aggregation: <15 sets marks too_few_so_far; >=15 sets produces 95% set-resampled CI
            small_recs = [
                dict(tissue_set=f'COAD_{i:02d}', status='not_verified', before_median_um=200.0, before_p90_um=300.0, true_um=10.0 + i, true_p90_um=20.0 + i, fold_pct=0.0, reg_seconds=5.0, peak_rss_mb=300.0)
                for i in range(1, 10)
            ]
            agg_small = run_anhir_coad.aggregate_by_tissue_set(small_recs, n_boot=200)
            self.assertTrue(agg_small['too_few_so_far'])
            self.assertIsNone(agg_small['after_median_ci95'])

            # Bootstrap weighting test: a tissue set drawn twice must weigh twice.
            # On 3 sets [0.0, 10.0, 100.0], drawing [0, 0, 2] has median 0.0 (if set 0
            # weighs twice) vs 50.0 (if duplicate sets are collapsed by set ID).
            # So P(resample median == 0.0) = 7/27 (~26%) and 2.5th percentile MUST be 0.0.
            ci_dup = run_anhir_coad.bootstrap_set_median_ci([0.0, 10.0, 100.0], n_boot=4000, seed=7)
            self.assertEqual(ci_dup[0], 0.0)
            self.assertEqual(ci_dup[1], 100.0)

            big_recs = [
                dict(
                    tissue_set=f'COAD_{i:02d}',
                    status=('refused' if i == 16 else ('verified' if i <= 5 else 'not_verified')),
                    stain_class='IHC-to-IHC',
                    before_median_um=200.0,
                    before_p90_um=350.0,
                    true_um=(None if i == 16 else 8.0 + i * 0.5),
                    true_p90_um=(None if i == 16 else 18.0 + i * 0.5),
                    stated_um=(15.0 if i <= 5 else None),
                    fold_pct=(None if i == 16 else 0.0),
                    reg_seconds=6.0,
                    peak_rss_mb=320.0,
                )
                for i in range(1, 17)
            ]
            agg_big = run_anhir_coad.aggregate_by_tissue_set(big_recs, n_boot=200)
            self.assertFalse(agg_big['too_few_so_far'])
            self.assertEqual(agg_big['n_pairs'], 16)
            self.assertEqual(agg_big['n_aligned'], 15)
            self.assertEqual(agg_big['n_verified'], 5)
            self.assertEqual(agg_big['n_unverified'], 10)
            self.assertEqual(agg_big['n_refused'], 1)
            self.assertIsNotNone(agg_big['after_median_ci95'])
            self.assertEqual(agg_big['verified_summary']['n_pairs'], 5)
            self.assertTrue(agg_big['verified_summary']['too_few_so_far'])
            self.assertEqual(agg_big['unverified_summary']['n_pairs'], 10)
            self.assertTrue(agg_big['unverified_summary']['too_few_so_far'])

            md = run_anhir_coad.build_coad_report({'Patina non-rigid': big_recs, 'VALIS default (non-rigid)': big_recs})
            self.assertIn('VALIS\'s authors had the ANHIR images while developing VALIS', md)
            self.assertIn('20 tissue sets, patients not stated', md)
            self.assertIn('Colon cancer, nearby sections, IHC to IHC', md)
            self.assertIn('says nothing about aligning H&E to IHC', md)
            self.assertIn('Verified vs unverified error apart', md)
            self.assertIn('CC BY-NC-SA', md)


if __name__ == '__main__':
    unittest.main()
