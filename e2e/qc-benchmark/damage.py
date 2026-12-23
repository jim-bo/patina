"""Damage of a known kind, size and place, added to a good slide at about 2 µm a pixel.

Every function changes `a` (H, W, 3, uint8) in place and returns the mask of what it damaged.
Light adds up as optical density, so a fold is the tissue's density counted twice and marker is a
density laid over whatever is below.
"""
import numpy as np
from scipy import ndimage as nd

# How much light each marker lets through (the PHI pilot's, read off real marks).
INK = dict(black=(.14, .14, .17), blue=(.06, .32, .80), green=(.05, .48, .40), red=(.88, .10, .14))


def tissue(a, k=8):
    """A coarse tissue mask, one cell per k pixels, only for choosing where damage goes."""
    s = nd.uniform_filter(a[::k, ::k].astype(np.float32), (3, 3, 1))
    t = (s.max(2) - s.min(2) > 24) & (s.mean(2) > 40) & (s.mean(2) < 225)
    return nd.binary_opening(nd.binary_closing(t, iterations=2), iterations=2)


def od(x):
    return -np.log((x.astype(np.float32) + 1) / 246)


def light(d):
    return np.clip(np.exp(-d) * 246 - 1, 0, 255)


def smooth_noise(g, shape, cell):
    c = g.normal(size=(int(shape[0] / cell) + 4, int(shape[1] / cell) + 4))
    z = nd.zoom(c, (shape[0] / (c.shape[0] - 3), shape[1] / (c.shape[1] - 3)), order=1)
    return z[: shape[0], : shape[1]]


def spot(t, g, r, k=8):
    """The centre of a disc of `r` pixels lying mostly on tissue."""
    n = max(1, int(r / k))
    # uniform_filter's share of tissue in the square the disc fills
    share = nd.uniform_filter(t.astype(np.float32), 2 * n + 1, mode="constant")
    ok = np.argwhere(share >= min(.8, share.max() * .97))
    y, x = ok[g.integers(len(ok))]
    return int(y * k), int(x * k)


def disc(r):
    n = int(np.ceil(r))
    y, x = np.mgrid[-n:n + 1, -n:n + 1]
    d = np.clip(r + .5 - np.hypot(x, y), 0, 1).astype(np.float32)
    return d / d.sum()


def blur(a, um, g, share, radius_um, **_):
    """Out of focus: a defocused lens spreads each point over a disc of `radius_um`. The patch is
    a blob covering about `share` of the tissue."""
    import cv2
    t = tissue(a)
    want = share * t.sum() * 64
    r = np.sqrt(want / np.pi)
    y, x = spot(t, g, min(r, min(a.shape[:2]) / 3))
    for _ in range(6):  # grow until it covers the share asked for
        n = int(r * 1.5)
        y0, y1, x0, x1 = max(0, y - n), min(a.shape[0], y + n), max(0, x - n), min(a.shape[1], x + n)
        yy, xx = np.mgrid[y0:y1:8, x0:x1:8]
        edge = 1 + .16 * smooth_noise(np.random.default_rng(7), yy.shape, 40)
        m = np.hypot(yy - y, xx - x) < r * edge
        tt = t[y0 // 8:y0 // 8 + m.shape[0], x0 // 8:x0 // 8 + m.shape[1]]
        h, w = min(m.shape[0], tt.shape[0]), min(m.shape[1], tt.shape[1])
        got = (m[:h, :w] & tt[:h, :w]).sum() * 64
        if got >= want * .9:
            break
        r *= 1.2
    m = cv2.resize(m.astype(np.float32), (x1 - x0, y1 - y0), interpolation=cv2.INTER_LINEAR)
    soft = cv2.GaussianBlur(m, (0, 0), 25)[..., None]
    p = a[y0:y1, x0:x1]
    q = cv2.filter2D(p, -1, disc(radius_um / um), borderType=cv2.BORDER_REFLECT)
    noise = g.normal(0, 1.2, p.shape[:2])[..., None]  # the camera's noise stays sharp
    p[:] = np.clip(p * (1 - soft) + (q + noise) * soft, 0, 255).astype(np.uint8)
    full = np.zeros(a.shape[:2], bool)
    full[y0:y1, x0:x1] = soft[..., 0] > .5
    return full


def path(g, length, wiggle):
    """A gently curved centre line, as points."""
    n = max(8, int(length / 12))
    ang = g.uniform(0, 2 * np.pi) + np.cumsum(g.normal(0, wiggle, n))
    p = np.cumsum(np.stack([np.sin(ang), np.cos(ang)], 1) * length / n, 0)
    return p - p.mean(0)


def line_mask(shape, pts, width):
    """Distance from the line, in half-widths (0 on it, 1 at the edge), and the position along it."""
    import cv2
    m = np.full(shape, 255, np.uint8)
    cv2.polylines(m, [np.round(pts[:, ::-1]).astype(np.int32)], False, 0, 1)
    d = cv2.distanceTransform(m, cv2.DIST_L2, 5)
    return d / (width / 2)


def patch(a, y, x, n):
    return max(0, y - n), min(a.shape[0], y + n), max(0, x - n), min(a.shape[1], x + n)


def fold(a, um, g, width_um, length_mm, **_):
    """Tissue lying on itself: along a curved band the density of the tissue next to it is added
    to its own, a little out of focus."""
    import cv2
    w, L = width_um / um, length_mm * 1000 / um
    y, x = spot(tissue(a), g, L / 2.5)
    y0, y1, x0, x1 = patch(a, y, x, int(L * .6 + 2 * w))
    p = a[y0:y1, x0:x1]
    pts = path(g, L, .10) + [y - y0, x - x0]
    d = line_mask(p.shape[:2], pts, w)
    d = d * (1 + .25 * smooth_noise(g, d.shape, 60))  # ragged width
    m = np.clip((1.08 - d) / .16, 0, 1)
    D = od(p)
    # The second layer is tissue from beside the band, turned over; where that is glass, nothing.
    s = int(w * 1.3)
    under = np.roll(D[::-1], (2 * (y - y0) - D.shape[0] + s, s), (0, 1)) if g.random() < .5 else np.roll(D, (s, -s), (0, 1))
    both = cv2.GaussianBlur(D + under * g.uniform(.8, 1.25), (0, 0), 1.5)
    crease = np.exp(-((d - .95) / .12) ** 2)[..., None] * .18 * (D.mean(2, keepdims=True) > .08)
    out = light(both + crease)
    m = m[..., None]
    tis = cv2.GaussianBlur((D.mean(2) > .06).astype(np.float32), (0, 0), 3) > .4
    p[:] = (p * (1 - m) + out * m).astype(np.uint8)
    full = np.zeros(a.shape[:2], bool)
    full[y0:y1, x0:x1] = (m[..., 0] > .5) & tis
    return full


def bubble(a, um, g, diameter_mm, **_):
    """Air under the coverslip: a dark refracting rim with a bright line inside it, and the tissue
    inside slightly out of focus and flatter."""
    import cv2
    r = diameter_mm * 500 / um
    y, x = spot(tissue(a), g, r)
    y0, y1, x0, x1 = patch(a, y, x, int(r * 1.35))
    p = a[y0:y1, x0:x1]
    yy, xx = np.mgrid[y0:y1, x0:x1].astype(np.float32)
    th = np.arctan2(yy - y, xx - x)
    ph = g.uniform(0, 6.3, 3)
    R = r * (1 + .07 * np.sin(2 * th + ph[0]) + .04 * np.sin(3 * th + ph[1]) + .02 * np.sin(5 * th + ph[2]))
    d = (np.hypot(yy - y, xx - x) - R) * um  # µm outside the rim
    inside = np.clip(.5 - d / 6, 0, 1)[..., None]
    rim = g.uniform(18, 45)
    dark = np.exp(-(d / rim) ** 2) * g.uniform(.7, 1.5) * (.75 + .25 * np.sin(th + ph[0]))
    bright = np.exp(-((d + 2.2 * rim) / (rim * .7)) ** 2) * .16
    q = cv2.filter2D(p, -1, disc(4 / um), borderType=cv2.BORDER_REFLECT)
    q = q * .82 + 236 * .18 - 6
    b = p * (1 - inside) + q * inside
    p[:] = np.clip(light(od(np.clip(b, 0, 245)) + (dark - bright)[..., None]), 0, 255).astype(np.uint8)
    full = np.zeros(a.shape[:2], bool)
    full[y0:y1, x0:x1] = d < rim
    return full


def pen(a, um, g, ink, length_mm, width_mm, **_):
    """A marker stroke across the tissue."""
    w, L = width_mm * 1000 / um, length_mm * 1000 / um
    y, x = spot(tissue(a), g, L / 2.5)
    y0, y1, x0, x1 = patch(a, y, x, int(L * .6 + 2 * w))
    p = a[y0:y1, x0:x1]
    d = line_mask(p.shape[:2], path(g, L, .06) + [y - y0, x - x0], w)
    m = np.clip((1 - d) / .15, 0, 1) * np.clip(1 + .16 * smooth_noise(g, d.shape, 40), .6, 1.2)
    p[:] = light(od(p) + m[..., None] * -np.log(np.array(INK[ink], np.float32))).astype(np.uint8)
    full = np.zeros(a.shape[:2], bool)
    full[y0:y1, x0:x1] = d < 1
    return full


# Haematoxylin, eosin and the rest (Ruifrok and Johnston 2001).
HE = np.array([[.65, .70, .29], [.07, .99, .11], [.27, .57, .78]], np.float32)


def stain(a, um, g, h, e, **_):
    """The whole slide stained `h` times as much haematoxylin and `e` times as much eosin."""
    M = HE / np.linalg.norm(HE, axis=1, keepdims=True)
    T = np.linalg.inv(M) @ np.diag([h, e, 1]).astype(np.float32) @ M
    for y in range(0, a.shape[0], 512):
        s = a[y:y + 512]
        s[:] = light(np.maximum(od(s) @ T.astype(np.float32), 0)).astype(np.uint8)
    return np.zeros(a.shape[:2], bool)


KINDS = dict(blur=blur, fold=fold, bubble=bubble, pen=pen, stain=stain)
