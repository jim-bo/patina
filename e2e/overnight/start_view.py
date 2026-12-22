#!/usr/bin/env python3
"""Check the starting view when a slide opens in the desktop app.

    python3 e2e/overnight/start_view.py [--port 7878] [SLIDE ...]

Drives a running `patina --automation-port` (start it with `app.sh`). For
each window size and slide it resizes the window, opens the slide, waits
for the tiles, saves a screenshot and checks what a person sees first:

- the canvas has the whole window but the rail of places, and the slide's
  details start folded in the card,
- the whole slide is on screen, fitted (it fills the canvas along its
  limiting side) and centred in the part no card covers,
- the overview map sits inside the canvas, in a corner, and is small.

It then resizes the window with the slide still untouched and checks that
the slide is fitted and centred again, and that a view the person moved is
left alone. Without slide arguments it uses the demo slide plus two corpus
slides when present. Exits non-zero when a check fails; screenshots go to
$OUT/shots/start-view-*.png (OUT defaults to test-data/overnight).
"""
import argparse
import json
import os
import socket
import sys

SIZES = [(1280, 800), (1024, 768), (1600, 1000), (900, 1100)]
DEFAULT_SLIDES = [
    "demo",
    "test-data/corpus/large-aperio-cmu1/CMU-1.svs",
    "test-data/corpus/large-hamamatsu-os2/OS-2.ndpi",
]
# Each collapsed panel leaves a rail this wide (points), plus a little slack.
RAIL = 68  # the rail of places

ap = argparse.ArgumentParser()
ap.add_argument("--port", type=int, default=7878)
ap.add_argument("slides", nargs="*")
a = ap.parse_args()
out = os.environ.get("OUT", "test-data/overnight")
os.makedirs(os.path.join(out, "shots"), exist_ok=True)

s = socket.create_connection(("127.0.0.1", a.port), timeout=300)
f = s.makefile("rwb")


def send(cmd):
    f.write((cmd + "\n").encode())
    f.flush()
    reply = json.loads(f.readline().decode())
    if not reply.get("ok", True):
        raise SystemExit(f"{cmd}: {reply}")
    return reply.get("result", reply)


failures = []


def check(cond, what):
    print(("  ok   " if cond else "  FAIL ") + what)
    if not cond:
        failures.append(what)


def check_view(st, label, w):
    """The slide is whole, fitted and centred; the overview is in a corner."""
    # The part of the canvas no card covers; "center" is the whole canvas's.
    x0, y0, x1, y1 = st["canvas"]
    cx0, cy0, cx1, cy1 = st["clear"]
    cw, ch = cx1 - cx0, cy1 - cy0
    sw, sh, zoom = st["width"], st["height"], st["zoom"]
    # The slide's rectangle on screen.
    dw, dh = sw * zoom, sh * zoom
    mx, my = (cx0 + cx1) / 2, (cy0 + cy1) / 2
    ox = (x0 + x1) / 2 + (sw / 2 - st["center"][0]) * zoom
    oy = (y0 + y1) / 2 + (sh / 2 - st["center"][1]) * zoom
    check(abs(ox - mx) <= 2 and abs(oy - my) <= 2, f"{label}: slide centred (off by {ox - mx:.0f}, {oy - my:.0f} pt)")
    check(dw <= cw + 1 and dh <= ch + 1, f"{label}: whole slide on screen ({dw:.0f}x{dh:.0f} in {cw:.0f}x{ch:.0f})")
    fill = max(dw / cw, dh / ch)
    check(fill >= 0.9, f"{label}: slide fills the canvas along its long side ({fill:.0%})")
    check(x1 - x0 >= w - RAIL - 4, f"{label}: canvas {x1 - x0:.0f} pt of a {w} pt window")
    r = st.get("overview_rect")
    if r:
        inside = r[0] >= cx0 - 1 and r[1] >= cy0 - 1 and r[2] <= cx1 + 1 and r[3] <= cy1 + 1
        check(inside, f"{label}: overview inside the canvas {r}")
        area = (r[2] - r[0]) * (r[3] - r[1]) / (cw * ch)
        check(area <= 0.12, f"{label}: overview covers {area:.0%} of the canvas")


slides = a.slides or [p for p in DEFAULT_SLIDES if p == "demo" or os.path.exists(p)]
for w, h in SIZES:
    send(f"window {w} {h}")
    send("sleep 300")
    for slide in slides:
        name = os.path.splitext(os.path.basename(slide))[0]
        label = f"{name} at {w}x{h}"
        print(label)
        send("demo" if slide == "demo" else f"open {slide}")
        send("wait")
        st = send("state")
        hidden = set(st.get("hidden_layers", []))
        check("SlidePanel" in hidden, f"{label}: the slide's details start folded")
        check_view(st, label, w)
        send(f"screenshot {out}/shots/start-view-{name}-{w}x{h}.png")

# The window changes size before the person touches the view: fit again.
print("resize after opening")
send("window 1280 800")
send("demo")
send("wait")
send("window 1000 700")
send("sleep 300")
check_view(send("state"), "demo resized to 1000x700", 1000)
# A view the person moved stays where they put it.
send("zoom-by 2")
before = send("state")
send("window 1280 800")
send("sleep 300")
after = send("state")
check(abs(before["zoom"] - after["zoom"]) < 1e-9, "a zoomed view keeps its zoom when the window changes")
# Opening a panel with the view fitted fits the slide to what is left.
send("fit")
send("layer adjust-panel on")
send("sleep 300")
st = send("state")
cw = st["clear"][2] - st["clear"][0]
fill = max(st["width"] * st["zoom"] / cw, st["height"] * st["zoom"] / (st["clear"][3] - st["clear"][1]))
check(0.9 <= fill <= 1.0, f"fitted again after a section of the card opened ({fill:.0%})")
send("layer adjust-panel off")
print(f"{len(failures)} failed" if failures else "all starting-view checks passed")
sys.exit(1 if failures else 0)
