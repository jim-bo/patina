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

    def test_report_v2_formats_all_sections(self):
        import report_v2

        def mk(pid, part, kind, tool, stage, status, has_tf, stated, true_m, true_p90, fold=0.0):
            return dict(
                id=pid,
                part=part,
                kind=kind,
                slides='he-01',
                tool=tool,
                stage=stage,
                status=status,
                has_transform=has_tf,
                transform_kind='warp' if stage == 'non_rigid' and has_tf else 'affine',
                warp_kept=(stage == 'non_rigid' and has_tf),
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
                seconds=10.0,
                peak_rss_mb=500.0,
                error_msg=None,
            )

        runs = {
            'Patina similarity': [
                mk('A01', 'A', 'turned', 'patina', 'similarity', 'verified', True, 2.0, 1.0, 2.0),
                mk('B01', 'B', 'two people', 'patina', 'similarity', 'refused', False, None, None, None),
            ],
            'Patina non-rigid': [
                mk('A01', 'A', 'turned', 'patina', 'non_rigid', 'not_verified', True, None, 0.8, 1.5, 0.01),
                mk('B01', 'B', 'two people', 'patina', 'non_rigid', 'refused', False, None, None, None),
            ],
        }
        ident = [dict(id='A01', slides='he-01', true_um=500.0, true_p90_um=800.0)]
        oracle = [dict(id='A01', slides='he-01', true_um=0.0, true_p90_um=0.0)]
        md = report_v2.build_report(runs, ident, oracle, {'he-01': 'CASE1'})
        self.assertIn('## 1. Sanity controls', md)
        self.assertIn('## 2. Part A: accuracy & biological usability tiers', md)
        self.assertIn('## 3. Part A: honest error calibration & selective prediction', md)
        self.assertIn('## 4. Part A: canonical 16 µm physical-grid tissue distortion', md)
        self.assertIn('## 5. Part B: refusal safety', md)
        self.assertIn('## 6. Compute & reliability', md)


if __name__ == '__main__':
    unittest.main()
