"""Unit tests for valis_bench.py error, distortion, and report logic."""
import unittest
import numpy as np
import valis_bench as vb


class ValisBenchTests(unittest.TestCase):
    def test_tre_stats_computes_median_p90_and_max_in_microns(self):
        true_xy = np.array([[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [30.0, 0.0]])
        pred_xy = np.array([[0.0, 0.0], [11.0, 0.0], [22.0, 0.0], [40.0, 0.0]])
        s = vb.tre_stats(pred_xy, true_xy, um_fixed=2.0)
        # Pixel errors: 0, 1, 2, 10 -> microns: 0, 2, 4, 20
        self.assertAlmostEqual(s['median'], 3.0)
        self.assertAlmostEqual(s['max'], 20.0)
        self.assertGreater(s['p90'], 10.0)

    def test_distortion_zero_for_identity_and_detects_stretch_and_fold(self):
        zeros = np.zeros((10, 10))
        d0 = vb.distortion(zeros, zeros, spacing=(2.0, 2.0))
        self.assertEqual(d0['fold_pct'], 0.0)
        self.assertEqual(d0['area_p95_pct'], 0.0)

        # Uniform 20% stretch along x: dx(x) = 0.2 * x => det J = 1.2 => 20% area change, 0% folds
        yy, xx = np.mgrid[0:10, 0:10]
        d_stretch = vb.distortion(0.2 * xx * 4.0, np.zeros_like(xx), spacing=(4.0, 4.0))
        self.assertEqual(d_stretch['fold_pct'], 0.0)
        self.assertAlmostEqual(d_stretch['area_p95_pct'], 20.0, places=3)

        # Complete inversion along x: dx(x) = -2.0 * x => 1 + ddx/dx = -1 => det J = -1 <= 0 (100% folded)
        d_fold = vb.distortion(-2.0 * xx, np.zeros_like(xx), spacing=(1.0, 1.0))
        self.assertEqual(d_fold['fold_pct'], 100.0)

    def test_patina_distortion_reads_warp_json_and_zero_for_affine(self):
        self.assertEqual(vb.patina_distortion({'kind': 'affine'})['fold_pct'], 0.0)
        yy, xx = np.mgrid[0:6, 0:6]
        warp = {
            'kind': 'warp',
            'field': {
                'cols': 6,
                'rows': 6,
                'spacing': [10.0, 10.0],
                'dx': (0.1 * xx * 10.0).ravel().tolist(),
                'dy': np.zeros(36).tolist(),
            },
        }
        d = vb.patina_distortion(warp)
        self.assertEqual(d['fold_pct'], 0.0)
        self.assertAlmostEqual(d['area_p95_pct'], 10.0, places=3)

    def test_report_formats_part_a_and_part_b(self):
        valis_rows = [
            dict(
                id='A01', part='A', kind='turned', slides='S1', status='ok', error_msg=None,
                rigid_stated_um=1.5, non_rigid_stated_um=1.2, rigid_rtre=0.001, non_rigid_rtre=0.001,
                rigid_true_um=1.0, rigid_true_p90_um=2.0, non_rigid_true_um=0.8, non_rigid_true_p90_um=1.5,
                fold_pct=0.0, area_p95_pct=1.2, seconds=12.0,
            ),
            dict(
                id='B01', part='B', kind='mirrored', slides='S1', status='ok', error_msg=None,
                rigid_stated_um=200.0, non_rigid_stated_um=150.0, rigid_rtre=0.1, non_rigid_rtre=0.08,
                rigid_true_um=None, rigid_true_p90_um=None, non_rigid_true_um=None, non_rigid_true_p90_um=None,
                fold_pct=4.5, area_p95_pct=35.0, seconds=15.0,
            ),
        ]
        patina_map = {
            'A01': {
                'similarity': {'true_um': '0.0', 'status': 'verified', 'seconds': '2.0'},
                'non_rigid': {'true_um': '0.0', 'status': 'verified', 'seconds': '4.0'},
            },
            'B01': {
                'similarity': {'status': 'failed', 'seconds': '1.5'},
            },
        }
        md = vb.report(valis_rows, patina_map, version='1.2.0')
        self.assertIn('Part A: known answers', md)
        self.assertIn('Part B: must refuse', md)
        self.assertIn('1.2.0', md)
        self.assertIn('4.50', md)


if __name__ == '__main__':
    unittest.main()
