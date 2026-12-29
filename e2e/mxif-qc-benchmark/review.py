"""python review.py make OUT.html     A page of areas for a person who knows these images to judge.
python review.py score ANSWERS.csv   How the answers compare with the outlines and the methods.

The page holds, in mixed order and without saying which is which: outlined areas,
plain areas that a method flagged, and plain areas that none did. No drawn faults.
"""
import base64, csv, io, json, sys
import numpy as np
from PIL import Image
from remote import BANDS, HERE, ROOT, SLIDES

CHOICES = ["Nothing wrong", "Fold or doubled tissue", "Out of focus", "Glowing debris or fibre", "Torn or lost tissue", "Stain problem", "Other fault", "Can't tell"]
SHOW = [0, 7, 2, 3]
MOST = {"outlined": 60, "flagged": 20, "plain": 20}


def flagged():
    """(slide, area) of untouched areas that the rules or QUALIFAI flag"""
    return {(s, a): by for s, a, by in json.load(open(f"{ROOT}/flagged.json"))}


def picks():
    rng, by = np.random.default_rng(1), flagged()
    groups = {k: [] for k in MOST}
    for s in SLIDES:
        for i, a in enumerate(json.loads(str(np.load(f"{ROOT}/{s['slide']}.npz")["areas"]))):
            k = (s["slide"], i)
            groups["outlined" if a["kind"] == "outlined" else "flagged" if k in by else "plain"].append(k)
    got = [(g, *v[j]) for g, v in groups.items() for j in rng.permutation(len(v))[: MOST[g]]]
    return [dict(n=n + 1, group=got[j][0], slide=got[j][1], area=got[j][2], by=by.get(got[j][1:], [])) for n, j in enumerate(rng.permutation(len(got)))]


def picture(px, lv):
    row = []
    for b in SHOW:
        x = np.clip((px[b].astype("f4") - lv[b]["glass"]) / lv[b]["bright"] / 1.2, 0, 1) ** 0.6 * 255
        row.append(np.asarray(Image.fromarray(x.astype("u1")).resize((360, 360), Image.LANCZOS)))
        row.append(np.full((360, 6), 255, "u1"))
    f = io.BytesIO()
    Image.fromarray(np.concatenate(row[:-1], 1)).save(f, "JPEG", quality=70)
    return base64.b64encode(f.getvalue()).decode()


def make(out):
    todo, cards, z = picks(), [], {}
    for t in todo:
        s = t["slide"]
        if s not in z:
            z[s] = np.load(f"{ROOT}/{s}.npz")["px"], json.load(open(f"{ROOT}/{s}_levels.json"))
        img = picture(z[s][0][t["area"]], z[s][1])
        opts = "".join(f'<label><input type="radio" name="a{t["n"]}" value="{c}"> {c}</label>' for c in CHOICES)
        cards.append(f'<section id="s{t["n"]}"><h2>Area {t["n"]} of {len(todo)}</h2><div class="v"><img loading="lazy" alt="Area {t["n"]} in four bands" src="data:image/jpeg;base64,{img}"></div><div class="o">{opts}</div></section>')
    names = ", ".join(BANDS[b] for b in SHOW)
    page = open(f"{HERE}/review.html").read()
    page = page.replace("{{CARDS}}", "\n".join(cards)).replace("{{BANDS}}", names).replace("{{COUNT}}", str(len(todo)))
    open(out, "w").write(page)
    print(len(todo), "areas,", round(len(page) / 1e6, 1), "MB")


def score(path):
    key = {t["n"]: t for t in picks()}
    tally = {}
    for r in csv.DictReader(open(path)):
        g = key[int(r["area"])]["group"]
        tally.setdefault(g, {}).setdefault(r["answer"], 0)
        tally[g][r["answer"]] += 1
    for g, v in tally.items():
        print(g, dict(sorted(v.items(), key=lambda x: -x[1])))


if __name__ == "__main__":
    {"make": make, "score": score}[sys.argv[1]](sys.argv[2])
