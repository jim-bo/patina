#!/usr/bin/env python3
"""Make the site's /guides/ page: the guided demos as recordings to watch.

  python3 deploy/cloudflare/scripts/guides.py deploy/cloudflare/public/guides [--no-video]

The words come from the demos themselves (guides/*.toml) and the videos from
the recordings in docs/img (docs/guided-demos.md, "Record one"), so a changed
demo changes the page. Needs ffmpeg, unless --no-video. Videos already in the
folder are kept when they were made from the same recording.
"""

import hashlib
import html
import re
import subprocess
import sys
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
# In the order to watch them; a demo missing here stops the build.
ORDER = [
    ("Alignment", "Two images of one piece of tissue, laid over each other", ["alignment", "alignment-refused", "alignment-bent"]),
    ("Slide QC", "Is a slide good enough to use?", ["slide-qc-good", "slide-qc-damaged", "slide-qc-sort"]),
    ("PHI review", "Finding patient details before a slide is shared", ["phi-review-clean", "phi-review-writing"]),
]
# Shown under a demo, for what its own text doesn't say.
NOTES = {"slide-qc-sort": "This workflow is still being tested, so the app offers it only as a demo for now."}
# Where in a recording its still picture is, from 0 to 1: at the result.
STILL = {"alignment-refused": 0.45, "alignment-bent": 0.93, "slide-qc-damaged": 0.45}
# How to encode; a change makes the videos again.
VIDEO = ["-vf", "fps=12,format=yuv420p", "-c:v", "libx264", "-preset", "medium", "-crf", "26", "-movflags", "+faststart", "-an"]


def text(s):
    """A demo's text as HTML: paragraphs, and **bold** for controls."""
    paragraphs = [p.strip() for p in s.strip().split("\n\n") if p.strip()]
    bold = lambda p: re.sub(r"\*\*(.+?)\*\*", r"<b>\1</b>", html.escape(p))
    return "".join(f"<p>{bold(p)}</p>" for p in paragraphs)


def step(s):
    parts = [f"<h4>{html.escape(s['title'])}</h4>"]
    parts += [text(s[k]) for k in ("say", "do") if s.get(k)]
    if s.get("see"):
        parts.append(f'<div class="see">{text(s["see"])}</div>')
    return f"<li>{''.join(parts)}</li>"


def demo(d):
    i, title = d["id"], html.escape(d["title"])
    note = f'<p class="note">{html.escape(NOTES[i])}</p>' if i in NOTES else ""
    return f"""
<article id="{i}">
  <video controls muted playsinline preload="none" width="1280" height="800" poster="{i}.jpg" aria-label="Recording: {title}"><source src="{i}.mp4" type="video/mp4">Your browser can't play this video. <a href="{i}.mp4">Download it</a>.</video>
  <h3>{title}</h3>
  <p>{html.escape(d["about"])}</p>{note}
  <details><summary>Read the steps</summary><ol>{"".join(step(s) for s in d["steps"])}</ol></details>
  <p class="credit">{html.escape(d["credit"])}</p>
</article>"""


def page(demos):
    front = (ROOT / "deploy/cloudflare/public/privacy/index.html").read_text()
    logo = re.search(r'<svg viewBox="0 0 102\.43 28".*?</svg>', front, re.S).group(0)
    template = (Path(__file__).parent / "guides.html").read_text()
    slug = lambda area: area.lower().replace(" ", "-") + "-demos"
    sections = "".join(
        f'<section id="{slug(area)}"><h2>{area}</h2><p class="sub">{line}</p><div class="demos">{"".join(demo(demos[i]) for i in ids)}</div></section>'
        for area, line, ids in ORDER
    )
    jump = "".join(f'<a href="#{slug(area)}">{area}</a>' for area, _, _ in ORDER)
    return template.replace("{{logo}}", logo).replace("{{jump}}", jump).replace("{{sections}}", sections)


def video(i, out):
    gif = ROOT / f"docs/img/guide-{i}.gif"
    made_from = hashlib.sha256(gif.read_bytes() + repr((VIDEO, STILL.get(i))).encode()).hexdigest()
    mp4, jpg, mark = out / f"{i}.mp4", out / f"{i}.jpg", out / f".{i}.sha256"
    if mp4.exists() and jpg.exists() and mark.exists() and mark.read_text() == made_from:
        return
    run = lambda *a: subprocess.run(["ffmpeg", "-v", "error", "-y", *a], check=True)
    run("-i", str(gif), *VIDEO, str(mp4))
    seconds = float(subprocess.check_output(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(mp4)]))
    run("-ss", f"{seconds * STILL.get(i, 0.7):.1f}", "-i", str(mp4), "-frames:v", "1", "-q:v", "4", str(jpg))
    mark.write_text(made_from)


def main():
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    demos = {d["id"]: d for d in (tomllib.loads(f.read_text()) for f in sorted((ROOT / "guides").glob("*.toml")))}
    listed = {i for _, _, ids in ORDER for i in ids}
    if listed != demos.keys():
        sys.exit(f"ORDER in guides.py and guides/*.toml differ: {sorted(listed ^ demos.keys())}")
    for i in listed:
        if not (ROOT / f"docs/img/guide-{i}.gif").exists():
            sys.exit(f"docs/img/guide-{i}.gif is missing: record the demo (docs/guided-demos.md)")
    if "--no-video" not in sys.argv:
        with ThreadPoolExecutor(2) as pool:
            list(pool.map(lambda i: video(i, out), listed))
    (out / "index.html").write_text(page(demos))


if __name__ == "__main__":
    main()
