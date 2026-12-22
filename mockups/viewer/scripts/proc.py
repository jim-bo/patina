import numpy as np, csv, json, base64
from PIL import Image
from concurrent.futures import ThreadPoolExecutor
N=['Hoechst','AF1','CD31','CD45','CD68','Argo550','CD4','FOXP3','CD8a','CD45RO','CD20','PD-L1','CD3e','CD163','E-cadherin','PD-1','Ki67','Pan-CK','SMA']
use=['Hoechst','Pan-CK','E-cadherin','CD45','CD3e','CD4','CD8a','CD20','CD68','CD163','Ki67','SMA']
W=np.load('if4.npy',mmap_mode='r'); D=np.load('ifd.npy',mmap_mode='r')
rngs={}
def do(n):
    i=N.index(n); w=np.asarray(W[i]).astype('f4'); d=np.asarray(D[i]).astype('f4')
    lo=float(np.percentile(d,2)); hi=float(np.percentile(d[::2,::2],99.93))
    lo=min(lo,200)
    f=lambda a:(np.sqrt(np.clip((a-lo)/(hi-lo),0,1))*255+.5).astype('uint8')
    w8=f(w)
    if n in('Pan-CK','SMA','E-cadherin','CD45','Hoechst') or True:
        # blank padding tiles at the slide's top right hold a flat field, not tissue
        w8[0:243,1195:]=0; w8[243:712,2150:]=0
    Image.fromarray(w8).save(f'out/if-{n}.webp',quality=62,method=4)
    Image.fromarray(f(d)).save(f'out/ifd-{n}.webp',quality=62,method=4)
    s=np.percentile(d[::2,::2],[20,60,99.5])
    h=np.histogram(d[::2,::2],bins=48,range=(lo,hi))[0]; h=np.log1p(h); h=(h/h.max()*100).astype(int).tolist()
    return n,[round(lo),round(hi),int(s[1]),int(s[2]),h]
with ThreadPoolExecutor(4) as ex: rngs=dict(ex.map(do,use))
json.dump(rngs,open('rng.json','w')); print({k:v[:4] for k,v in rngs.items()})
sv=lambda a,n,q=72:Image.fromarray(a).save(f'out/{n}.webp',quality=q,method=4)
h=np.load('he4.npy');sv(h,'he');sv(np.load('hed.npy'),'hed',66)
c=np.load('cam4.npy');Image.fromarray(c).resize((1920,1680),Image.LANCZOS).save('out/cam.webp',quality=75);sv(np.load('camd.npy'),'camd',66)
