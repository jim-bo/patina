"""Reads the slides by byte ranges, so that 57 GB of zips never has to be downloaded.

Each zip on Zenodo holds one whole slide as an uncompressed member, so any part
of the slide is at a fixed place in the zip. Zenodo answers about 130 requests a
minute; `wait` keeps below that for all threads of one process.
"""
import io, json, os, struct, threading, time, urllib.error, urllib.request, zlib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get("MXIF_BENCH", "/tmp/mxif-bench")
CONF = json.load(open(os.path.join(HERE, "slides.json")))
SLIDES = CONF["slides"]
BANDS = CONF["bands"]
PER_MIN = float(os.environ.get("ZENODO_PER_MIN", 110))
_lock, _next = threading.Lock(), [0.0]


def wait():
    with _lock:
        t = max(time.time(), _next[0])
        _next[0] = t + 60 / PER_MIN
    time.sleep(max(0, t - time.time()))


def url(slide):
    name = next(s for s in SLIDES if s["slide"] == slide).get("file", f"IMMU-{slide}-FIXT-01-IF1-01.zip")
    return f"https://zenodo.org/api/records/{CONF['record']}/files/{name}/content"


def ranged(u, span):
    """`span` is what follows `bytes=`. Returns the bytes and the whole file's size."""
    err = None
    for turn in range(8):
        wait()
        try:
            with urllib.request.urlopen(urllib.request.Request(u, headers={"Range": f"bytes={span}"}), timeout=30) as r:
                d = r.read()
                if r.status == 206:
                    return d, int(r.headers["Content-Range"].split("/")[1])
                err = f"status {r.status}"
        except urllib.error.HTTPError as e:
            err = e
            if e.code == 429:
                time.sleep(float(e.headers.get("Retry-After", 30)))
        except OSError as e:
            err = e
        time.sleep(1 + turn)
    raise RuntimeError(f"{u}: {err}")


def members(slide):
    """name -> (local header offset, stored size, size, method), from the zip's directory"""
    u = url(slide)
    tail, whole = ranged(u, "-65536")
    i = tail.rfind(b"PK\x05\x06")
    size, off = struct.unpack("<II", tail[i + 12 : i + 20])
    if off == 0xFFFFFFFF or size == 0xFFFFFFFF:
        j = tail.rfind(b"PK\x06\x06")
        size, off = struct.unpack("<QQ", tail[j + 40 : j + 56])
    d = tail[off - (whole - len(tail)) :] if off >= whole - len(tail) else ranged(u, f"{off}-{off + size - 1}")[0]
    out, p = {}, 0
    while d[p : p + 4] == b"PK\x01\x02":
        method, = struct.unpack("<H", d[p + 10 : p + 12])
        stored, full, n, x, c = struct.unpack("<IIHHH", d[p + 20 : p + 34])
        head, = struct.unpack("<I", d[p + 42 : p + 46])
        name, extra = d[p + 46 : p + 46 + n].decode(), d[p + 46 + n : p + 46 + n + x]
        while extra:  # the 64-bit sizes, in this order, only for the fields that overflowed
            tag, k = struct.unpack("<HH", extra[:4])
            if tag == 1:
                v = list(struct.unpack(f"<{k // 8}Q", extra[4 : 4 + k // 8 * 8]))
                full = v.pop(0) if full == 0xFFFFFFFF else full
                stored = v.pop(0) if stored == 0xFFFFFFFF else stored
                head = v.pop(0) if head == 0xFFFFFFFF else head
            extra = extra[4 + k :]
        out[name] = (head, stored, full, method)
        p += 46 + n + x + c
    return out


def start(u, head):
    h, _ = ranged(u, f"{head}-{head + 29}")
    n, x = struct.unpack("<HH", h[26:30])
    return head + 30 + n + x


def small(slide, m):
    head, stored, _, method = m
    u = url(slide)
    a = start(u, head)
    d, _ = ranged(u, f"{a}-{a + stored - 1}")
    return zlib.decompress(d, -15) if method == 8 else d


class Remote(io.RawIOBase):
    """The slide inside the zip, as a file."""

    def __init__(self, slide, m, block=2**20):
        head, _, self.size, method = m
        assert method == 0, "the slide is compressed inside the zip"
        self.url, self.pos, self.block, self.cache = url(slide), 0, block, {}
        self.base = start(self.url, head)

    def seekable(self):
        return True

    def readable(self):
        return True

    def tell(self):
        return self.pos

    def seek(self, o, whence=0):
        self.pos = o + (0, self.pos, self.size)[whence]
        return self.pos

    def span(self, a, n):
        d, _ = ranged(self.url, f"{self.base + a}-{self.base + a + n - 1}")
        assert len(d) == n
        return d

    def read(self, n=-1):
        n = self.size - self.pos if n < 0 else min(n, self.size - self.pos)
        out = b""
        while len(out) < n:
            q = self.pos + len(out)
            b = q // self.block
            if b not in self.cache:
                self.cache[b] = self.span(b * self.block, min(self.block, self.size - b * self.block))
            o = q - b * self.block
            out += self.cache[b][o : o + n - len(out)]
        self.pos += n
        return out

    def readinto(self, b):
        d = self.read(len(b))
        b[: len(d)] = d
        return len(d)
