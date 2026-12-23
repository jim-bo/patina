"""Pick the source slides, at random within each group, and write sources.json.

Everything comes from the NCI Imaging Data Commons under CC BY 4.0. Needs the
two tables of `idc-index-data` 26.0.0 (idc_index.parquet, sm_index.parquet):
    python choose.py idc_index.parquet sm_index.parquet
"""
import json, os, sys
import pandas as pd

HERE = os.path.dirname(os.path.abspath(__file__))
SEED = 20261223
ORGAN = 'primaryAnatomicStructure_CodeMeaning'
TUMOUR = 'primaryAnatomicStructureModifier_CodeMeaning'

d = pd.read_parquet(sys.argv[1])
d = d[d.Modality == 'SM'].merge(pd.read_parquet(sys.argv[2]), on='SeriesInstanceUID')
d = d[d.license_short_name == 'CC BY 4.0']
mm = d.min_PixelSpacing_2sf.astype(float)
w, h = d.max_TotalPixelMatrixColumns * mm, d.max_TotalPixelMatrixRows * mm
ok = (w.between(5, 32) & h.between(5, 32)) | (d.collection_id == 'htan_hms')
d = d[ok].sample(frac=1, random_state=SEED)  # one shuffled order for every pick
used, out = set(), []


def take(rows, group, n=1):
    """The next n slides from people not used yet."""
    got = []
    for r in rows.itertuples():
        if r.PatientID in used:
            continue
        used.add(r.PatientID)
        got.append(dict(id=f'{group}-{len([o for o in out if o["group"] == group]) + 1:02d}', group=group,
                        collection=r.collection_id, slide=r.ContainerIdentifier, case=r.PatientID,
                        organ=getattr(r, ORGAN), series=r.crdc_series_uuid, licence=r.license_short_name))
        out.append(got[-1])
        if len(got) == n:
            return got
    raise SystemExit(f'not enough slides for {group}')


gtex = d[(d.collection_id == 'gtex') & d.SeriesDescription.eq('PG PE HE')]
def organ(name): return gtex[gtex[ORGAN] == name]
def tumour(c): return d[(d.collection_id == c) & (d[TUMOUR] == 'Neoplasm, Primary')]


# 35 H&E slides to move, bend, tear or recolour: 21 normal, 14 tumour.
for name in ('Transverse colon', 'Sigmoid colon', 'Ileum', 'Stomach', 'Esophageal mucous membrane', 'Skin of lower leg',
             'Renal cortex', 'Prostate', 'Thyroid', 'Lung', 'Liver', 'Pancreas', 'Spleen', 'Breast', 'Testis', 'Ovary',
             'Uterus', 'Tibial artery', 'Skeletal muscle', 'Heart', 'Cerebellum'):
    take(organ(name), 'he')
for c in ('cptac_coad', 'cptac_ucec', 'cptac_luad', 'cptac_pda', 'cptac_ov', 'cptac_brca', 'cptac_hnscc'):
    take(tumour(c), 'he', 2)
# 5 multiplex slides for the same tests, 4 more to set against someone else's H&E.
take(d[d.collection_id == 'htan_hms'], 'mx', 9)
take(tumour('cptac_coad'), 'colon', 4)
# Same organ, two people: 6 normal and 6 tumour pairs.
for name in ('Transverse colon', 'Prostate', 'Renal cortex', 'Skin of lower leg', 'Esophageal mucous membrane', 'Lung'):
    take(organ(name), 'people', 2)
for c in ('cptac_coad', 'cptac_ucec', 'cptac_luad', 'cptac_pda', 'cptac_ov', 'cptac_hnscc'):
    take(tumour(c), 'people', 2)
# One donor, two samples. The two skin sites and the two colon sites look most alike.
for a, b in [('Skin of lower leg', 'Skin of suprapubic region')] * 3 + [('Transverse colon', 'Sigmoid colon')] * 3 + \
            [('Tibial artery', 'Aorta'), ('Renal cortex', 'Renal medulla')]:
    both = set(organ(a).PatientID) & set(organ(b).PatientID)
    first = take(organ(a)[organ(a).PatientID.isin(both)], 'donor')[0]
    used.discard(first['case'])
    take(organ(b)[organ(b).PatientID == first['case']], 'donor')

with open(os.path.join(HERE, 'sources.json'), 'w') as f:
    f.write('[\n' + ',\n'.join(' ' + json.dumps(o) for o in out) + '\n]\n')
print(len(out), 'slides from', len(used), 'people')
