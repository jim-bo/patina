"""The way from a project to labelled tiles and back, on a server of its own.

    PATINA_SERVER_PROGRAM=target/debug/patina-server python training/test_patina_project.py

Needs numpy, and torch for the PyTorch part, which is left out without it.
"""

import os
import re
import socket
import subprocess
import tempfile
import time
import unittest
import uuid
from pathlib import Path

import numpy as np

from patina_project import Patina, PatinaError
from patina_tiles import program

SLIDES = Path(__file__).resolve().parent.parent / "guides" / "slides"


def outline(name, x0, y0, x1, y1):
    ring = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]
    return {
        "type": "Feature",
        "id": str(uuid.uuid4()),
        "geometry": {"type": "Polygon", "coordinates": [ring]},
        "properties": {"objectType": "annotation", "classification": {"name": name}},
    }


class ProjectToTilesAndBack(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.at = Path(self.folder.name)
        data = ["--data", str(self.at / "server")]
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]

        def admin(*args):
            env = {**os.environ, "PATINA_PASSWORD": uuid.uuid4().hex}
            made = subprocess.run([program(), *data, *args], env=env, capture_output=True, text=True)
            self.assertEqual(made.returncode, 0, made.stderr)
            return made.stdout

        admin("user", "add", "lab", "--admin")
        admin("group", "add", "Lab", "--level", "read-write")
        admin("group", "member", "Lab", "lab", "--owner")
        token = re.findall(r"^\S+$", admin("user", "token", "lab", "--days", "1"), re.M)[-1]
        listen = ["--addr", f"127.0.0.1:{port}", "--slides", str(SLIDES), "--no-web", "--no-docs"]
        server = subprocess.Popen([program(), *data, *listen], stderr=subprocess.DEVNULL)
        self.addCleanup(server.wait)
        self.addCleanup(server.kill)
        patina = Patina(f"http://127.0.0.1:{port}", token)
        for _ in range(100):
            try:
                patina.call("GET", "/projects")
                break
            except OSError:
                time.sleep(0.1)
        self.project = patina.project("Test", create=True)
        for name in ("pancreas-he.ome.tif", "artery-he.ome.tif"):
            uri = str(SLIDES / name)
            self.project._call("POST", "/slides", {"name": name.split("-")[0], "uri": uri})

    def draw(self, slide, features):
        now = self.project.outlines(slide)
        body = {"base_revision": now["revision"]}
        body["features"] = {"type": "FeatureCollection", "features": features}
        self.project._call("PUT", f"/slides/{slide.id}/annotations", body)

    def test_all_of_it(self):
        project = self.project
        slides = {s.name: s for s in project.slides()}
        pancreas = slides["pancreas"]
        how = dict(rest="Rest", tile=64, pixel_size_um=2.0, held_out=lambda s: s.name == "artery")
        classes = {"Left": ["Duct", "Islets"], "Rest": []}

        info = project.server.call("GET", pancreas.uri.split("/api/v1")[1] + "/info")
        width, height = (info["levels"][0][k] for k in ("width", "height"))
        self.draw(pancreas, [outline("Islets", 0, 0, width / 2, height)])
        one = project.training_set(self.at / "one", classes, **how)

        # Labels follow the outlines, and the table says where the tiles are.
        self.assertEqual(one.classes, ["Left", "Rest"])
        sides = {s["id"]: s["held_out"] for s in one.slides}
        self.assertEqual(sides, {"artery": True, "pancreas": False})
        # Nobody said what these files are, so they count as patient data.
        self.assertIn('"data":"identified"', Path(one.path).read_text())
        number = [s["id"] for s in one.slides].index("pancreas")
        side = one.slides[number]["side"]
        mine = one.tiles[one.tiles["slide"] == number]
        left, rest = mine[mine["label"] == 0], mine[mine["label"] == 1]
        self.assertTrue(len(left) and len(rest))
        self.assertTrue((left["x"] + 0.7 * side <= width / 2).all())
        self.assertTrue((rest["x"] >= width / 2 - 0.1 * side).all())
        self.assertTrue((one.tiles[one.tiles["held_out"]]["label"] == 1).all())

        # Pictures come through the server, in the order asked for.
        some = mine[[5, 2, 9]]
        with one.read(some) as read:
            tiles = list(read)
        self.assertEqual([(t.slide, t.tile) for t in tiles], [(number, n) for n in (5, 2, 9)])
        self.assertTrue(all(t.pixels.shape == (64, 64, 3) for t in tiles), tiles[0].error)
        try:
            import torch
        except ImportError:
            print("no PyTorch: its part is left out")
        else:
            loader = torch.utils.data.DataLoader(one.dataset(some), batch_size=3)
            [(pictures, labels)] = list(loader)
            self.assertEqual(labels.tolist(), some["label"].tolist())
            same = np.stack([t.pixels for t in tiles]).transpose(0, 3, 1, 2)
            self.assertTrue((pictures.numpy() == same).all())

        # The same outlines are the same set. Others need a folder of their own.
        self.assertEqual(project.training_set(self.at / "one", classes, **how).id, one.id)
        self.draw(pancreas, [outline("Duct", 0, 0, width / 4, height)])
        with self.assertRaisesRegex(PatinaError, "another folder"):
            project.training_set(self.at / "one", classes, **how)
        two = project.training_set(self.at / "two", classes, **how)
        self.assertLess((two.tiles["label"] == 0).sum(), len(left))
        self.assertEqual(project.read_set(self.at / "one").id, one.id)
        # Where not all of it was outlined, the rest is not known.
        how["complete"] = lambda s: s.name != "pancreas"
        part = project.training_set(self.at / "part", classes, **how)
        of_pancreas = part.tiles[part.tiles["slide"] == number]
        self.assertEqual(set(of_pancreas["label"]), {0})

        # Scores come back as tiles in colour, and take nobody's cells away.
        path = f"/slides/{pancreas.id}/detections/summary"
        scores = np.linspace(0, 1, len(mine))
        project.show_scores(pancreas, one, mine, scores, "Left score")
        there = project._call("GET", path)
        self.assertEqual(there["count"], len(mine))
        [column] = there["measurements"]
        self.assertEqual((column["name"], column["min"], column["max"]), ("Left score", 0, 1))
        project.show_scores(pancreas, one, mine, scores, "Left score")
        with self.assertRaisesRegex(PatinaError, "already"):
            project.show_scores(pancreas, one, mine, scores, "Another")
        with self.assertRaises(ValueError):
            project.show_scores(slides["artery"], one, mine, scores, "Left score")
        project.remove_scores(pancreas)
        self.assertEqual(project._call("GET", path)["count"], 0)

        project.ask(pancreas, one, mine[0], "Is this an islet?")
        [note] = project._call("GET", f"/slides/{pancreas.id}/notes")["notes"]
        self.assertEqual((note["kind"], note["text"]), ("question", "Is this an islet?"))
        project.set_value([pancreas], "Outlined completely", "no")
        values = {s.name: s.values for s in project.slides()}
        self.assertEqual(values["pancreas"]["Outlined completely"], "no")


if __name__ == "__main__":
    unittest.main()
