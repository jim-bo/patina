"""Make the multiplex slide with a fibre on it for the multiplex slide QC demo.

    pip install numpy scipy tifffile imagecodecs
    python guides/make-multiplex-fibre.py

Starts from guides/slides/pancreas-multiplex.ome.tif, lays a bright fibre over
one part of it, and lists it in index.toml.
See guides/slides/README.md.
"""
import hashlib, os, re

import numpy as np, tifffile
from scipy import ndimage as nd

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'slides')
NAME, UM = 'pancreas-multiplex-fibre.ome.tif', .50652
CHANNELS = ['DAPI', 'Keratin 19', 'Collagen I']

a = tifffile.imread(f'{OUT}/pancreas-multiplex.ome.tif').astype('f4')
h, w = a.shape[1:]

# A fibre, bright in every channel, across the upper right.
t = np.linspace(0, 1, 4000)
fy, fx = (.10 + .30 * t + .035 * np.sin(5 * t)) * h, (.62 + .30 * t - .04 * np.sin(7 * t)) * w
line = np.ones((h, w), bool)
line[fy.astype(int), fx.astype(int)] = False
fibre = np.clip(1.5 - nd.distance_transform_edt(line) * UM / 7, 0, 1)
for i, c in enumerate(a):
    a[i] = c + fibre * np.percentile(c, 99) * (1.3, 1.1, .9)[i]
a = np.clip(np.round(a), 0, 255).astype('u1')

meta = dict(axes='CYX', Channel=dict(Name=CHANNELS), PhysicalSizeX=UM, PhysicalSizeY=UM,
            PhysicalSizeXUnit='µm', PhysicalSizeYUnit='µm')
kw = dict(tile=(512, 512), compression='jpeg', photometric='minisblack', compressionargs=dict(level=72))
with tifffile.TiffWriter(f'{OUT}/{NAME}', ome=True) as t:
    t.write(a, subifds=2, metadata=meta, **kw)
    for k in (2, 4):
        b = a[:, :h // k * k, :w // k * k].reshape(3, h // k, k, w // k, k).mean((2, 4))
        t.write(np.round(b).astype('u1'), subfiletype=1, **kw)

b = open(f'{OUT}/{NAME}', 'rb').read()
entry = f'[[slides]]\nname = "{NAME}"\nsize = {len(b)}\nsha256 = "{hashlib.sha256(b).hexdigest()}"\n'
index = open(f'{OUT}/index.toml').read()
old = re.compile(r'\[\[slides\]\]\nname = "' + re.escape(NAME) + r'"\n.*\n.*\n')
before = '[[slides]]\nname = "pancreas-multiplex.ome.tif"'
index = old.sub(entry, index) if old.search(index) else index.replace(before, entry + '\n' + before)
open(f'{OUT}/index.toml', 'w').write(index)
print(NAME, len(b) // 1000, 'kB')
