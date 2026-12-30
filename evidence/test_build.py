"""python3 -m unittest evidence/test_build.py"""
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import build

SETTINGS = {"slides": {"breast": "Breast cancer", "lung": "Lung cancer"}, "scans": {"adults": "Adults"}}
CATALOGUE = {"models": [{"name": "m", "card": {
    "licence": "MIT", "training_data": "Slides", "citation": "A 2020.", "source": "https://a.org"}}]}
RECORD = """
name = "A method"
task = "Nuclei"
groups = ["cells-he"]
origin = "port"
model = "m"
manual = "docs/analysis.md#models"
[intended]
text = "Nuclei"
"""
TEST = """
[[test]]
set = "PUMA"
setting = "breast"
answer = "people"
short = "89% found"
score = "89% found"
fresh = "yes"
why = "New"
date = "2026-12"
source = "docs/analysis.md#how-many-nuclei-stardist-finds-on-he"
"""


def load(text):
    with tempfile.TemporaryDirectory() as d:
        (Path(d) / "a.toml").write_text(text)
        return build.load(Path(d), CATALOGUE, SETTINGS)


class Records(unittest.TestCase):
    def refuses(self, text, reason):
        with self.assertRaisesRegex(build.Bad, reason):
            load(text)

    def test_a_gap_stays_visible(self):
        page = build.page(load(RECORD + TEST), SETTINGS)
        self.assertIn("**Tested, fresh:** 89% found", page)
        self.assertIn("has a test of its own on:** lung cancer", page)

    def test_the_catalogue_gives_the_licence(self):
        self.assertEqual(load(RECORD)[0]["licence"], "MIT")
        self.refuses(RECORD.replace('model = "m"', 'model = "m"\nlicence = "GPL"'), "comes from the catalogue")

    def test_a_number_its_source_does_not_have(self):
        self.refuses(RECORD + TEST.replace('score = "89%', 'score = "93.7%'), "93.7 is not in")

    def test_part_of_a_number_does_not_count(self):
        # The page has 66,654.
        self.refuses(RECORD + TEST.replace('score = "89%', 'score = "66,65'), "66,65 is not in")

    def test_a_section_that_is_gone(self):
        self.refuses(RECORD + TEST.replace("#how-many", "#so-many"), "no section")

    def test_a_field_or_word_it_does_not_know(self):
        self.refuses(RECORD + TEST + 'grade = "A"\n', "unknown .*grade")
        self.refuses(RECORD + TEST.replace('"breast"', '"chest"'), "not one of")

    def test_the_word_follows_from_the_facts(self):
        def word(**change):
            return build.word({"answer": "people", "fresh": "yes"} | change)
        self.assertEqual(word(), "Tested, fresh")
        self.assertEqual(word(fresh="no"), "Tested, seen before")
        self.assertEqual(word(fresh="unknown"), "Tested, seen before")
        self.assertEqual(word(few=True), "Tried")
        self.assertEqual(word(answer="made"), "Tried")
        self.assertEqual(word(answer="original"), "Matches original")

    def test_every_model_people_can_run_has_a_record(self):
        models = json.loads((build.ROOT / "crates/patina-analysis/src/catalogue.json").read_text())["models"]
        text = "".join(f.read_text() for f in (build.ROOT / "evidence/methods").glob("*.toml"))
        shared = {"uni2-h", "conch-v1.5"}  # in embeddings.toml
        missing = [m["name"] for m in models if m["name"] not in shared and f'model = "{m["name"]}"' not in text]
        self.assertEqual(missing, [])


if __name__ == "__main__":
    unittest.main()
