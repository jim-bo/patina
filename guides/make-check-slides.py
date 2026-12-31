"""Make the slides the slide QC and PHI review demos use (guides/slides).

    pip install numpy scipy pillow opencv-python-headless tifffile imagecodecs pydicom fsspec aiohttp requests fonttools
    PHI_PILOT=WORK_FOLDER e2e/phi-pilot/fonts.sh
    python guides/make-check-slides.py WORK_FOLDER

Downloads six GTEx slides (CC BY 4.0) into WORK_FOLDER/src and keeps them.
The damage and the writing are drawn by the benchmarks' own code. Every
name, number and date is made up. See guides/slides/README.md.
"""
import hashlib, json, os, random, sys

WORK = os.path.abspath(sys.argv[1])
os.environ['QC_BENCH'] = os.environ['PHI_PILOT'] = WORK
HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, 'slides')
sys.path[:0] = [os.path.join(HERE, '..', 'e2e', d) for d in ('phi-pilot', 'qc-benchmark')]
import cv2, numpy as np, tifffile  # noqa: E402
from PIL import Image, ImageDraw, ImageFont  # noqa: E402
import build  # noqa: E402  (the PHI pilot's handwriting)
import damage  # noqa: E402  (the QC benchmark's damage)

# Slides the benchmarks do not use, so not in their lists.
MORE = [dict(source='gtex', slide='GTEX-15D79-0325', series='5278a001-d53a-484b-aba4-4f6e2b4e4ad8'),
        dict(source='gtex', slide='GTEX-11NSD-2025', series='e4bcac94-784a-4e39-ba09-e3e80cf9a5ad')]
NAME, RECORD, CASE = 'Quillfeather, M', 'MRN 4417702', 'S24-10382'


def source(slide):
    path = f'{WORK}/src/{slide}.tif'
    if not os.path.exists(path):
        import importlib.util
        spec = importlib.util.spec_from_file_location('pilot', os.path.join(HERE, '..', 'e2e', 'phi-pilot', 'fetch.py'))
        pilot = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(pilot)
        os.makedirs(WORK + '/src', exist_ok=True)
        jobs = json.load(open(os.path.join(HERE, '..', 'e2e', 'qc-benchmark', 'sources.json'))) + MORE
        pilot.get(next(j for j in jobs if j['slide'] == slide))
    return tifffile.imread(path).copy(), json.load(open(path + '.json'))['um']


def smaller(a, k):
    return cv2.resize(a, None, fx=1 / k, fy=1 / k, interpolation=cv2.INTER_AREA)


def save(name, a, um, level=78):
    """An OME-TIFF with half and quarter size levels."""
    path = f'{OUT}/{name}.ome.tif'
    kw = dict(tile=(256, 256), compression='jpeg', compressionargs=dict(level=level), photometric='rgb')
    meta = dict(axes='YXS', PhysicalSizeX=um, PhysicalSizeY=um, PhysicalSizeXUnit='µm', PhysicalSizeYUnit='µm')
    with tifffile.TiffWriter(path, ome=True) as t:
        t.write(a, subifds=3, metadata=meta, software=False, **kw)
        for k in (2, 4, 8):
            t.write(smaller(a, k), subfiletype=1, **kw)
    print(path, a.shape, os.path.getsize(path) // 1000, 'kB')


def save_scanned(name, a, um, fields, label=None):
    """As an Aperio scanner writes it: details in the description, and a photo of the label."""
    path = f'{OUT}/{name}.svs'
    kw = dict(compression='jpeg', compressionargs=dict(level=78), photometric='rgb', metadata=None, software=False)
    head = 'Aperio Image Library v12.4.3\r\n'
    details = ''.join(f'|{k} = {v}' for k, v in dict(AppMag=5, MPP=f'{um:.4f}', **fields).items())
    with tifffile.TiffWriter(path) as t:
        for k in (1, 2, 4, 8):
            b = a if k == 1 else smaller(a, k)
            size = f'{a.shape[1]}x{a.shape[0]} (256x256) JPEG/RGB Q=78'
            t.write(b, tile=(256, 256), description=head + size + details, **kw)
        if label is not None:
            t.write(label, description=head + f'label {label.shape[1]}x{label.shape[0]}', subfiletype=1, **kw)
    print(path, a.shape, os.path.getsize(path) // 1000, 'kB')


def label_photo(lines):
    img = Image.new('RGB', (560, 560), (246, 245, 240))
    d = ImageDraw.Draw(img)
    for i, line in enumerate(lines):
        d.text((36, 60 + i * 110), line, (30, 30, 36), ImageFont.truetype(build.PRINT, 52 if i else 40))
    return np.asarray(img)


def good():
    a, um = source('GTEX-1MJK2-ee1496')
    save('artery-he', np.ascontiguousarray(a[600:5300, 500:4800]), um)


def damaged():
    a, um = source('GTEX-1J8Q3-1225')
    a = np.ascontiguousarray(a[1700:8000, 600:7300])
    damage.blur(a, um, np.random.default_rng(3), share=.44, radius_um=14)
    damage.fold(a, um, np.random.default_rng(11), width_um=220, length_mm=4.5)
    damage.pen(a, um, np.random.default_rng(5), ink='blue', length_mm=5, width_mm=.7)
    save('muscle-he-damaged', a, um, level=72)


def clean():
    a, um = source('GTEX-1HBPI-9bd84c')
    save_scanned('demo-slide-1', a, um, {})


def clean_nerve():
    a, um = source('GTEX-15D79-0325')
    save_scanned('demo-slide-3', a, um, {})


def clean_muscle():
    a, um = source('GTEX-11NSD-2025')
    save_scanned('demo-slide-4', np.ascontiguousarray(a[3300:7100, 1000:5700]), um, {})


def marked():
    a, um = source('GTEX-11WQK-3225')
    rng = random.Random(8)
    ink = build.writing('Quillfeather', 1.25, .22, um, rng, font=next(f for f in build.FONTS if 'permanent-marker' in f))
    if ink.shape[0] > ink.shape[1]:
        ink = np.rot90(ink).copy()
    y, x = 420, 500
    assert build.tissue(a[y:y + ink.shape[0], x:x + ink.shape[1]]).mean() < .02, 'the writing should be on glass'
    build.put_ink(a, ink, y, x, 'black')
    save_scanned('demo-slide-2', a, um, {'Patient': NAME, 'Accession': CASE, 'Date': '11/19/24'},
                 label_photo(['SURGICAL PATHOLOGY', NAME, RECORD, CASE + ' A1']))


def index():
    out = ['# Every slide the guided demos open. The app downloads them from this folder on',
           '# main and checks them against this list. Written by the scripts in guides/;',
           '# never change a published slide, give it a new name.', '']
    for f in sorted(f for f in os.listdir(OUT) if f.endswith(('.tif', '.svs', '.zip'))):
        b = open(f'{OUT}/{f}', 'rb').read()
        out += ['[[slides]]', f'name = "{f}"', f'size = {len(b)}', f'sha256 = "{hashlib.sha256(b).hexdigest()}"', '']
    open(f'{OUT}/index.toml', 'w').write('\n'.join(out))


for make in (good, damaged, clean, clean_nerve, clean_muscle, marked):
    if len(sys.argv) < 3 or make.__name__ in sys.argv[2:]:
        make()
index()
