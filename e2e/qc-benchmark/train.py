"""Train the artefact model on good slides with damage drawn on them, and write it for Patina.

    python train.py MINUTES OUT.onnx [START.pt]

A small U-Net reads 2 µm pixels and gives, for every 8 µm, how likely it is blur, fold, bubble and
pen (four separate yes/no answers). Every training patch is a public slide from training.json with
damage drawn fresh each time, in many more shapes and strengths than damage.py's fixed sizes. No
slide or patient of the benchmark, and nothing from GrandQC, is used.
"""
import math, os, sys, time

import cv2
import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

import damage

ROOT = os.environ.get("QC_BENCH", "/tmp/qc-bench")
KINDS = ["blur", "fold", "bubble", "pen"]
SIDE = 512
cv2.setNumThreads(1)


# ---- the damage, drawn on a patch -------------------------------------------------------------

def field(g, n, cell):
    """Smooth noise about 0, one bump per `cell` pixels."""
    k = max(2, int(n / cell) + 2)
    return cv2.resize(g.normal(size=(k, k)).astype(np.float32), (n, n), interpolation=cv2.INTER_CUBIC)


def blob(g, n, r):
    """Signed distance (pixels, negative inside) from a wobbly round shape; it may run off."""
    y, x = g.uniform(-.6 * r, n + .6 * r, 2) if r > 90 else g.uniform(0, n, 2)
    yy, xx = np.mgrid[:n, :n].astype(np.float32)
    dy, dx = yy - y, (xx - x) * g.uniform(.6, 1.6)
    th = np.arctan2(dy, dx)
    R = r * (1 + sum(g.uniform(0, .13) / i**.5 * np.sin(i * th + g.uniform(0, 6.3)) for i in range(2, 6)))
    return np.hypot(dy, dx) - R, th


def strip(g, n, w, length, bend):
    """Distance from a bent line in half-widths, the width changing along it."""
    pts = damage.path(g, length, bend) + g.uniform(0, n, 2)
    m = np.full((n, n), 255, np.uint8)
    cv2.polylines(m, [np.round(pts[:, ::-1]).astype(np.int32)], False, 0, 1)
    d = cv2.distanceTransform(m, cv2.DIST_L2, 5)
    a, b = pts[0], pts[-1]
    yy, xx = np.mgrid[:n, :n].astype(np.float32)
    ax = b - a
    s = np.clip(((yy - a[0]) * ax[0] + (xx - a[1]) * ax[1]) / max(1e-3, (ax**2).sum()), 0, 1)
    e = [g.uniform(.25, 1), 1, g.uniform(.25, 1)] if g.random() < .5 else [1, 1, 1]  # tapering folds
    half = w / 2 * np.interp(s, [0, g.uniform(.3, .7), 1], e).astype(np.float32)
    return d / np.maximum(half, .7) + field(g, n, g.uniform(15, 70)) * g.uniform(0, .25)


def soft_disc(p, r):
    return cv2.filter2D(p, -1, damage.disc(r), borderType=cv2.BORDER_REFLECT)


def add_blur(p, g):
    n = len(p)
    r = math.exp(g.uniform(math.log(1.3), math.log(14)))  # pixels of 2 µm
    if g.random() < .4:
        m = np.ones((n, n), np.float32)
    else:
        d, _ = blob(g, n, g.uniform(60, 500))
        m = np.clip(.5 - d / g.uniform(4, 60), 0, 1)
    q = soft_disc(p, r) + g.normal(0, g.uniform(0, 2), (n, n, 1))
    return p * (1 - m[..., None]) + q * m[..., None], m


def add_fold(p, g):
    n = len(p)
    D = damage.od(np.clip(p, 0, 255))
    w = math.exp(g.uniform(math.log(6), math.log(170)))
    d = strip(g, n, w, g.uniform(3, 14) * w + 60, g.uniform(.02, .25))
    m = np.clip((1.05 - d) / g.uniform(.08, .35), 0, 1)
    s = int(w * g.uniform(.6, 1.6)) + 2
    other = np.roll(D, (int(g.integers(-s, s)), s), (0, 1))
    if g.random() < .5:
        other = other[::-1] if g.random() < .5 else other[:, ::-1]
    # Sections beside a fold are much alike: mix in the local mean so thin tissue folds too.
    other = other * .6 + cv2.blur(D, (61, 61)) * .4
    tis = cv2.GaussianBlur((D.mean(2) > .06).astype(np.float32), (0, 0), 3)
    other = other * (cv2.dilate(tis, np.ones((25, 25))) > .4)[..., None]
    both = D + other * g.uniform(.45, 1.5)
    if g.random() < .25:
        both += other * g.uniform(.4, 1)  # folded over twice
    if g.random() < .7:
        both = soft_disc(both, g.uniform(.6, 4))
    crease = np.exp(-((d - .95) / g.uniform(.05, .2)) ** 2) * g.uniform(0, .5)
    out = damage.light(both + crease[..., None] * tis[..., None])
    on = m * (tis > .4)
    return p * (1 - m[..., None]) + out * m[..., None], on


def add_bubble(p, g):
    n = len(p)
    d, th = blob(g, n, math.exp(g.uniform(math.log(40), math.log(1500))))
    rim = g.uniform(3, 28)
    inside = np.clip(.5 - d / 3, 0, 1)[..., None]
    q = soft_disc(p, g.uniform(.5, 6)) if g.random() < .8 else p
    veil = g.uniform(0, .45)
    q = q * (1 - veil) + g.uniform(205, 245) * veil - g.uniform(-6, 18)
    b = p * (1 - inside) + q * inside
    side = 1 - g.uniform(0, .9) * (.5 + .5 * np.sin(th + g.uniform(0, 6.3)))
    dark = np.exp(-(d / rim) ** 2) * g.uniform(.25, 1.9) * side
    if g.random() < .4:
        dark += np.exp(-((d + rim * g.uniform(2, 5)) / (rim * .5)) ** 2) * g.uniform(.1, .6)  # a second ring
    bright = np.exp(-((d + 2.2 * rim) / (rim * .7)) ** 2) * g.uniform(0, .25)
    return damage.light(damage.od(np.clip(b, 0, 245)) + (dark - bright)[..., None]), (d < rim).astype(np.float32)


def add_pen(p, g):
    n = len(p)
    d = strip(g, n, g.uniform(60, 700), g.uniform(300, 3000), g.uniform(0, .15))
    m = np.clip((1 - d) / g.uniform(.05, .3), 0, 1)
    T = np.array(damage.INK[g.choice(list(damage.INK))], np.float32)
    T = np.clip(T ** g.uniform(.45, 1.3) * g.uniform(.8, 1.2, 3), .02, .97)
    m2 = m * np.clip(1 + field(g, n, g.uniform(10, 80)) * g.uniform(0, .35), .35, 1.3)
    return damage.light(damage.od(np.clip(p, 0, 255)) - m2[..., None] * np.log(T)), (d < 1).astype(np.float32)


ADD = [add_blur, add_fold, add_bubble, add_pen]


def look(p, g):
    """The same patch as another lab and scanner might show it."""
    D = damage.od(p)
    M = damage.HE / np.linalg.norm(damage.HE, axis=1, keepdims=True)
    T = np.linalg.inv(M) @ np.diag(np.exp(g.normal(0, [.3, .3, .2]))) @ (M + g.normal(0, .025, (3, 3)))
    if g.random() < .2:
        D = D * g.uniform(1.3, 2.4)  # thick or overstained sections are dark but not folded
    p = damage.light(np.maximum(D @ T.astype(np.float32), -.03)) * g.uniform(.9, 1.04, 3) ** (g.random() < .5)
    u = g.random()
    if u < .3:
        p = p + (p - cv2.GaussianBlur(p, (0, 0), 1)) * g.uniform(0, .9)  # scanners sharpen
    elif u < .5:
        p = cv2.GaussianBlur(p, (0, 0), g.uniform(.3, .55))
    return p.astype(np.float32)


class Patches(torch.utils.data.IterableDataset):
    def __init__(self, seed, skip=()):
        z = np.load(ROOT + "/patches.npz")
        self.size, self.slide, self.data = z["size"], z["slide"], z["data"]
        self.end = np.cumsum(self.size)
        self.seed = seed

    def sample(self, g):
        i = g.integers(len(self.size))
        p = cv2.imdecode(self.data[self.end[i] - self.size[i]:self.end[i]], 1)[:, :, ::-1]
        # Turn, flip, crop, and a slightly different pixel size (scanners' 2 µm are 1.8 to 2.3).
        if g.random() < .5:
            p = p[::-1]
        p = np.rot90(p, g.integers(4))
        s = int(SIDE * g.uniform(.88, 1.12))
        y, x = g.integers(0, 768 - s + 1, 2)
        p = cv2.resize(p[y:y + s, x:x + s].copy(), (SIDE, SIDE), interpolation=cv2.INTER_AREA if s > SIDE else cv2.INTER_LINEAR)
        on = cv2.blur((damage.od(p).mean(2) > .12).astype(np.float32), (24, 24)) > .15
        p = look(p, g)
        Y = np.zeros((SIDE, SIDE, 5), np.float32)
        Y[..., 4] = on  # glass has no focus to judge
        for _ in range(g.choice([0, 1, 2, 3], p=[.25, .5, .2, .05])):
            k = g.choice(4, p=[.25, .37, .23, .15])
            p, m = ADD[k](p, g)
            Y[..., k] = np.maximum(Y[..., k], m)
        p = np.clip(p, 0, 255).astype(np.uint8)
        if g.random() < .6:
            p = cv2.imdecode(cv2.imencode(".jpg", p, [1, int(g.integers(55, 96))])[1], 1)
        return p, cv2.resize(Y, (SIDE // 4, SIDE // 4), interpolation=cv2.INTER_AREA), i

    def __iter__(self):
        w = torch.utils.data.get_worker_info()
        g = np.random.default_rng([self.seed, w.id if w else 0])
        while True:
            yield self.sample(g)


# ---- the model --------------------------------------------------------------------------------

def conv(a, b, k=3, s=1, groups=1):
    return nn.Sequential(nn.Conv2d(a, b, k, s, k // 2, groups=groups, bias=False), nn.BatchNorm2d(b), nn.ReLU(inplace=True))


class Block(nn.Module):
    """Depthwise 5 x 5, then mix the channels, added to what came in."""

    def __init__(self, c):
        super().__init__()
        self.f = nn.Sequential(nn.Conv2d(c, c, 5, 1, 2, groups=c, bias=False), nn.BatchNorm2d(c), nn.Conv2d(c, 2 * c, 1),
                               nn.ReLU(inplace=True), nn.Conv2d(2 * c, c, 1, bias=False), nn.BatchNorm2d(c))

    def forward(self, x):
        return F.relu(x + self.f(x))


class Net(nn.Module):
    """In: RGB 0 to 255, 2 µm. Out: four logits per 8 µm."""

    def __init__(self, c=(16, 32, 64, 96, 128, 128)):
        super().__init__()
        self.stem = nn.Sequential(conv(3, c[0], 5, 2), conv(c[0], c[1], 3, 2), conv(c[1], c[1], 3))  # 8 µm
        self.down = nn.ModuleList(nn.Sequential(conv(c[i], c[i + 1], 3, 2), Block(c[i + 1]), Block(c[i + 1])) for i in range(1, 5))
        self.side = nn.ModuleList(conv(c[i], c[i], 1) for i in range(1, 5))
        self.up = nn.ModuleList(conv(c[i + 1], c[i], 1) for i in range(1, 5))
        self.mix = nn.ModuleList(Block(c[i]) for i in range(1, 5))
        self.head = nn.Conv2d(c[1], 4, 1)
        nn.init.constant_(self.head.bias, -3)

    def forward(self, x):
        x = self.stem((x - 200) / 60)
        S = [x]
        for d in self.down:
            S.append(d(S[-1]))
        y = S.pop()
        for i in (3, 2, 1, 0):
            y = F.interpolate(self.up[i](y), scale_factor=2, mode="nearest")
            y = self.mix[i](y + self.side[i](S.pop()))
        return self.head(y)


def loss(z, y, step, warm):
    p = torch.sigmoid(z)
    y, on = y[:, :4], y[:, 4:] > .5
    see = torch.cat([on, torch.ones_like(on).expand(-1, 3, -1, -1)], 1)
    w = (1 + 2 * (y > .5)) * see
    p, y = p * see, y * see
    e = F.binary_cross_entropy_with_logits(z, y, reduction="none") * w
    # The slides have a few real folds and marks nobody drew: once the model is sure of itself, a
    # confident find on undamaged tissue is left out instead of taught away.
    if step > warm:
        e = e * ~((p.detach() > .92) & (y < .05))
    inter = (p * y).sum((0, 2, 3))
    dice = 1 - (2 * inter + 50) / (p.sum((0, 2, 3)) + y.sum((0, 2, 3)) + 50)
    return e.mean() * 4 + dice.mean() * .5


def export(net, path):
    net = net.eval()
    x = torch.zeros(1, 3, 512, 512)
    torch.onnx.export(net, x, path, input_names=["rgb"], output_names=["logits"], opset_version=17, dynamo=False,
                      dynamic_axes={"rgb": {0: "n", 2: "h", 3: "w"}, "logits": {0: "n", 2: "h", 3: "w"}})


if __name__ == "__main__":
    minutes, out = float(sys.argv[1]), sys.argv[2]
    torch.manual_seed(1)
    torch.set_num_threads(int(os.environ.get("THREADS", "3")))
    net = Net().to(memory_format=torch.channels_last)
    print(sum(p.numel() for p in net.parameters()), "weights", flush=True)
    if len(sys.argv) > 3:
        net.load_state_dict(torch.load(sys.argv[3], weights_only=True))
    ema = torch.optim.swa_utils.AveragedModel(net, multi_avg_fn=torch.optim.swa_utils.get_ema_multi_avg_fn(.998), use_buffers=True)
    dl = iter(torch.utils.data.DataLoader(Patches(int(time.time())), batch_size=8, num_workers=3, prefetch_factor=4))
    lr = 3e-3 if len(sys.argv) <= 3 else 1e-3
    opt = torch.optim.AdamW(net.parameters(), lr=lr, weight_decay=.01)
    t0, step, seen = time.time(), 0, []
    while (u := (time.time() - t0) / 60 / minutes) < 1:
        for q in opt.param_groups:
            q["lr"] = lr * min(1, (step + 1) / 200) * (.5 + .5 * math.cos(math.pi * u))
        x, y, _ = next(dl)
        x = x.permute(0, 3, 1, 2).float().to(memory_format=torch.channels_last)
        L = loss(net(x), y.permute(0, 3, 1, 2), step, 3000 if len(sys.argv) <= 3 else 1500)
        opt.zero_grad()
        L.backward()
        nn.utils.clip_grad_norm_(net.parameters(), 5)
        opt.step()
        ema.update_parameters(net)
        seen.append(L.item())
        step += 1
        if step % 200 == 0:
            print(f"{step} {(time.time() - t0) / 60:.1f} min loss {np.mean(seen[-200:]):.4f}", flush=True)
            torch.save(ema.module.state_dict(), out[:-5] + ".pt")
    torch.save(ema.module.state_dict(), out[:-5] + ".pt")
    export(ema.module, out)
