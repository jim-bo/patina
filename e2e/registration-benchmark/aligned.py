"""H&E and multiplex pairs that their authors already aligned (part A2).

Each entry returns the multiplex image, the H&E, their pixel sizes in µm, the
channel names, and the authors' alignment: H&E pixels to multiplex pixels.
"""
import os
import cv2, numpy as np, tifffile

ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')
ORION = os.environ.get('PATINA_REGISTRATION_DATA', '')


def cut(a):
    """The part of a mostly empty frame that holds an image, and where it starts."""
    any_ = a.max(2) > 0
    y, x = np.nonzero(any_.mean(1) > .02)[0], np.nonzero(any_.mean(0) > .02)[0]
    return a[y[0]:y[-1] + 1, x[0]:x[-1] + 1], np.array([[1, 0, x[0]], [0, 1, y[0]], [0, 0, 1.]])


def phenocycler():
    """A PhenoCycler and H&E demo region. doi 10.5281/zenodo.15757766, CC BY 4.0."""
    d = ROOT + '/aligned/phenocycler/'
    with tifffile.TiffFile(d + 'he-cutout.ome.tif') as t:
        he, he0 = cut(np.moveaxis(t.series[0].levels[1].asarray(), 0, 2))  # half size, 0.5 µm a pixel
    with tifffile.TiffFile(d + 'if-cutout.ome.tif') as t:
        mx, mx0 = cut(np.stack([t.series[0].levels[0].pages[i].asarray() for i in range(3)], 2))
    # Both files map full-size pixels to one shared frame.
    a, b = (np.loadtxt(d + f + '-matrix.csv', delimiter=',') for f in ('he', 'if'))
    m = np.linalg.inv(b @ mx0) @ a @ np.diag([2, 2, 1]) @ he0
    return mx, he, .50652, .5, ['DAPI', 'CD45RA', 'S100B'], m[:2]


def orion(which, um):
    """Cut from ORION CRC01 (doi 10.1038/s43018-023-00576-1). No licence is stated for the images: never repost."""
    d = f'{ORION}/orion-crc01-{which}/'
    he = tifffile.imread(d + 'he.ome.tif')
    he = he if he.shape[-1] == 3 else np.moveaxis(he, 0, 2)
    mx = np.moveaxis(tifffile.imread(d + 'if.ome.tif')[:3], 0, 2)
    return mx, he, um, um, ['Hoechst', 'CD45', 'CD8a'], np.eye(2, 3)


PAIRS = {'phenocycler': phenocycler, 'orion-tile': lambda: orion('tile', .325), 'orion-whole': lambda: orion('whole', 10.4)}
