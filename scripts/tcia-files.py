#!/usr/bin/env python3
"""List the slide files of Cancer Imaging Archive sets that come by Aspera.

    scripts/tcia-files.py COLLECTION... > files.tsv

COLLECTION is the last part of the set's page, such as `sln-breast` for
https://www.cancerimagingarchive.net/collection/sln-breast/, and `upenn-gbm:938`
means only package 938 of a set that has several. Prints package,
path, size and MD5 of every slide file, for the catalog's tables.

The archive's server lists names without sizes, so this asks Aspera for the
first bytes of each file, which tells its size, and reads the MD5 list where
a package has one. Needs IBM's `ascli` (gem install aspera-cli, then
ascli config transferd install) and a network that lets its connections out (TCP and
UDP port 33001), but no account: each page has a public link to its packages.
"""

import base64
import json
import re
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

SITE = "https://faspex.cancerimagingarchive.net/aspera/faspex"
SLIDES = (".svs", ".tif", ".tiff", ".ndpi", ".scn", ".sums")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


OPEN = urllib.request.build_opener(NoRedirect)


def ask(url, body=None, headers=None):
    req = urllib.request.Request(url, data=body, headers={"User-Agent": "patina-catalog", **(headers or {})})
    for tries_left in (2, 1, 0):
        try:
            r = OPEN.open(req, timeout=120)
            return r.headers, r.read()
        except urllib.error.HTTPError as e:
            return e.headers, e.read()
        except OSError:  # The archive is slow now and then.
            if not tries_left:
                raise


class Package:
    """A package, opened with its public link."""

    def __init__(self, link):
        self.link = link
        context = urllib.parse.unquote(link.split("context=")[1])
        self.id = json.loads(base64.b64decode(context + "=="))["package_id"]
        config = ask(f"{SITE}/config.js")[1].decode()
        client, back = (re.search(rf"{k}: '([^']+)'", config)[1] for k in ("client_id", "redirect_uri"))
        q = urllib.parse.urlencode({"response_type": "code", "state": context, "client_id": client, "redirect_uri": back})
        to = ask(f"{SITE}/auth/authorize_public_link?{q}")[0]["Location"]
        code = urllib.parse.parse_qs(urllib.parse.urlparse(to).query)["code"][0]
        form = {"grant_type": "authorization_code", "code": code, "redirect_uri": back, "client_id": client}
        token = json.loads(ask(f"{SITE}/auth/token", urllib.parse.urlencode(form).encode())[1])["access_token"]
        self.headers = {"Authorization": f"Bearer {token}", "Accept": "application/json", "Content-Type": "application/json"}

    def files(self, folder="/"):
        got, seen = [], 0
        while True:
            url = f"{SITE}/api/v5/packages/{self.id}/files/received?limit=500&offset={seen}"
            page = json.loads(ask(url, json.dumps({"path": folder}).encode(), self.headers)[1])
            for f in page["items"]:
                got += self.files(f["path"]) if f["type"] == "directory" else [f["path"]]
            seen += len(page["items"])
            if not page["items"] or seen >= page["total_count"]:
                return got

    def fetch(self, paths, to, *more):
        """Fetch `paths` into the folder `to`; the transfer's log. A file the
        archive lists but does not have is said, and does not end it."""
        with tempfile.TemporaryDirectory() as d:
            wanted = Path(d) / "wanted"
            wanted.write_text("\n".join(paths))
            args = json.dumps({"ascp_args": ["-L", d, *more]})
            run = subprocess.run(
                ["ascli", "faspex5", "packages", "receive", self.id, f"--url={self.link}", f"--sources=@lines:@file:{wanted}",
                 f"--to-folder={to}", f"--transfer-info=@json:{args}", "--progress-bar=no"],
                stdin=subprocess.DEVNULL, capture_output=True, text=True, errors="replace")
            if run.returncode:
                said = [l for l in (run.stdout + run.stderr).splitlines() if "context=" not in l]
                print("ascli: " + " / ".join(said[-3:]), file=sys.stderr)
            return "".join(p.read_text(errors="replace") for p in Path(d).glob("*.log"))


def batches(paths, most=100):
    """Groups in which no two files have the same name, as they land in one folder."""
    groups = []
    for p in paths:
        name = p.rsplit("/", 1)[1]
        g = next((g for g in groups if len(g) < most and name not in g), None)
        if g is None:
            groups.append(g := {})
        g[name] = p
    return groups


def main():
    print("collection\tpackage\tpath\tsize\tmd5")
    for name in sys.argv[1:]:
        name, _, only = name.partition(":")
        page = ask(f"https://www.cancerimagingarchive.net/collection/{name}/")[1].decode()
        links = re.findall(r"https://faspex[^\"']*context=[A-Za-z0-9=_%-]+", page)
        for link in dict.fromkeys(links):
            p = Package(link)
            if only and p.id != only:
                continue
            files = [f for f in p.files() if f.lower().endswith(SLIDES)]
            slides = [f for f in files if not f.endswith(".sums")]
            print(name, p.id, len(slides), "slides", file=sys.stderr)
            md5 = {}
            for f in files:
                if f.endswith(".sums"):
                    with tempfile.TemporaryDirectory() as d:
                        p.fetch([f], d)
                        for line in (Path(d) / Path(f).name).read_text(errors="replace").splitlines():
                            m = re.match(r"([0-9a-fA-F]{32}) [ *]?(?:\./)?(.+)$", line.strip())
                            # One list gives a whole slide the MD5 of an empty file.
                            if m and m[1].lower() != "d41d8cd98f00b204e9800998ecf8427e":
                                md5["/" + m[2].lstrip("/")] = m[1].lower()
            sizes = {}
            # Once more, one at a time, for those a failed transfer took along.
            groups = batches(slides)
            for g in groups:
                with tempfile.TemporaryDirectory() as d:
                    log = p.fetch(list(g.values()), d, "-@", "0:1023")
                for line in log.splitlines():
                    f, size = re.search(r'\bfile="(.*?)"(?=\s|$)', line), re.search(r"\bsize=(\d+)", line)
                    if "FASP Transfer Stop" in line and f and size:
                        path = g.get(re.split(r"[/\\]", f[1])[-1])
                        if path:
                            sizes[path] = int(size[1])
                if len(g) > 1:
                    groups += [{n: f} for n, f in g.items() if f not in sizes]
            for f in slides:
                print(name, p.id, f, sizes.get(f, ""), md5.get(f, ""), sep="\t")
            sys.stdout.flush()


if __name__ == "__main__":
    main()
