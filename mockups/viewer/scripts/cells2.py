import numpy as np, json, base64, re
from skimage.measure import regionprops, find_contours, approximate_polygon
from scipy.ndimage import gaussian_filter
from PIL import Image
N=['Hoechst','AF1','CD31','CD45','CD68','Argo550','CD4','FOXP3','CD8a','CD45RO','CD20','PD-L1','CD3e','CD163','E-cadherin','PD-1','Ki67','Pan-CK','SMA']
C=np.load('cells.npy'); v=lambda n:C[:,1+N.index(n)]
print({n:[int(x) for x in np.percentile(v(n),[10,50,80,90,97])] for n in N})
T=np.zeros(len(C),'u1') # 0 other
g={'E-cadherin':900,'Pan-CK':800,'CD3e':700,'CD8a':420,'CD4':420,'CD20':480,'CD68':480,'CD163':560,'SMA':700}
p={k:v(k)>t for k,t in g.items()}
T[p['SMA']]=6
T[p['E-cadherin']|p['Pan-CK']]=1
imm=v('CD45')>600
nep=~(p['E-cadherin']&p['Pan-CK'])
T[(p['CD68']|p['CD163'])&nep]=5
T[p['CD20']&nep&imm]=4
T[p['CD3e']&nep]=2
T[p['CD3e']&p['CD8a']&nep]=3
print(np.bincount(T,minlength=7))
use=['Hoechst','Pan-CK','E-cadherin','CD45','CD3e','CD4','CD8a','CD20','CD68','CD163','Ki67','SMA']
m=np.load('md.npy'); X0,Y0=20400,18000
idx={int(c):i for i,c in enumerate(C[:,0])}
b64=lambda a:base64.b64encode(a.tobytes()).decode()
pos=[];ty=[];poly=[];cnt=[];ii=[]
for r in regionprops(m):
    i=idx.get(r.label)
    if i is None or r.area<12: continue
    im=np.pad(r.image,1).astype(float); c=find_contours(im,.5)
    c=max(c,key=len); q=approximate_polygon(c,.55)[:-1]
    if len(q)<4: continue
    y0,x0,_,_=r.bbox; cy,cx=r.centroid
    q=np.stack([(q[:,1]-1+x0-cx+.5)*2,(q[:,0]-1+y0-cy+.5)*2],1)
    q=np.clip(np.round(q),-127,127).astype('i1')
    pos.append((cx*2,cy*2));ty.append(T[i]);poly.append(q);cnt.append(len(q));ii.append(i)
P=np.round(np.array(pos)).astype('<u2'); print(len(P),sum(cnt),np.bincount(ty,minlength=7))
I=C[ii][:,[1+N.index(u) for u in use]]
lg=np.clip((np.log10(np.maximum(I,100))-2)/2.3*255,0,255).astype('u1')
json.dump(dict(n=len(P),origin=[X0,Y0],pos=b64(P),type=b64(np.array(ty,'u1')),count=b64(np.array(cnt,'u1')),poly=b64(np.concatenate(poly)),markers=use,log=b64(lg)),open('out/cells-region.json','w'))
rng=np.random.default_rng(1); s=rng.choice(len(C),60000,replace=False)
json.dump(dict(n=len(s),counts=np.bincount(T,minlength=7).tolist(),total=len(C),pos=b64(np.round(C[s][:,[20,21]]).astype('<u2')),type=b64(T[s])),open('out/cells-slide.json','w'))
# lymphoid aggregate outline
D=np.load('ifd.npy',mmap_mode='r'); d=gaussian_filter(np.asarray(D[N.index('CD45')])[::8,::8].astype(float),6)
cs=sorted(find_contours(np.pad(d,1),d.max()*.42),key=len)[::-1][:3]
ann=[(np.stack([(approximate_polygon(c,.8)[:,1]-1)*16+X0,(approximate_polygon(c,.8)[:,0]-1)*16+Y0],1)).round().astype(int).tolist() for c in cs]
x=open('cam.xml').read(); cam=[]
for a in re.findall(r'<Annotation .*?</Annotation>',x,re.S):
    q=np.array([(float(u),float(w)) for u,w in re.findall(r'X="([\d.,]+)" Y="([\d.,]+)"',a)])
    cam.append([re.search('PartOfGroup="(\w+)"',a)[1],approximate_polygon(q,6).round().astype(int).tolist()])
print([len(c[1]) for c in cam],[len(a) for a in ann])
json.dump(dict(cam=cam,agg=ann),open('ann.json','w'))
rj=json.load(open('rng.json')); f=lambda n,c:np.clip((np.asarray(D[N.index(n)])[::2,::2].astype(float)-rj[n][2])/(rj[n][3]-rj[n][2]),0,1)[...,None]*np.array(c)
o=sum([f('Hoechst',(.25,.35,1)),f('Pan-CK',(.2,1,.5)),f('CD45',(1,.2,.8)),f('SMA',(1,.6,.1))]); Image.fromarray((np.clip(o,0,1)*255).astype('u1')).save('reg.png')
H=np.load('hed.npy')[::2,::2]; Image.fromarray(H).save('regh.png')
