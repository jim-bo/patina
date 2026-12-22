"""Fetch the public source slides in sources.json, saved at about 2 µm a pixel."""
import io, json, random, re, sys, os
from concurrent.futures import ThreadPoolExecutor
import numpy as np, requests, tifffile, imagecodecs, pydicom, fsspec
HERE = os.path.dirname(os.path.abspath(__file__)); ROOT = os.environ.get('PHI_PILOT', '/tmp/phi-pilot') + '/'; OUT = ROOT + 'src/'
S = requests.Session(); IDC = 'https://idc-open-data.s3.amazonaws.com/'

def shrink(a, k):
    if k <= 1: return a
    h, w = a.shape[0] // k * k, a.shape[1] // k * k
    out = np.empty((h // k, w // k) + a.shape[2:], a.dtype)
    for y in range(0, h, k * 64):  # in strips, to keep memory low
        b = a[y:min(y + k * 64, h), :w]
        out[y // k:y // k + len(b) // k] = b.reshape(len(b) // k, k, w // k, k, -1).mean((1, 3), dtype=np.float32).round().astype(a.dtype).reshape((len(b) // k, w // k) + a.shape[2:])
    return out

def headers(series):
    keys, tok = [], ''
    while True:
        t = S.get(IDC, params={'list-type': 2, 'prefix': series + '/', **({'continuation-token': tok} if tok else {})}).text
        keys += re.findall(r'<Key>([^<]+\.dcm)</Key>', t)
        m = re.search(r'<NextContinuationToken>([^<]+)', t)
        if not m: break
        tok = m[1]
    def h(k):
        for n in (1 << 16, 1 << 19, 1 << 23):
            b = S.get(IDC + k, headers={'Range': f'bytes=0-{n-1}'}).content
            try:
                d = pydicom.dcmread(io.BytesIO(b), stop_before_pixels=True, force=True)
                g = d.SharedFunctionalGroupsSequence[0].PixelMeasuresSequence[0].PixelSpacing[0]
                return k, d, float(g) * 1000
            except Exception: continue
        return k, None, 0
    with ThreadPoolExecutor(12) as ex: return [x for x in ex.map(h, keys) if x[1] is not None]
def decode(d):
    W, H, tw, th = d.TotalPixelMatrixColumns, d.TotalPixelMatrixRows, d.Columns, d.Rows
    n = int(d.NumberOfFrames); c = d.SamplesPerPixel
    out = np.zeros((H + th, W + tw) + ((3,) if c == 3 else ()), np.uint8 if d.BitsAllocated == 8 else np.uint16)
    if d.file_meta.TransferSyntaxUID.is_compressed: fr = pydicom.encaps.generate_frames(d.PixelData, number_of_frames=n)
    else:
        z = tw * th * c * (d.BitsAllocated // 8); fr = (d.PixelData[i * z:(i + 1) * z] for i in range(n))
    pf = d.get('PerFrameFunctionalGroupsSequence'); cols = -(-W // tw)
    full = str(d.get('DimensionOrganizationType')) == 'TILED_FULL'
    for i, b in enumerate(fr):
        if full: y, x = i // cols * th, i % cols * tw
        else:
            p = pf[i].PlanePositionSlideSequence[0]; x, y = p.ColumnPositionInTotalImagePixelMatrix - 1, p.RowPositionInTotalImagePixelMatrix - 1
        if d.file_meta.TransferSyntaxUID.is_compressed: a = imagecodecs.imread(b) if b[:3] == b'\xff\xd8\xff' else imagecodecs.jpeg2k_decode(b)
        else: a = np.frombuffer(b, out.dtype).reshape((th, tw) + out.shape[2:])
        if d.file_meta.TransferSyntaxUID.is_compressed and b[:3] != b'\xff\xd8\xff' and str(d.PhotometricInterpretation).startswith('YBR') : a = a
        out[y:y + th, x:x + tw] = a
    return out[:H, :W]
def best(hs, want):  # the coarsest level that is not coarser than `want`
    m = [x for x in hs if x[2] and x[2] <= want * 1.4]; top = max(x[2] for x in m)
    return [x for x in m if abs(x[2] - top) < .05 * top]
def dicom_rgb(j):
    hs = [x for x in headers(j['series']) if 'VOLUME' in x[1].ImageType or 'RESAMPLED' in x[1].ImageType]
    hs = [x for x in hs if x[1].SamplesPerPixel == 3 and 'THUMBNAIL' not in x[1].ImageType]
    k, h, um = best(hs, 2)[0]
    a = decode(pydicom.dcmread(io.BytesIO(S.get(IDC + k).content))); n = max(1, round(2 / um)); return shrink(a, n), um * n
def dicom_mx(j):
    hs = best(headers(j['series']), 2)
    def name(d): 
        o = d.OpticalPathSequence[0]; return str(o.get('OpticalPathDescription') or o.OpticalPathIdentifier)
    hs.sort(key=lambda x: (0 if re.search('dna|hoechst|dapi', name(x[1]), re.I) else 1, x[0])); 
    dna = [x for x in hs if re.search('dna|hoechst|dapi', name(x[1]), re.I)][:1]; rest = [x for x in hs if x not in dna]
    R2 = random.Random(j['slide']); use = dna + R2.sample(rest, min(5, len(rest)))
    P = [decode(pydicom.dcmread(io.BytesIO(S.get(IDC + x[0]).content))) for x in use]
    j['channels'] = [name(x[1]) for x in use]; return np.stack(P), use[0][2]
def level(url, p):
    """One pyramid level, read with a few large range requests."""
    off, cnt = p.dataoffsets, p.databytecounts; a0, a1 = min(o for o in off if o), max(o + c for o, c in zip(off, cnt)); step = 8 << 20
    with ThreadPoolExecutor(6) as ex: buf = b''.join(ex.map(lambda s: S.get(url, headers={'Range': f'bytes={s}-{min(s + step, a1) - 1}'}).content, range(a0, a1, step)))
    assert len(buf) == a1 - a0; out = np.full(p.shape, 255, np.uint8)
    def one(i):
        if not cnt[i]: return
        d, pos, sh = p.decode(buf[off[i] - a0:off[i] - a0 + cnt[i]], i, jpegtables=p.jpegtables)
        if d is None: return
        y, x = pos[-3], pos[-2]
        d = d.reshape(d.shape[-3:]); t = out[y:y + d.shape[0], x:x + d.shape[1]]; t[:] = d[:t.shape[0], :t.shape[1]]
    with ThreadPoolExecutor(3) as ex: list(ex.map(one, range(len(off))))
    return out
def tiff_rgb(url, mpp0):
    with fsspec.open(url, block_size=1 << 20).open() as f, tifffile.TiffFile(f) as t:
        if mpp0 is None: mpp0 = float(re.search(r'MPP = ([\d.]+)', t.pages[0].description)[1])
        L = t.series[0].levels; W = L[0].shape[1]
        L = [(l, mpp0 * W / l.shape[1]) for l in L]; l, um = max((x for x in L if x[1] <= 2.8), key=lambda x: x[1])
        a = level(url, l.pages[0] if hasattr(l, 'pages') else l); n = max(1, round(2 / um)); return shrink(a[..., :3], n), um * n
def get(j):
    p = OUT + j['slide'] + ('.npz' if j['source'].startswith('htan') else '.tif')
    if os.path.exists(p): return j | json.load(open(p + '.json'))
    try:
        if j['source'].startswith('htan'):
            a, um = dicom_mx(j); np.savez(p, a=a)
        else:
            if j['source'] == 'tcga': a, um = tiff_rgb('https://tcga-2-open.s3.amazonaws.com/' + j['key'], None)
            elif j['source'] == 'camelyon16': a, um = tiff_rgb('https://camelyon-dataset.s3.amazonaws.com/CAMELYON16/images/' + j['slide'] + '.tif', .243)
            else: a, um = dicom_rgb(j)
            tifffile.imwrite(p, a, tile=(512, 512), compression='jpeg', compressionargs={'level': 95}, photometric='rgb')
        j |= dict(um=um, shape=a.shape); json.dump(j, open(p + '.json', 'w')); print('ok', j['source'], j['slide'], a.shape, round(um, 2), flush=True)
    except Exception as e: print('FAIL', j['source'], j['slide'], repr(e)[:300], flush=True)
    return j
if __name__ == '__main__':
    os.makedirs(OUT, exist_ok=True); J = json.load(open(HERE + '/sources.json')); J = [j for j in J if len(sys.argv) < 2 or j['slide'] in sys.argv[1:]]
    with ThreadPoolExecutor(2) as ex: list(ex.map(get, J))
