"""Download the slides in sources.json at about 2 µm a pixel (.npy, with a .json beside it).

    python download.py [A|A2|B|pair id ...]    # only what those pairs need, or this SHARD's (see make.py)
"""
import json, os, sys, time
from concurrent.futures import ThreadPoolExecutor
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
from make import chosen  # noqa: E402  before the next line: the pilot has a make.py too
sys.path.insert(0, os.path.join(HERE, '..', 'phi-pilot'))
import fetch as idc  # noqa: E402  the PHI pilot's reader for Imaging Data Commons slides

ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')


def get(s):
    p = f'{ROOT}/src/{s["id"]}'
    if os.path.exists(p + '.json'):
        return
    for attempt in range(3):
        try:
            if s['group'] == 'mx':
                a, um = idc.dicom_mx(s)  # DNA first
                a = np.moveaxis(a[:3], 0, 2)
            else:
                a, um = idc.dicom_rgb(s)
            break
        except Exception as e:
            print('retry', s['id'], repr(e)[:200], flush=True)
            time.sleep(3)
    else:
        raise SystemExit(f'could not fetch {s["id"]}')
    np.save(p + '.npy', a)
    json.dump(s | dict(um=um), open(p + '.json', 'w'))
    print(s['id'], s['organ'], a.shape, a.dtype, round(um, 3), flush=True)


if __name__ == '__main__':
    os.makedirs(ROOT + '/src', exist_ok=True)
    need = {i for j in chosen(sys.argv[1:]) for i in j['slides']}
    with ThreadPoolExecutor(4) as ex:
        list(ex.map(get, [s for s in json.load(open(HERE + '/sources.json')) if s['id'] in need]))
