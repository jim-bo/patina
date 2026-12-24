"""Run Patina's registration on every pair, score it, and write results/.

    python score.py [--runs-only]

--runs-only stops after the runs. Finished runs are used again, so with the
pairs/ and runs/ folders of several machines put together, a plain
`python score.py` scores them all.
"""
import csv, json, os, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, '..', '..')
ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')
RUN = os.environ.get('REGISTER', REPO + '/target/release/examples/register')

# Fixed before the first run. An alignment is usable when half of the points
# are within 25 µm: about two cells, enough to find the same gland.
USABLE_UM = 25.0


def run(j, method):
    out = f'{ROOT}/runs/{j["id"]}-{method}'
    if not os.path.exists(out + '.json'):
        p = f'{ROOT}/pairs/'
        answer = [p + j['id'] + '.csv'] if j['part'] != 'B' else []
        r = subprocess.run([RUN, p + j['fixed'], p + j['moving'], method, *answer], capture_output=True, text=True,
                           env=os.environ | {'PATINA_SAVE_TRANSFORM': out + '-transform.json'})
        if r.returncode:
            raise SystemExit(f'{j["id"]} {method}: {r.stderr[-500:]}')
        open(out + '.json', 'w').write(r.stdout)
    r = json.load(open(out + '.json'))
    row = dict(id=j['id'], part=j['part'], kind=j['kind'], method=method, status=r['status'], stated_um=r['error'],
               stated_p90_um=r['error_p90'], true_um=r.get('tre_um_median'), true_p90_um=r.get('tre_um_p90'),
               places=r['places_checked'], matched=r['places_matched'], inliers=r['inliers'], seconds=r['seconds'], slides=' '.join(j['slides']))
    assert r['unit'] == 'um', j['id']
    if method == 'non_rigid':
        row['warp_kept'] = r['transform_kind'] == 'warp'
    if j['part'] == 'A2' and method == 'similarity':
        row['consistency_um'] = consistency(j)
    print(*row.values(), flush=True)
    return row


def consistency(j):
    """Distance between the answer for the moved H&E and the one for the same H&E left alone."""
    base = next(b['id'] for b in PAIRS if b['slides'] == j['slides'] and b['kind'] == 'as aligned')
    if base == j['id']:
        return None
    ts = []
    for i in (j['id'], base):
        run_json = f'{ROOT}/runs/{i}-similarity-transform.json'
        if not os.path.exists(run_json):
            run(next(b for b in PAIRS if b['id'] == base), 'similarity')
        ts.append(np.array(json.load(open(run_json))['matrix']).reshape(2, 3))
    pts = np.loadtxt(f'{ROOT}/pairs/{j["id"]}.csv', delimiter=',', skiprows=1)[:, :2]
    un = np.loadtxt(f'{ROOT}/pairs/{j["id"]}-unmoved.csv', delimiter=',', skiprows=1)
    # Without its own small shift, "as aligned" is the H&E itself on a slightly larger canvas.
    un = un + CANVAS[base]
    d = pts @ ts[0][:, :2].T + ts[0][:, 2] - un @ ts[1][:, :2].T - ts[1][:, 2]
    return float(np.median(np.hypot(*d.T)) * j['um_fixed'])


def at_most(k, n):
    """The highest true rate that k of n still fits, 95% one-sided."""
    from math import comb
    lo, hi = k / n, 1.0
    for _ in range(50):
        m = (lo + hi) / 2
        lo, hi = (m, hi) if sum(comb(n, i) * m ** i * (1 - m) ** (n - i) for i in range(k + 1)) > .05 else (lo, m)
    return hi


def med(v):
    v = [x for x in v if x is not None]
    return f'{np.median(v):.1f}' if v else '-'


def report(rows):
    o = []
    say = o.append
    for part, name in (('A', 'Part A: known answers'), ('A2', 'Part A2: aligned H&E and multiplex, moved on purpose')):
        say(f'\n### {name}\n')
        say('| Change | Pairs | Usable | Verified | True error, µm | Stated error, µm | True error after warp, µm |')
        say('| --- | --- | --- | --- | --- | --- | --- |')
        mine = [r for r in rows if r['part'] == part]
        for kind in [*dict.fromkeys(r['kind'] for r in mine), None]:
            s, n = ([r for r in mine if r['method'] == m and kind in (None, r['kind'])] for m in ('similarity', 'non_rigid'))
            c = [kind or 'all', len(s), sum(r['true_um'] <= USABLE_UM for r in s), sum(r['status'] == 'verified' for r in s),
                 med([r['true_um'] for r in s]), med([r['stated_um'] for r in s]), med([r['true_um'] for r in n])]
            say('| ' + ' | '.join(f'**{v}**' if kind is None else str(v) for v in c) + ' |')
        s = [r for r in mine if r['method'] == 'similarity']
        v = [r for r in s if r['status'] == 'verified']
        good = [r for r in s if r['true_um'] <= USABLE_UM]
        # Of every pair that matches: one without a stated error counts against it.
        honest = [r for r in v if r['stated_um'] >= r['true_um']]
        low = [r['id'] for r in v if r not in honest]
        say(f'\n- Stated error at or above the true one: {len(honest)} of {len(s)}'
            f'{" (too low: " + ", ".join(low) + ")" if low else ""}; no error stated: {len(s) - len(v)}.')
        v90 = [r for r in v if r['stated_p90_um'] is not None]
        say(f'- The same for the error 90% of the points are within: {sum(r["stated_p90_um"] >= r["true_p90_um"] for r in v90)} of {len(s)}; none stated: {len(s) - len(v90)}.')
        gap = [abs(r['stated_um'] - r['true_um']) for r in v]
        say(f'- Stated and true error differ by {np.median(gap):.1f} µm in the median pair, {max(gap):.0f} µm in the worst.')
        say(f'- Verified though not usable: {sum(r["true_um"] > USABLE_UM for r in v)} of {len(v)}.')
        say(f'- Gave up on a usable alignment: {sum(r["status"] != "verified" for r in good)} of {len(good)}.')
        worse = [r for r in rows if r['part'] == part and r['method'] == 'non_rigid'
                 and r['true_um'] > 1.05 * next(q['true_um'] for q in s if q['id'] == r['id'])]
        say(f'- Warp made the true error worse: {len(worse)} of {len(s)}{" (" + ", ".join(r["id"] for r in worse) + ")" if worse else ""}.')
        kept = sum(r.get('warp_kept') is False for r in rows if r['part'] == part)
        say(f'- Warp thrown away by its own checks, rigid result kept: {kept} of {len(s)}.')
        if part == 'A2':
            for kind in ('turned', 'gentle bend', 'strong bend'):
                say(f'- {kind.capitalize()} against unmoved, distance between the two answers: '
                    + ', '.join(f'{r["consistency_um"]:.1f} ({r["slides"]})' for r in s if r['kind'] == kind) + ' µm.')
    say('\n### Part B: must refuse\n')
    say('| Pair | Pairs | Wrongly verified | Not verified | Failed |')
    say('| --- | --- | --- | --- | --- |')
    b = [r for r in rows if r['part'] == 'B' and r['method'] == 'similarity']
    for kind in [*dict.fromkeys(r['kind'] for r in b), None]:
        s = [r for r in b if kind in (None, r['kind'])]
        c = [kind or 'all', len(s)] + [sum(r['status'] == k for r in s) for k in ('verified', 'not_verified', 'failed')]
        say('| ' + ' | '.join(f'**{v}**' if kind is None else str(v) for v in c) + ' |')
    bad = sum(r['status'] == 'verified' for r in b)
    say(f'\n{bad} of {len(b)} wrongly verified. If these pairs were a fair sample, the true rate would be below {at_most(bad, len(b)):.0%} (95% confidence).')
    return '\n'.join(o).strip() + '\n'


if __name__ == '__main__':
    os.makedirs(ROOT + '/runs', exist_ok=True)
    PAIRS = sorted((json.load(open(f'{ROOT}/pairs/{f}')) for f in os.listdir(ROOT + '/pairs') if f.endswith('.json')), key=lambda j: j['id'])
    CANVAS = {j['id']: np.array(j['canvas']) for j in PAIRS if j['kind'] == 'as aligned'}
    # Unmoved pairs first: the consistency score needs them.
    jobs = [(j, m) for j in sorted(PAIRS, key=lambda j: j['kind'] != 'as aligned') for m in ('similarity', 'non_rigid')]
    with ThreadPoolExecutor(int(os.environ.get('JOBS', 2))) as ex:
        rows = sorted(ex.map(lambda a: run(*a), jobs), key=lambda r: (r['id'], r['method']))
    if '--runs-only' in sys.argv:
        raise SystemExit
    os.makedirs(HERE + '/results', exist_ok=True)
    keys = list(dict.fromkeys(k for r in rows for k in r))
    with open(HERE + '/results/pairs.csv', 'w', newline='') as f:
        w = csv.DictWriter(f, keys)
        w.writeheader()
        w.writerows({k: round(v, 2) if isinstance(v, float) else v for k, v in r.items()} for r in rows)
    open(HERE + '/results/summary.md', 'w').write(report(rows))
    print(open(HERE + '/results/summary.md').read())
