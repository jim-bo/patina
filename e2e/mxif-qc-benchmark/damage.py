"""Draws one fault on an area of 666 x 666 px (333 µm), all eight bands.

Strengths and sizes were set by eye, before any score, and never changed to suit
a method. `debris` was added after seeing real glowing debris on these slides.
"""
import numpy as np
from scipy import ndimage as nd

KINDS = ["fold", "blur", "fibre", "debris", "specks", "dim", "lost", "one stain fails"]
ABOUT = {
    "fold": "tissue doubled over in a strip 20-60 µm wide",
    "blur": "a patch out of focus, blurred by 1.5-4 µm (one standard deviation)",
    "fibre": "a thread 3-8 µm wide, bright in every band",
    "debris": "a glowing particle out of focus above the tissue, brightest in the DAPI band",
    "specks": "small bright antibody clumps, 1-2 µm, in one marker's band",
    "dim": "a patch at 30-60% of its brightness in every band",
    "lost": "a patch with 5% of its brightness left: tissue torn away",
    "one stain fails": "a patch where one marker's band drops to 10%",
}


def blob(rng, n, r):
    y, x = np.mgrid[:n, :n] - n / 2
    w = nd.zoom(nd.gaussian_filter(rng.standard_normal((n // 8 + 1,) * 2), r / 24), 8, order=1)[:n, :n]
    w /= w.std()
    dy, dx = rng.uniform(-60, 60, 2)
    return (y - dy) ** 2 + (x - dx) ** 2 < (r * (1 + 0.2 * w)) ** 2


def strip(rng, n, half, length):
    y, x = np.mgrid[:n, :n] - n / 2
    a = rng.uniform(0, np.pi)
    u, v = x * np.cos(a) + y * np.sin(a), -x * np.sin(a) + y * np.cos(a)
    return (np.abs(v + 25 * np.sin(u / 80 + rng.uniform(0, 6))) < half) & (np.abs(u) < length)


def grain(px):
    """The camera's noise per band: the spread, pixel to pixel, in the quietest twentieth of the blocks"""
    d = (px[:, :, :, 1:].astype("f4") - px[:, :, :, :-1])[:, :, :660, :660]
    n, b = d.shape[:2]
    sd = d.reshape(n, b, 22, 30, 22, 30).std((3, 5)) / 2**0.5
    return np.quantile(sd.transpose(1, 0, 2, 3).reshape(b, -1), 0.05, axis=1)


def draw(px, kind, glass, bright, noise, rng):
    """`glass` and `bright` are the slide's level of empty glass and of bright tissue, per band.

    Noise is put back where a fault would have smoothed it away. Without it, a
    method could find the drawing instead of the fault.
    """
    a = px.astype("f4")
    g, b = np.asarray(glass, "f4")[:, None, None], np.asarray(bright, "f4")[:, None, None]
    n = a.shape[1]
    s = np.maximum(a - g, 0)
    under = np.minimum(a, g)
    band = None
    m = blob(rng, n, rng.uniform(100, 220))
    if kind == "fold":
        m = strip(rng, n, rng.uniform(20, 60), rng.uniform(160, 330))
        dy, dx = rng.integers(60, 200, 2) * rng.choice([-1, 1], 2)
        new = s + np.roll(s, (dy, dx), (1, 2)) * rng.uniform(0.7, 1.1)
    elif kind == "blur":
        w = rng.uniform(3, 8)
        new = np.stack([nd.gaussian_filter(c, w) for c in s])
    elif kind == "fibre":
        m = strip(rng, n, rng.uniform(3, 8), rng.uniform(160, 330))
        new = s + b * rng.uniform(0.3, 1.5, (len(a), 1, 1))
    elif kind == "debris":
        part = nd.gaussian_filter(blob(rng, n, rng.uniform(40, 130)).astype("f4"), rng.uniform(10, 40))
        tint = np.array([1, 0.05, 0.05, 0.6, 0.3, 0.02, 0.15, 0.4]) * rng.uniform(0.7, 1.3, 8)
        new = s + part * b * rng.uniform(0.7, 3) * tint[:, None, None]
        m = part > 0.1
        return np.clip(np.round(under + new), 0, 255).astype("u1"), m, band
    elif kind == "specks":
        band = int(rng.integers(1, 7))
        d = nd.gaussian_filter((rng.random((n, n)) < rng.uniform(0.0005, 0.002)).astype("f4"), rng.uniform(1, 2))
        new = s.copy()
        new[band] += np.minimum(d / d.max() * 2, 1) * b[band] * rng.uniform(0.7, 2)
    elif kind == "dim":
        new = s * rng.uniform(0.3, 0.6)
    elif kind == "lost":
        new = s * 0.05
    elif kind == "one stain fails":
        band = int(rng.integers(1, 7))
        new = s.copy()
        new[band] *= 0.1
    if kind in ("blur", "dim", "lost"):
        under = np.where(m, g, under)
        new = new + rng.standard_normal(new.shape) * np.asarray(noise)[:, None, None]
    elif band is not None and kind == "one stain fails":
        under[band] = np.where(m, g[band], under[band])
        new[band] += rng.standard_normal(new[band].shape) * noise[band]
    soft = nd.gaussian_filter(m.astype("f4"), 2)
    return np.clip(np.round(under + s * (1 - soft) + new * soft), 0, 255).astype("u1"), m, band
