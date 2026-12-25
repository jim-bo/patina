#!/usr/bin/env python3
"""Make what the guided demos need in a browser (guides/web).

    cargo build -p patina-app -p patina-server
    python3 guides/make-web.py [target/debug]

Writes each slide as a tile pack (docs/view-only.md), and what Register found
for the pair, prepared in advance so that nothing is worked out for a visitor.
Run it again when a demo with a `web` table changes its slides.
"""
import hashlib
import json
import os
import pathlib
import socket
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
BIN = ROOT / (sys.argv[1] if len(sys.argv) > 1 else "target/debug")
OUT = ROOT / "guides/web"
PUBLIC = "https://raw.githubusercontent.com/jim-bo/patina/main/guides/slides/"
# File, and its name in the demo. The first is the one the other is moved onto.
PAIR = [("pancreas-multiplex.ome.tif", "Multiplex"), ("pancreas-he.ome.tif", "H&E")]


def packs(work):
    for old in OUT.glob("*.pack"):
        old.unlink()
    listed = work / "list"
    listed.write_text("".join(f"{ROOT}/guides/slides/{f}\t{PUBLIC}{f}\n" for f, _ in PAIR))
    with listed.open() as stdin:
        done = subprocess.run([BIN / "patina-server", "pack-tiles", "--out", OUT, "--all", "--files"], stdin=stdin, stdout=subprocess.PIPE, text=True, check=True)
    slides = {}
    for line in done.stdout.splitlines():
        made = json.loads(line)
        name = made["uri"].removeprefix(PUBLIC)
        if "file" not in made:
            sys.exit(f"{name}: {line}")
        slides[name] = {"image": made["image"], "sha256": hashlib.sha256((ROOT / "guides/slides" / name).read_bytes()).hexdigest()}
    (OUT / "slides.json").write_text(json.dumps(slides, indent=1, sort_keys=True) + "\n")


def register(work):
    """What the Mac app's Register says of the pair."""
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    env = {**os.environ, "HOME": str(work), "PATINA_CONFIG_DIR": str(work / "config")}
    app = subprocess.Popen([BIN / "patina", "--headless", "--automation-port", str(port)], env=env)
    try:
        for _ in range(150):
            try:
                line = socket.create_connection(("127.0.0.1", port))
                break
            except OSError:
                time.sleep(0.2)
        replies = line.makefile("r")

        def run(command, **args):
            line.sendall(f"run {command} {json.dumps(args)}\n".encode())
            said = json.loads(replies.readline())
            if not said["ok"]:
                sys.exit(f"{command}: {said['error']}")
            return said["result"]

        run("project.new", name="web")
        ids = run("project.add-slides", paths=[f"{ROOT}/guides/slides/{f}" for f, _ in PAIR])["ids"]
        run("project.open-slide", slide=ids[0])
        run("compare.open", slide=ids[1], pane=1)
        run("registration.run")
        while (found := run("registration.status"))["state"] == "running":
            time.sleep(1)
        if found.get("status") != "verified":
            sys.exit(f"Register did not call the pair verified: {found}")
        run("registration.export", registration=found["registration"], path=str(work / "found.json"))
    finally:
        app.kill()
    made = json.loads((work / "found.json").read_text())
    names = dict(zip(ids, (n for _, n in PAIR)))
    made.update(id="", fixed=names[made["fixed"]], moving=names[made["moving"]])
    for key in ("revision", "created_by", "created_at", "updated_at"):
        made.pop(key, None)
    # How long it took here says nothing about the app on a Mac.
    made["details"].pop("seconds", None)
    (OUT / "alignment.json").write_text(json.dumps({"registrations": [made]}) + "\n")
    print(found["trust"])


with tempfile.TemporaryDirectory() as folder:
    OUT.mkdir(exist_ok=True)
    packs(pathlib.Path(folder))
    register(pathlib.Path(folder))
