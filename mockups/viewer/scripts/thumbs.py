import json,numpy as np
from PIL import Image
o='out/'
Image.open(o+'he.webp').resize((379,550),1).save(o+'thumb-he.webp',quality=80)
Image.open(o+'cam.webp').resize((500,438),1).save(o+'thumb-cam.webp',quality=80)
r=json.load(open('rng.json'))
def f(n,c):
    a=np.asarray(Image.open(o+f'if-{n}.webp').convert('L').resize((379,550),1)).astype(float)/255; lo,hi,s,e,_=r[n]
    return np.clip((a*a*(hi-lo)+lo-s)/((e-s)*.6),0,1)[...,None]*np.array(c)
x=f('Hoechst',(.25,.35,1))+f('Pan-CK',(.2,1,.5))+f('CD45',(1,.2,.8))+f('SMA',(1,.6,.1))
Image.fromarray((np.clip(x,0,1)*255).astype('u1')).save(o+'thumb-if.webp',quality=80)
a=json.load(open('ann.json')); P=lambda pts:[[round(20400+x*5.3333),round(18000+y*5.3333)] for x,y in pts]
def simp(q): return q if q[0]!=q[-1] else q[:-1]
ann={'orion':[
 dict(name='Dilated gland',cls='Tumor',pts=P([(188,500),(200,455),(235,415),(275,392),(330,395),(400,410),(470,430),(520,462),(543,500),(520,540),(480,565),(410,585),(340,598),(270,600),(215,575),(193,540)])),
 dict(name='Immune aggregate, lower',cls='Immune cells',pts=simp(a['agg'][0])),
 dict(name='Immune aggregate, upper',cls='Immune cells',pts=simp(a['agg'][1])),
 dict(name='Branching glands',cls='Tumor',pts=P([(318,850),(370,775),(480,735),(600,722),(700,720),(745,775),(768,835),(740,880),(640,965),(540,1040),(440,1065),(340,1050),(290,985),(292,915)])),
 dict(name='Normal crypts',cls='Normal',pts=P([(4,4),(425,4),(425,330),(4,330)]))],
 'cam':[dict(name=('Exclusion' if c=='Exclusion' else f'Metastasis {i+1}'),cls='Tumor' if c=='Tumor' else 'Exclusion',pts=simp(p)) for i,(c,p) in enumerate(a['cam'])]}
json.dump(dict(ranges=r,annotations=ann),open(o+'slides.json','w'))
