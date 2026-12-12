#!/usr/bin/env python3
"""Download Patina's public test-slide corpus.

Reads test-corpus/corpus.toml, downloads every slide of the chosen tiers into
test-data/corpus/<id>/ (skipping files already there), checks SHA-256 where
the manifest gives one, unpacks zips, and writes test-data/corpus/index.json
for the Rust integration test and the benchmarks.

Slides with `generate` are not downloaded; scripts/make-generated-samples.py
builds them. This script still lists them in the index so the test reports a
missing generator instead of silently skipping the row.

Standard library only (Python 3.11+ for tomllib).

    python3 scripts/fetch-corpus.py                 # core tier
    python3 scripts/fetch-corpus.py --tier extended # core and extended
    python3 scripts/fetch-corpus.py --index-only    # rewrite index.json only

Exits non-zero when a core-tier download fails, so CI notices a broken URL.
"""

from __future__ import annotations

import argparse
import glob
import hashlib
import json
import os
import shutil
import sys
import time
import tomllib
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "test-corpus" / "corpus.toml"
DEFAULT_OUT = ROOT / "test-data" / "corpus"
TIERS = {"core": ["core"], "extended": ["core", "extended"]}


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def download(url: str, dest: Path) -> None:
    tmp = dest.with_name(dest.name + ".part")
    last: Exception | None = None
    for attempt in range(4):
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "patina-test-corpus"})
            with urllib.request.urlopen(req, timeout=120) as r, tmp.open("wb") as f:
                shutil.copyfileobj(r, f, 1 << 20)
            tmp.replace(dest)
            return
        except Exception as e:  # noqa: BLE001 - report and retry any failure
            last = e
            print(f"  attempt {attempt + 1} failed: {e}", file=sys.stderr)
            time.sleep(2**attempt)
    tmp.unlink(missing_ok=True)
    raise RuntimeError(f"download failed: {last}")


def safe_extract(zip_path: Path, dest: Path) -> None:
    """Unpack a zip, refusing entries that would land outside `dest`."""
    dest_resolved = dest.resolve()
    with zipfile.ZipFile(zip_path) as z:
        for member in z.infolist():
            target = (dest / member.filename).resolve()
            if not target.is_relative_to(dest_resolved):
                raise RuntimeError(f"unsafe path in zip: {member.filename}")
        z.extractall(dest)


def resolve_file(folder: Path, pattern: str) -> Path | None:
    matches = sorted(glob.glob(str(folder / pattern), recursive=True))
    return Path(matches[0]) if matches else None


def fetch_one(slide: dict, out: Path, index_only: bool) -> dict:
    sid = slide["id"]
    folder = out / sid
    entry = {
        k: slide.get(k)
        for k in ("id", "format", "codec", "tier", "expect", "url", "generate")
    }
    entry["path"] = None
    entry["bytes"] = None
    entry["error"] = None

    if "generate" not in slide and not index_only:
        folder.mkdir(parents=True, exist_ok=True)
        url = slide["url"]
        name = url.rsplit("/", 1)[-1]
        if slide.get("archive") == "zip":
            marker = folder / ".extracted"
            if not marker.exists():
                zpath = folder / name
                print(f"[{sid}] downloading {url}")
                download(url, zpath)
                check_sha(slide, zpath)
                print(f"[{sid}] unpacking")
                safe_extract(zpath, folder)
                zpath.unlink()
                marker.touch()
        else:
            dest = folder / slide["file"]
            if not dest.exists():
                print(f"[{sid}] downloading {url}")
                download(url, dest)
                check_sha(slide, dest)

    found = resolve_file(folder, slide["file"])
    if found is None:
        entry["error"] = (
            "not generated" if "generate" in slide else "not downloaded"
        )
    else:
        entry["path"] = str(found.resolve())
        entry["bytes"] = folder_size(folder)
    return entry


def folder_size(folder: Path) -> int:
    return sum(p.stat().st_size for p in folder.rglob("*") if p.is_file())


def check_sha(slide: dict, path: Path) -> None:
    want = slide.get("sha256")
    got = sha256_of(path)
    if want and want != got:
        path.unlink()
        raise RuntimeError(f"sha256 mismatch: want {want}, got {got}")
    if not want:
        print(f"[{slide['id']}] sha256 {got} (not pinned in the manifest)")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--tier", choices=TIERS, default="core")
    ap.add_argument("--out", type=Path, default=Path(os.environ.get("PATINA_CORPUS_DIR", DEFAULT_OUT)))
    ap.add_argument("--only", nargs="*", help="slide ids to fetch")
    ap.add_argument("--index-only", action="store_true", help="only rewrite index.json")
    args = ap.parse_args()

    manifest = tomllib.loads(MANIFEST.read_text())
    tiers = TIERS[args.tier]
    slides = [s for s in manifest["slide"] if s["tier"] in tiers]
    if args.only:
        slides = [s for s in slides if s["id"] in args.only]
    args.out.mkdir(parents=True, exist_ok=True)

    entries, core_failures = [], []
    for slide in slides:
        try:
            entry = fetch_one(slide, args.out, args.index_only)
        except Exception as e:  # noqa: BLE001 - keep going, report at the end
            print(f"[{slide['id']}] ERROR {e}", file=sys.stderr)
            entry = {k: slide.get(k) for k in ("id", "format", "codec", "tier", "expect", "url", "generate")}
            entry.update(path=None, bytes=None, error=str(e))
            if slide["tier"] == "core":
                core_failures.append(slide["id"])
        entries.append(entry)

    index = args.out / "index.json"
    index.write_text(json.dumps({"tier": args.tier, "slides": entries}, indent=2) + "\n")
    total = sum(e["bytes"] or 0 for e in entries)
    print(f"wrote {index}: {len(entries)} slides, {total / 1e6:.0f} MB on disk")
    if core_failures:
        print(f"core downloads failed: {', '.join(core_failures)}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
