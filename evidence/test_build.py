"""python3 -m unittest evidence/test_build.py"""
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import benchmarks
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


class Benchmarks(unittest.TestCase):
    """What the Benchmarks page of the browser version reads."""

    def test_early(self):
        self.assertTrue(benchmarks.early(14, 500))
        self.assertFalse(benchmarks.early(15, 20))
        self.assertTrue(benchmarks.early(0, 50))  # the set names no patients
        self.assertFalse(benchmarks.early(0, 51))

    def test_an_organ_leads_with_the_set_that_can_be_compared(self):
        organs = [{"id": "breast", "organs": ["breast"]}, {"id": "colon", "organs": ["colon and rectum"]}, {"id": "kidney", "organs": ["kidney"]}, {"id": "ovary", "organs": ["ovary"]}]
        found = benchmarks.nuclei(build.ROOT, organs)
        self.assertEqual([found[o["id"]]["set"] for o in organs], ["Pan-Cancer-Nuclei-Seg", "Pan-Cancer-Nuclei-Seg", "OCELOT", "PanNuke"])
        self.assertEqual([k["name"] for k in found["breast"]["others"]], ["NuCLS"])  # PanNuke's few images don't count
        self.assertEqual([k["name"] for k in found["colon"]["kinds"]], ["Colon", "Rectum"])
        self.assertEqual({k["name"]: k["state"] for k in found["kidney"]["kinds"]}["Papillary"], "early")
        self.assertEqual(found["ovary"]["state"], "early")

    def test_a_sign_in_the_head_of_a_column_is_true_of_every_row(self):
        organs = [{"id": "breast", "name": "Breast", "organs": ["breast"]}, {"id": "colon", "name": "Colon and rectum", "organs": ["colon and rectum", "colon"]}]
        found, named = benchmarks.nuclei(build.ROOT, organs), benchmarks.types(build.ROOT, organs)
        table = benchmarks.by_organ(organs, found, named, build.Bad)
        self.assertEqual(table["overlap"], ["kongnet-he", "cellpose-sam"])
        self.assertEqual({g["set"]: g["confirmed"] for g in table["groups"]}, {g["set"]: [] for g in table["groups"]})
        self.assertEqual([benchmarks.overlap(x) for x in ("no", "unknown", "same patients possible", "yes, other images of the same fields")],
                         ["", "possible", "possible", "confirmed"])
        bowel = table["groups"][0]["rows"][1]
        self.assertNotIn("class", bowel)  # only the colon has a score, and it says so
        self.assertIn("class", bowel["kinds"][0])
        found["breast"]["methods"]["cellpose-sam"]["seen"] = "no"
        with self.assertRaises(build.Bad):
            benchmarks.by_organ(organs, found, named, build.Bad)

    def test_bar(self):
        for text, value in (("129 of 143. 11 more", 0.9021), ("53%", 0.53), ("0.78 (0.74 to 0.81)", 0.78), ("Not evaluated", None)):
            self.assertEqual(benchmarks.bar(text), value)

    def test_alignment(self):
        """Real pairs without a result say so, few patients are early, and mismatches are counted apart."""
        with tempfile.TemporaryDirectory() as d:
            f = Path(d) / "r"
            f.mkdir()
            head = "setting_id,name,relation,real_or_synthetic,usable_limit_um\n"
            (f / "settings.csv").write_text(head + "".join(f"{i},{i},same_section,{'real' if i.startswith('real') else 'synthetic'},25\n" for i in benchmarks.PAIRS) + "no,no,no_match,synthetic,\n")
            pairs = "setting_id,patient_id,tool,status,non_rigid_p90_um,stain_moving\n"
            pairs += "".join(f"real-acrobat-breast,p{n},patina,verified,{10 if n else 30},IHC\n" for n in range(15))
            pairs += "syn-torn,a,patina,not_verified,25,H&E\nsyn-torn,a,valis-default,verified,1,H&E\nno,a,patina,refused,,Multiplex\nno,b,patina,verified,3,Multiplex\n"
            (f / "pairs.csv").write_text(pairs)
            rows, counts = benchmarks.alignment(Path(d), "r")
            marks = [benchmarks.pairs_mark(Path(d), "r", kind) for kind in ("he", "ihc", "mx")]
        rows = {r["name"]: r for r in rows}
        real = rows["Serial sections, H&E and IHC"]
        self.assertEqual((real["text"], real["note"], "early" in real), ("14 of 15 within 25 µm", "15 patients", False))
        self.assertEqual(rows["Same section, restained"]["text"], "Not evaluated")
        self.assertEqual((rows["Tissue tear"]["text"], rows["Tissue tear"]["early"]), ("1 of 1 within 25 µm", True))
        self.assertEqual(rows["Unrelated slides"]["text"], "1 of 2 rejected")
        self.assertEqual(counts, {"confirmed": "0", "changed": "1"})
        self.assertEqual(marks, ["tried", "tested", "gap"])

    def test_a_number_without_a_source_stops_it(self):
        catalogue = json.loads((build.ROOT / "crates/patina-analysis/src/catalogue.json").read_text(encoding="utf-8"))
        settings = build.tomllib.loads((build.ROOT / "evidence/settings.toml").read_text(encoding="utf-8"))
        records = build.load(build.ROOT / "evidence/methods", catalogue, settings)
        page = (build.ROOT / "evidence/benchmarks.toml").read_text(encoding="utf-8")
        self.assertIn('text = "53%"', page)
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            for part in ("docs", "e2e", "planning", "web-shell"):
                (root / part).symlink_to(build.ROOT / part)
            (root / "evidence").mkdir()
            (root / "evidence/benchmarks.toml").write_text(page.replace('text = "53%"', 'text = "53.7%"'), encoding="utf-8")
            with self.assertRaisesRegex(build.Bad, "qc: 53.7 is in none of"):
                benchmarks.make(root, records, build)


if __name__ == "__main__":
    unittest.main()
