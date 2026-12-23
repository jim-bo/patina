"""Draw writing on ink-free slide overviews, to score the ink pass on slides it was not tuned on.

Run with PHI_PILOT set to a folder holding fonts/ (this test used kalam, patrick-hand,
homemade-apple, indie-flower, architects-daughter, just-another-hand, cedarville-cursive and
nothing-you-could-do, fetched as in fonts.sh), overviews/ (from `ink_eval fetch` on
crates/patina-phi/eval/ink-held-out.txt) and clean.txt (names of the overviews without ink, one
per line). Writes heldout/ (overviews with writing) and heldout-key/ (what was drawn, and where).
"""
from build import *
from concurrent.futures import ProcessPoolExecutor
clean=open(ROOT+'clean.txt').read().split()
R=random.Random(77001); R.shuffle(clean)
T=[('marker on glass',dict(want='glass')),('dark marker over tissue',dict(want='tissue',inks=['black'])),('colour marker over tissue',dict(want='tissue',inks=['red','blue','green'])),('label edge',dict(sticker=1)),('small',dict(want='glass',small=1)),('faint',dict(want='glass',inks=['faint'])),('cut off',dict(cut=1))]
N=[30,30,40,30,25,20,25]
jobs=[t for t,n in zip(T,N) for _ in range(n)]; R.shuffle(jobs); ids=identifiers(R,200); R.shuffle(ids)
def one(i):
    if os.path.exists(f'{ROOT}heldout-key/X{i:03d}.json'): return 'have'
    typ,o=jobs[i]; kind,text=ids[i]; rng=random.Random(5000+i)
    for bg in clean[i::200]:
        um=json.load(open(f'{ROOT}overviews/{bg}.json'))['um_per_px'] or 32.
        a=np.array(Image.open(f'{ROOT}overviews/{bg}.png').convert('RGB')); H,W=a.shape[:2]; ink=rng.choice(o.get('inks',['black','blue','green','red'])); h=0
        f=4  # draw at 4x and average, as a scanner's overview does
        if o.get('sticker'):
            A=a.repeat(f,0).repeat(f,1); m=sticker(A,text,um/f,rng); 
        else:
            h=rng.uniform(1.0,1.6) if o.get('small') else rng.uniform(2.2,5)
            w=writing(text,h,rng.uniform(.15,.25) if o.get('small') else rng.uniform(.35,.75),um/f,rng)
            hw=(w.shape[0]//f,w.shape[1]//f)
            if o.get('cut'):
                s=rng.choice('tblr'); q=rng.uniform(.35,.65)
                if (s in 'tb')!=(hw[1]>hw[0]): w=np.rot90(w).copy(); hw=hw[::-1]
                y={'t':-int(hw[0]*q),'b':H-int(hw[0]*(1-q))}.get(s); x={'l':-int(hw[1]*q),'r':W-int(hw[1]*(1-q))}.get(s)
                if y is None: y=rng.randrange(max(1,H-hw[0]))
                if x is None: x=rng.randrange(max(1,W-hw[1]))
            else:
                q=place(tissue(a,8),hw,o['want'],rng,8)
                if q is None: continue
                y,x=q
            A=a.repeat(f,0).repeat(f,1); m=put_ink(A,w,y*f,x*f,ink)
        if m.sum()<50: continue
        h4,w4=H*f,W*f; B=A.reshape(H,f,W,f,3).mean((1,3)).round().astype(np.uint8); M=m.reshape(H,f,W,f).mean((1,3))>.4
        n=f'X{i:03d}'; Image.fromarray(B).save(f'{ROOT}heldout/{n}.png'); Image.fromarray(M).save(f'{ROOT}heldout-key/{n}.png'); json.dump({'um_per_px':um},open(f'{ROOT}heldout/{n}.json','w'))
        json.dump(dict(id=n,type=typ,ink=ink if h else 'label',h=round(h,1),kind=kind,bg=bg),open(f'{ROOT}heldout-key/{n}.json','w')); return typ
    return None
if __name__=='__main__':
    os.makedirs(ROOT+'heldout-key',exist_ok=True); os.makedirs(ROOT+'heldout',exist_ok=True)
    with ProcessPoolExecutor(4) as ex: r=list(ex.map(one,range(200)))
    from collections import Counter; print(Counter(r))
