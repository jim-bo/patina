#!/usr/bin/env python3
"""Compare Patina's pixels with OpenSlide's, region by region.

For every slide (the paths given, or every slide in test-data/corpus/index.json
that OpenSlide can open), this reads the same regions of each pyramid level
through OpenSlide and through Patina (the `dump_region` example of
patina-slide) and reports how far apart the RGB values are.

JPEG and JPEG 2000 decoders may differ by a few levels per channel, so the
report gives the mean and the 99.9th percentile absolute difference and the
share of pixels more than 8 levels apart, rather than demanding equality.
A level with a large mean difference usually means a shifted region, a
different pyramid, or a colour-space problem, and is worth a look.

Levels whose size differs between the two readers by more than 2 pixels
are not compared: that is a different image extent (Leica SCN, where
OpenSlide shows the whole slide canvas and Patina the main image), and the
same coordinates would land on different tissue.

Pixels that OpenSlide reports as transparent (no tile there, as in MIRAX
gaps) are skipped.

Needs OpenSlide for Python: `pip install openslide-python openslide-bin`
(the second package bundles the OpenSlide library for Linux, macOS and
Windows), or a system OpenSlide with openslide-python.

    cargo build --release -p patina-slide --example dump_region
    python3 scripts/compare-openslide.py                 # the corpus index
    python3 scripts/compare-openslide.py SLIDE ...       # given slides
    python3 scripts/compare-openslide.py --report parity.md --regions 4

Exits non-zero if any level's mean difference is above --fail-mean (default 4).
"""

from __future__ import annotations

import argparse
import json
import os
import random
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DUMP = ROOT / "target" / "release" / "examples" / "dump_region"
INDEX = ROOT / "test-data" / "corpus" / "index.json"


def patina_info(dump: Path, slide: str) -> dict:
    out = subprocess.run(
        [str(dump), slide, "--info"], capture_output=True, text=True, check=True
    )
    return json.loads(out.stdout)


def compare_bytes(a: bytes, b: bytes, alpha: bytes | None) -> tuple[int, int, int, list[int]]:
    """Counted pixels, sum of per-channel differences, pixels over 8, histogram."""
    hist = [0] * 256
    n = total = over = 0
    for i in range(0, len(a), 3):
        if alpha is not None and alpha[i // 3] != 255:
            continue
        d0 = abs(a[i] - b[i])
        d1 = abs(a[i + 1] - b[i + 1])
        d2 = abs(a[i + 2] - b[i + 2])
        m = max(d0, d1, d2)
        hist[m] += 1
        total += d0 + d1 + d2
        if m > 8:
            over += 1
        n += 1
    return n, total, over, hist


def percentile(hist: list[int], q: float) -> int:
    n = sum(hist)
    if n == 0:
        return 0
    want = q * n
    acc = 0
    for v, c in enumerate(hist):
        acc += c
        if acc >= want:
            return v
    return 255


def compare_slide(path: str, dump: Path, regions: int, size: int, rng: random.Random) -> list[dict]:
    import openslide

    osr = openslide.OpenSlide(path)
    info = patina_info(dump, path)
    if not info.get("rgb", True):
        return [{"level": "", "downsample": None, "size": "", "note": "multichannel in Patina; OpenSlide reads it as RGB, nothing to compare"}]
    rows = []
    with tempfile.TemporaryDirectory() as tmp:
        proc = subprocess.Popen(
            [str(dump), path, "-"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        for li, lv in enumerate(info["levels"]):
            # The OpenSlide level with the same downsample (within 2%).
            ol = next(
                (
                    i
                    for i, d in enumerate(osr.level_downsamples)
                    if abs(d / lv["downsample"] - 1) < 0.02
                ),
                None,
            )
            row = {
                "level": li,
                "downsample": lv["downsample"],
                "size": f'{lv["width"]}x{lv["height"]}',
            }
            if ol is None:
                row["note"] = "no OpenSlide level with this downsample"
                rows.append(row)
                continue
            ow, oh = osr.level_dimensions[ol]
            if abs(ow - lv["width"]) > 2 or abs(oh - lv["height"]) > 2:
                # A different frame, not a different decode: OpenSlide shows
                # Leica SCN's whole slide canvas, Patina its main image.
                # Comparing the same coordinates would compare different
                # places, so report it instead.
                row["note"] = f"not compared: OpenSlide level {ol} is {ow}x{oh} (different image extent)"
                rows.append(row)
                continue
            if (ow, oh) != (lv["width"], lv["height"]):
                row["note"] = f"OpenSlide level {ol} is {ow}x{oh}"
            w, h = min(size, lv["width"]), min(size, lv["height"])
            hist = [0] * 256
            n = total = over = 0
            t_os = t_pt = 0.0
            for r in range(regions):
                x = rng.randrange(0, max(1, lv["width"] - w + 1))
                y = rng.randrange(0, max(1, lv["height"] - h + 1))
                if r == 0:
                    # Always include the middle, where the tissue usually is.
                    x, y = max(0, (lv["width"] - w) // 2), max(0, (lv["height"] - h) // 2)
                t = time.perf_counter()
                ds = osr.level_downsamples[ol]
                img = osr.read_region((int(x * ds), int(y * ds)), ol, (w, h))
                t_os += time.perf_counter() - t
                rgba = img.tobytes()
                alpha = rgba[3::4]
                rgb_os = bytes(b for i, b in enumerate(rgba) if i % 4 != 3)
                out = os.path.join(tmp, f"{li}-{r}.rgb")
                t = time.perf_counter()
                proc.stdin.write(f"{li} {x} {y} {w} {h} {out}\n")
                proc.stdin.flush()
                reply = proc.stdout.readline().strip()
                t_pt += time.perf_counter() - t
                if reply != "ok":
                    row["note"] = f"patina: {reply}"
                    break
                rgb_pt = Path(out).read_bytes()
                c = compare_bytes(rgb_os, rgb_pt, alpha)
                n += c[0]
                total += c[1]
                over += c[2]
                hist = [p + q for p, q in zip(hist, c[3])]
            row.update(
                pixels=n,
                mean=(total / (3 * n)) if n else None,
                p999=percentile(hist, 0.999),
                over8=(over / n) if n else None,
                ms_openslide=1000 * t_os / regions,
                ms_patina=1000 * t_pt / regions,
            )
            rows.append(row)
        proc.stdin.close()
        proc.wait()
    return rows


def fmt(v, spec):
    return "–" if v is None else format(v, spec)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("slides", nargs="*", help="slide paths (default: the corpus index)")
    ap.add_argument("--dump", type=Path, default=DUMP, help="path to the dump_region example")
    ap.add_argument("--regions", type=int, default=3, help="regions per level (default 3)")
    ap.add_argument("--size", type=int, default=512, help="region side in pixels (default 512)")
    ap.add_argument("--report", type=Path, help="also write the Markdown report here")
    ap.add_argument("--fail-mean", type=float, default=4.0, help="fail if a level's mean difference is above this")
    ap.add_argument("--seed", type=int, default=7)
    args = ap.parse_args()

    try:
        import openslide
    except ImportError:
        print("needs openslide-python: pip install openslide-python openslide-bin", file=sys.stderr)
        return 2
    if not args.dump.exists():
        print(f"{args.dump} not found; run: cargo build --release -p patina-slide --example dump_region", file=sys.stderr)
        return 2

    slides: list[tuple[str, str]] = []
    if args.slides:
        slides = [(Path(p).name, p) for p in args.slides]
    elif INDEX.exists():
        for e in json.loads(INDEX.read_text())["slides"]:
            if e.get("path") and openslide.OpenSlide.detect_format(e["path"]):
                slides.append((e["id"], e["path"]))
    if not slides:
        print("no slides OpenSlide can open; fetch the corpus or pass paths", file=sys.stderr)
        return 2

    lines = [
        "## Pixel comparison with OpenSlide",
        "",
        f"OpenSlide {openslide.__library_version__}; {args.regions} regions of "
        f"{args.size} px per level; differences in 8-bit levels, the larger of R, G, B "
        "for the percentile and the share over 8.",
        "",
        "| Slide | Level | Downsample | Size | Mean diff | 99.9th pct | Pixels > 8 | OpenSlide ms | Patina ms | Note |",
        "| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | --- |",
    ]
    failed = False
    rng = random.Random(args.seed)
    for sid, path in slides:
        print(f"[{sid}] {path}", file=sys.stderr)
        if not openslide.OpenSlide.detect_format(path):
            lines.append(f"| {sid} | | | | | | | | | not compared: OpenSlide can't open this format |")
            continue
        try:
            rows = compare_slide(path, args.dump, args.regions, args.size, rng)
        except Exception as e:  # report and go on to the next slide
            lines.append(f"| {sid} | | | | | | | | | error: {e} |")
            failed = True
            continue
        for r in rows:
            if r.get("mean") is not None and r["mean"] > args.fail_mean:
                failed = True
            lines.append(
                f'| {sid} | {r["level"]} | {fmt(r["downsample"], ".2f")} | {r["size"]} | '
                f'{fmt(r.get("mean"), ".2f")} | {fmt(r.get("p999"), "d")} | '
                f'{fmt(r.get("over8") and 100 * r["over8"], ".3f")}{"%" if r.get("over8") is not None else ""} | '
                f'{fmt(r.get("ms_openslide"), ".1f")} | {fmt(r.get("ms_patina"), ".1f")} | {r.get("note", "")} |'
            )
    text = "\n".join(lines) + "\n"
    print(text)
    if args.report:
        args.report.write_text(text)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
