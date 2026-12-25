#!/usr/bin/env python3
"""Download Patina's public test-slide corpus.

Reads test-corpus/corpus.toml, downloads every slide of the chosen tiers into
test-data/corpus/<id>/ (skipping files already there), checks SHA-256 where
the manifest gives one, unpacks zips, and writes test-data/corpus/index.json
for the Rust integration test and the benchmarks.

Slides with `generate` are not downloaded; scripts/make-generated-samples.py
builds them. This script still lists them in the index so the test reports a
missing generator instead of silently skipping the row.

Standard library only. Python 3.11+ uses tomllib; older Pythons (macOS's
/usr/bin/python3 is 3.9) use a small built-in reader for this manifest.

    python3 scripts/fetch-corpus.py                 # core tier
    python3 scripts/fetch-corpus.py --tier extended # core and extended
    python3 scripts/fetch-corpus.py --tier large    # big real slides, local only
    python3 scripts/fetch-corpus.py --index-only    # rewrite index.json only

The "large" tier (several GB of full-size slides and real multiplex images)
is never run in CI. Downloads only fetch the chosen tier, but index.json
always lists every slide already on disk, so a later core run still tests
the large slides you fetched once.

When a site is down (timeouts, refused connections, 5xx), the Internet
Archive's copy is tried, for slides whose SHA-256 is in the manifest. If that
fails too it is not a failure: its slides are listed as missing with a
warning, and the exit code stays 0. A site that is down is asked only once. In CI the slides normally
come from the cache that slides.yml keeps, so this only matters for slides
not in it. Exits non-zero when a core-tier download is really broken: the
file is gone (4xx) or its SHA-256 is wrong.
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
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "test-corpus" / "corpus.toml"
DEFAULT_OUT = ROOT / "test-data" / "corpus"
TIERS = {
    "core": ["core"],
    "extended": ["core", "extended"],
    "large": ["large"],
    "all": ["core", "extended", "large"],
}


# Seconds without a connection or any data before an attempt is given up.
TIMEOUT = 30
ATTEMPTS = 3
# The file as it was saved ("id_": without the Archive's own changes), from the
# newest copy.
ARCHIVE = "https://web.archive.org/web/2id_/"
# Sites that stopped answering during this run; not tried again.
down_hosts: set[str] = set()


class SiteDown(RuntimeError):
    """The site did not answer, as opposed to answering that the file is gone."""


def load_manifest(text: str) -> dict:
    try:
        import tomllib

        return tomllib.loads(text)
    except ModuleNotFoundError:
        pass
    # Minimal reader for this file: [[slide]] tables of key = "string".
    slides: list[dict] = []
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line == "[[slide]]":
            slides.append({})
            continue
        key, _, value = line.partition("=")
        value = value.strip()
        if not (value.startswith('"') and value.count('"') >= 2):
            raise ValueError(f"unsupported manifest line: {raw}")
        slides[-1][key.strip()] = json.loads(value[: value.index('"', 1) + 1])
    return {"slide": slides}


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def download(url: str, dest: Path, quiet_missing: bool = False) -> None:
    tmp = dest.with_name(dest.name + ".part")
    host = urllib.parse.urlsplit(url).netloc
    if host in down_hosts:
        raise SiteDown(f"{host} is not answering")
    last: Exception | None = None
    for attempt in range(ATTEMPTS):
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "patina-test-corpus"})
            with urllib.request.urlopen(req, timeout=TIMEOUT) as r, tmp.open("wb") as f:
                shutil.copyfileobj(r, f, 1 << 20)
                want = r.headers.get("Content-Length")
            if want and tmp.stat().st_size != int(want):
                raise OSError(f"got {tmp.stat().st_size} of {want} bytes")
            tmp.replace(dest)
            return
        except urllib.error.HTTPError as e:
            if quiet_missing and e.code in (403, 404):
                tmp.unlink(missing_ok=True)
                raise FileNotFoundError(url) from e
            if e.code < 500 and e.code not in (408, 429):
                tmp.unlink(missing_ok=True)
                raise RuntimeError(f"download failed: {e}") from e
            last = e
            print(f"  attempt {attempt + 1} failed: {e}", file=sys.stderr, flush=True)
            time.sleep(2**attempt)
        except Exception as e:  # noqa: BLE001 - report and retry any failure
            last = e
            print(f"  attempt {attempt + 1} failed: {e}", file=sys.stderr, flush=True)
            time.sleep(2**attempt)
    tmp.unlink(missing_ok=True)
    down_hosts.add(host)
    raise SiteDown(f"{host} is not answering: {last}")


def fetch_checked(slide: dict, dest: Path) -> None:
    """Download a slide and check it, from the Internet Archive when its own
    site is down. Only a pinned SHA-256 says the copy is the same file."""
    url = slide["url"]
    print(f"[{slide['id']}] downloading {url}")
    try:
        download(url, dest)
    except SiteDown:
        if not slide.get("sha256"):
            raise
        print(f"[{slide['id']}] its site is down, trying the Internet Archive", flush=True)
        try:
            download(ARCHIVE + url, dest)
        except RuntimeError as e:
            # Not archived, or the Archive is down too: still the site's fault.
            raise SiteDown(f"{e}, and its own site is down") from e
    check_sha(slide, dest)


def safe_extract(zip_path: Path, dest: Path) -> None:
    """Unpack a zip, refusing entries that would land outside `dest`."""
    dest_resolved = dest.resolve()
    with zipfile.ZipFile(zip_path) as z:
        for member in z.infolist():
            target = (dest / member.filename).resolve()
            if not target.is_relative_to(dest_resolved):
                raise RuntimeError(f"unsafe path in zip: {member.filename}")
        z.extractall(dest)


def fetch_json(url: str) -> dict | None:
    try:
        req = urllib.request.Request(url, headers={"User-Agent": "patina-test-corpus"})
        with urllib.request.urlopen(req, timeout=60) as r:
            return json.loads(r.read())
    except urllib.error.HTTPError as e:
        if e.code in (403, 404):
            return None
        raise


def download_zarr(url: str, dest: Path) -> None:
    """Copy a Zarr v2 OME-NGFF image over plain HTTP, guided by its metadata
    (no bucket listing needed). Missing chunks are fill values and skipped."""
    import itertools

    url = url.rstrip("/")
    tmp = dest.with_name(dest.name + ".part")
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir(parents=True)
    attrs = fetch_json(f"{url}/.zattrs") or {}
    (tmp / ".zattrs").write_text(json.dumps(attrs))
    (tmp / ".zgroup").write_text(json.dumps(fetch_json(f"{url}/.zgroup") or {"zarr_format": 2}))
    paths = [d["path"] for m in attrs.get("multiscales", []) for d in m["datasets"]]
    if not paths:
        raise RuntimeError("no multiscales datasets in .zattrs")
    for p in paths:
        meta = fetch_json(f"{url}/{p}/.zarray")
        if meta is None:
            raise RuntimeError(f"missing {p}/.zarray")
        (tmp / p).mkdir(parents=True, exist_ok=True)
        (tmp / p / ".zarray").write_text(json.dumps(meta))
        sep = meta.get("dimension_separator", ".")
        grid = [range(-(-n // c)) for n, c in zip(meta["shape"], meta["chunks"])]
        count = 0
        for idx in itertools.product(*grid):
            key = sep.join(map(str, idx))
            out = tmp / p / key
            out.parent.mkdir(parents=True, exist_ok=True)
            try:
                download(f"{url}/{p}/{key}", out, quiet_missing=True)
                count += 1
            except FileNotFoundError:
                pass
        print(f"  {p}: {count} chunks")
    shutil.rmtree(dest, ignore_errors=True)
    tmp.rename(dest)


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
        if slide.get("archive") == "zarr":
            dest = folder / slide["file"]
            if not dest.exists():
                print(f"[{sid}] downloading Zarr {url}")
                download_zarr(url, dest)
        elif slide.get("archive") == "zip":
            marker = folder / ".extracted"
            if not marker.exists():
                zpath = folder / name
                fetch_checked(slide, zpath)
                print(f"[{sid}] unpacking")
                safe_extract(zpath, folder)
                zpath.unlink()
                marker.touch()
        else:
            dest = folder / slide["file"]
            if not dest.exists():
                fetch_checked(slide, dest)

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

    manifest = load_manifest(MANIFEST.read_text(encoding="utf-8"))
    tiers = TIERS[args.tier]
    wanted = {s["id"] for s in manifest["slide"] if s["tier"] in tiers}
    if args.only:
        wanted &= set(args.only)
    args.out.mkdir(parents=True, exist_ok=True)

    entries, core_failures, unreachable = [], [], []
    for slide in manifest["slide"]:
        selected = slide["id"] in wanted
        if not selected and not (args.out / slide["id"]).exists():
            continue
        try:
            entry = fetch_one(slide, args.out, args.index_only or not selected)
        except Exception as e:  # noqa: BLE001 - keep going, report at the end
            print(f"[{slide['id']}] ERROR {e}", file=sys.stderr)
            entry = {k: slide.get(k) for k in ("id", "format", "codec", "tier", "expect", "url", "generate")}
            entry.update(path=None, bytes=None, error=str(e))
            if isinstance(e, SiteDown):
                unreachable.append(slide["id"])
            elif slide["tier"] == "core":
                core_failures.append(slide["id"])
        entries.append(entry)

    index = args.out / "index.json"
    index.write_text(json.dumps({"tier": args.tier, "slides": entries}, indent=2) + "\n")
    total = sum(e["bytes"] or 0 for e in entries)
    print(f"wrote {index}: {len(entries)} slides, {total / 1e6:.0f} MB on disk")
    if unreachable:
        msg = f"slides not tested, their site is down: {', '.join(unreachable)}"
        # "::warning::" shows the line on the GitHub Actions run page.
        print(f"::warning::{msg}" if os.environ.get("GITHUB_ACTIONS") else f"warning: {msg}")
    if core_failures:
        print(f"core downloads failed: {', '.join(core_failures)}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
