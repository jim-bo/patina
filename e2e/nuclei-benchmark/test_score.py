"""python -m unittest test_score.py: small cases whose answer is known by hand."""
import csv
import unittest

import numpy as np
import by_cancer
import score
from sets import HERE, from_map, from_rings


def boxes(*at, size=(100, 100)):
    """A map with squares: (left, top, width)."""
    m = np.zeros(size, int)
    for k, (x, y, w) in enumerate(at, 1):
        m[y : y + w, x : x + w] = k
    return from_map(m)


class Lists(unittest.TestCase):
    def test_no_patient_whom_a_method_learned_from(self):
        """Issue 1175: three were in the lists. tcga.csv is only for comparing Patina with the originals, without labels."""
        learned = {r["patient"] for r in csv.DictReader(open(HERE / "lists/training-patients.csv", encoding="utf-8"))}
        self.assertGreater(len(learned), 40)
        for name in ("ocelot", "nucls", "pancan"):
            with open(HERE / f"lists/{name}.csv", encoding="utf-8") as f:
                self.assertEqual({r["group"][:12] for r in csv.DictReader(f)} & learned, set(), name)


class Found(unittest.TestCase):
    def both(self, found, truth, um=1.0):
        return score.count(found, truth, "outline", um), score.count(found, truth, "centre", um)

    def test_the_same(self):
        a = boxes((10, 10, 10), (40, 40, 10))
        self.assertEqual(self.both(a, a), ((2, 2, 2), (2, 2, 2)))

    def test_labels_in_specks_are_broken(self):
        self.assertFalse(score.shattered(boxes((10, 10, 10), (40, 40, 10))))
        self.assertTrue(score.shattered(boxes((10, 10, 10), (40, 40, 1), (50, 50, 1))))
        self.assertFalse(score.shattered(boxes()))

    def test_one_missed_and_one_made_up(self):
        self.assertEqual(self.both(boxes((10, 10, 10), (70, 70, 10)), boxes((10, 10, 10), (40, 40, 10))),
                         ((1, 2, 2), (1, 2, 2)))

    def test_half_is_enough_and_less_is_not(self):
        # 10 wide, moved by 3: 70 of 130 is 0.54. By 4: 60 of 140 is 0.43.
        self.assertEqual(self.both(boxes((13, 10, 10)), boxes((10, 10, 10)))[0], (1, 1, 1))
        self.assertEqual(self.both(boxes((14, 10, 10)), boxes((10, 10, 10)))[0], (0, 1, 1))

    def test_three_micrometres(self):
        moved = boxes((14, 10, 10)), boxes((10, 10, 10))
        self.assertEqual(score.count(*moved, "centre", 1.0), (0, 1, 1))
        self.assertEqual(score.count(*moved, "centre", 0.5), (1, 1, 1))

    def test_two_in_one_count_once(self):
        # One outline over two touching nuclei.
        truth = np.zeros((50, 50), int)
        truth[10:20, 10:20], truth[10:20, 20:30] = 1, 2
        one = np.zeros((50, 50), int)
        one[10:20, 10:30] = 1
        self.assertEqual(score.count(from_map(one), from_map(truth), "outline", 1.0), (1, 1, 2))

    def test_nothing_found_or_there(self):
        self.assertEqual(self.both(boxes(), boxes((1, 1, 5))), ((0, 0, 1), (0, 0, 1)))
        self.assertEqual(self.both(boxes((1, 1, 5)), boxes()), ((0, 1, 0), (0, 1, 0)))

    def test_vague_places_do_not_count(self):
        truth = boxes((10, 10, 10))
        truth["unsure"] = np.zeros((100, 100), bool)
        truth["unsure"][:60, :60] = True
        # The first is right although it lies in a vague place, the second is let off, the third is wrong.
        self.assertEqual(score.count(boxes((10, 10, 10), (40, 40, 10), (80, 80, 10)), truth, "outline", 1.0), (1, 2, 1))

    def test_numbers_with_gaps(self):
        m = np.zeros((20, 20), int)
        m[2:6, 2:6], m[10:14, 10:14] = 7, 900
        lab = from_map(m)
        self.assertEqual(lab["labels"].max(), 2)
        np.testing.assert_allclose(lab["centres"], [[4, 4], [12, 12]])

    def test_a_ring_fills_the_same_pixels_as_a_map(self):
        ring = from_rings([[(10, 20), (20, 20), (20, 30), (10, 30)]], (50, 50))
        m = np.zeros((50, 50), int)
        m[20:30, 10:20] = 1
        same = from_map(m)
        np.testing.assert_allclose(ring["centres"], same["centres"])
        np.testing.assert_array_equal(ring["labels"], same["labels"])


    def test_a_slanted_ring_takes_the_pixels_whose_middle_is_inside(self):
        # The triangle under the line x + y = 6.2: pixel (x, y) when x + y + 1 < 6.2.
        lab = from_rings([[(0, 0), (6.2, 0), (0, 6.2)]], (10, 10))["labels"]
        y, x = np.mgrid[:10, :10]
        np.testing.assert_array_equal(lab, x + y + 1 < 6.2)


class Agreement(unittest.TestCase):
    def test_a_pair_at_the_edge_is_left_out_whole(self):
        # At 1 µm per pixel the edge is 8 pixels wide. The second pair has one centre
        # inside and one outside.
        ours = boxes((40, 40, 10), (4, 60, 8), (80, 80, 10))
        theirs = boxes((40, 40, 10), (3, 60, 8))
        self.assertEqual(score.agreement(ours, theirs, 1.0, ""), (2, 3, 2))
        self.assertEqual(score.agreement(ours, theirs, 1.0, "without"), (1, 2, 1))


class Summary(unittest.TestCase):
    def test_counts_are_added_up_before_the_score(self):
        s = score.summary([(1, 1, 1), (0, 9, 9)], ["a", "b"])
        self.assertAlmostEqual(s["f1"], 0.1)
        self.assertAlmostEqual(s["share_found"], 0.1)

    def test_the_range_draws_people_not_images(self):
        counts = [(9, 10, 10)] * 20 + [(1, 10, 10)] * 20
        people = score.summary(counts, ["a"] * 20 + ["b"] * 20)
        images = score.summary(counts, range(40))
        self.assertAlmostEqual(people["f1_low"], 0.1)
        self.assertAlmostEqual(people["f1_high"], 0.9)
        self.assertLess(images["f1_high"] - images["f1_low"], 0.4)

    def test_the_worst_tenth(self):
        self.assertAlmostEqual(score.summary([(10, 10, 10)] * 9 + [(2, 10, 10)], range(10))["worst_tenth_f1"], 0.2)


class ByCancer(unittest.TestCase):
    def test_the_table_is_up_to_date_and_scores_only_15_patients_or_more(self):
        with open(HERE / "results/by-cancer.csv", newline="") as f:
            kept = list(csv.DictReader(f))
        self.assertEqual(kept, [{k: str(v) for k, v in r.items()} for r in by_cancer.table()])
        for r in kept:
            self.assertEqual(r["scored"] == "yes", int(r["patients"] or 0) >= 15 or r["set"] == "puma", r)

    def test_a_patient_has_one_cancer_and_every_image_an_organ(self):
        where = by_cancer.places()
        self.assertTrue(all(organ for organ, _, _ in where.values()))
        self.assertEqual(where["ocelot", "209"], ("bladder", "urothelial carcinoma", "TCGA-2F-A9KP"))


if __name__ == "__main__":
    unittest.main()
