"""Make the small public slides the guided demos use (guides/slides).

    pip install numpy scipy opencv-python-headless tifffile imagecodecs pydicom requests
    python guides/make-slides.py WORK_FOLDER

Downloads about 800 MB into WORK_FOLDER and keeps it for the next run.
See guides/slides/README.md for the sources and what was changed.
"""
import os, sys
import cv2, numpy as np, pydicom, requests, tifffile
from pydicom.encaps import generate_frames
import imagecodecs

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, '..', 'e2e', 'registration-benchmark'))
from make import Move, rescanned  # noqa: E402  (the benchmark's own moves)

WORK, OUT = sys.argv[1], os.path.join(HERE, 'slides')
ZENODO = 'https://zenodo.org/api/records/15757766/files/{}/content'
# GTEX-1445S-1625, pancreas, full resolution.
GTEX = 'https://idc-open-data.s3.amazonaws.com/5decb64c-57d5-4c38-9482-503b6c075682/83d7eed2-2fa6-4772-8cee-7f49f61aa370.dcm'
CHANNELS = ['DAPI', 'Keratin 19', 'Collagen I']
UM = .5


def get(name, url):
    path = os.path.join(WORK, name)
    if not os.path.exists(path):
        with requests.get(url, stream=True, timeout=60) as r:
            r.raise_for_status()
            with open(path + '.part', 'wb') as f:
                for b in r.iter_content(1 << 20):
                    f.write(b)
        os.replace(path + '.part', path)
    return path


def cut(a):
    """The part of a mostly empty frame that holds an image."""
    lit = a.max(2) > 0
    y, x = np.nonzero(lit.mean(1) > .02)[0], np.nonzero(lit.mean(0) > .02)[0]
    return a[y[0]:y[-1] + 1, x[0]:x[-1] + 1]


def pyramid(path, a, um, names=None):
    """An OME-TIFF with half and quarter size levels, JPEG compressed."""
    meta = dict(PhysicalSizeX=um, PhysicalSizeY=um, PhysicalSizeXUnit='µm', PhysicalSizeYUnit='µm')
    kw = dict(tile=(512, 512), compression='jpeg')
    if names:
        a = np.ascontiguousarray(np.moveaxis(a, 2, 0))
        meta.update(axes='CYX', Channel=dict(Name=names))
        kw.update(photometric='minisblack', compressionargs=dict(level=72))
    else:
        meta['axes'] = 'YXS'
        kw.update(photometric='rgb', compressionargs=dict(level=75))
    with tifffile.TiffWriter(path, ome=True) as t:
        t.write(a, subifds=2, metadata=meta, **kw)
        for k in (2, 4):
            if names:
                b = np.stack([cv2.resize(c, None, fx=1 / k, fy=1 / k, interpolation=cv2.INTER_AREA) for c in a])
            else:
                b = cv2.resize(a, None, fx=1 / k, fy=1 / k, interpolation=cv2.INTER_AREA)
            t.write(b, subfiletype=1, **kw)
    print(path, a.shape, os.path.getsize(path) // 1000, 'kB')


def stretched(a, um):
    """Bent by up to 60 µm, as a section can be on its way to the glass."""
    rng = np.random.default_rng(4)
    move = Move(rng, a.shape[:2], um, shift=.0, bend=60.0, reach=900.0)
    return rescanned(move.image(a, (244, 243, 245)), rng, False)


os.makedirs(WORK, exist_ok=True)
with tifffile.TiffFile(get('if-cutout.ome.tif', ZENODO.format('if-cutout.ome.tif'))) as t:
    all_names = ['DAPI', 'CD45RA', 'S100B', 'Insulin', 'Carbonic Anhydrase 9', 'Vimentin', 'Glucagon', 'CD45RO',
                 'Collagen I', 'p21', 'MPO', 'MECOM', 'CFTR', 'PGP9.5', 'Keratin 19']
    page = t.series[0].levels[0].pages
    mif = cut(np.stack([page[all_names.index(c)].asarray() for c in CHANNELS], 2))
with tifffile.TiffFile(get('he-cutout.ome.tif', ZENODO.format('he-cutout.ome.tif'))) as t:
    stained = cut(np.moveaxis(t.series[0].levels[1].asarray(), 0, 2))
pyramid(f'{OUT}/pancreas-multiplex.ome.tif', mif, .50652, CHANNELS)
pyramid(f'{OUT}/pancreas-he.ome.tif', stained, UM)
pyramid(f'{OUT}/pancreas-he-stretched.ome.tif', stretched(stained, UM), UM)

d = pydicom.dcmread(get('gtex.dcm', GTEX))
um = float(d.SharedFunctionalGroupsSequence[0].PixelMeasuresSequence[0].PixelSpacing[0]) * 1000
R, C, across = d.Rows, d.Columns, -(-d.TotalPixelMatrixColumns // d.Columns)
print('gtex', um, d.TotalPixelMatrixColumns, d.TotalPixelMatrixRows, d.PhotometricInterpretation)
X, Y = (int(v) for v in os.environ.get('GTEX_AT', '33300,22000').split(','))
nx, ny = 3000 // C, 2600 // R
other = np.zeros((ny * R, nx * C, 3), np.uint8)
want = {(Y // R + j) * across + X // C + i: (j, i) for j in range(ny) for i in range(nx)}
for n, frame in enumerate(generate_frames(d.PixelData, number_of_frames=int(d.NumberOfFrames))):
    if n in want:
        j, i = want[n]
        other[j * R:(j + 1) * R, i * C:(i + 1) * C] = imagecodecs.jpeg_decode(frame)
pyramid(f'{OUT}/other-patient-he.ome.tif', other, um)
print('Now run make-check-slides.py WORK_FOLDER index, which lists every slide in index.toml')
