"""Score Patina's automatic check, and its blackout, against the answer key."""
import csv, json, subprocess, sys, time, os
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
import numpy as np, tifffile
from PIL import Image
Image.MAX_IMAGE_PIXELS = None
D = os.environ.get('PHI_PILOT', '/tmp/phi-pilot') + '/'; B = os.path.dirname(os.path.abspath(__file__)) + '/../../target/release/examples/'
K = list(csv.DictReader(open(D + 'answer-key.csv')))
WRITING = ('writing', 'text')
def check(r):
    t = time.time(); o = subprocess.run([B + 'phi', 'check', '--json', '--overview', '--data-dir', D + 'data', D + 'slides/' + r['slide']], capture_output=True, text=True)
    return json.loads(o.stdout.splitlines()[0]) if o.stdout.strip() else {'error': o.stderr}, time.time() - t
def covered(box, m):  # share of the planted ink inside the box
    l, t, r, b = (int(round(v)) for v in box); return m[max(t, 0):max(b, 0), max(l, 0):max(r, 0)].sum() / m.sum()
def marks(rep): return [(g['kind'], g['bbox']) for g in rep.get('regions', []) if g['image'] == 'slide']
if __name__ == '__main__':
    with ThreadPoolExecutor(3) as ex: R = list(ex.map(check, K))
    json.dump([a for a, _ in R], open(D + 'reports.json', 'w'), indent=1); jobs = []; rows = []; os.makedirs(D + 'copies', exist_ok=True)
    for r, (rep, sec) in zip(K, R):
        M = marks(rep); wr = [g for f, g in M if f in WRITING]; pen = [g for f, g in M if f not in WRITING]; row = dict(r, seconds=round(sec, 1), writing=len(wr), pen=len(pen), other=sum('overview' not in f['location'] for f in rep.get('findings', [])))
        if r['planted'] == 'yes':
            m = np.asarray(Image.open(f"{D}key/{r['slide'].split('.')[0]}.png")) > 0
            row['found_as_writing'] = round(max([covered(g, m) for g in wr] or [0]), 3); u = np.zeros_like(m)
            for g in wr + pen: a, b, c, d = (int(round(v)) for v in g); u[max(b, 0):d, max(a, 0):c] = 1
            row['ink_in_any_box'] = round(float((m & u).sum() / m.sum()), 3)
            hw = any(covered(g, m) >= .1 for g in wr); hp = any(covered(g, m) >= .1 for g in pen)
            row['result'] = 'flagged as writing' if hw else 'pen mark only' if hp else 'missed'
            b = json.loads(r['box']); jobs.append(dict(src=D + 'slides/' + r['slide'], dst=f"{D}copies/key-{r['slide']}", redact=[b]))
            if hw or hp: jobs.append(dict(src=D + 'slides/' + r['slide'], dst=f"{D}copies/own-{r['slide']}", redact=wr + pen))
        else: row['result'] = 'called writing' if wr else 'pen mark' if pen else 'nothing found'
        rows.append(row)
    F = list(dict.fromkeys(k for r in rows for k in r))
    with open(D + 'check-results.csv', 'w', newline='') as f: w = csv.DictWriter(f, F); w.writeheader(); w.writerows(rows)
    open(D + 'jobs.jsonl', 'w').write('\n'.join(map(json.dumps, jobs)) + '\n')
    T = defaultdict(Counter)
    for r in rows: T[r['type']][r['result']] += 1
    for t in T: print(f'{t:32}', dict(T[t]))
    print('seconds', np.percentile([r['seconds'] for r in rows], [50, 100]), 'other findings', Counter(r['other'] for r in rows))
