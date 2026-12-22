# Channel histograms in square-root space, which is how the sliders move.
import json,sys,numpy as np
N=['Hoechst','AF1','CD31','CD45','CD68','Argo550','CD4','FOXP3','CD8a','CD45RO','CD20','PD-L1','CD3e','CD163','E-cadherin','PD-1','Ki67','Pan-CK','SMA']
f=sys.argv[1]; j=json.load(open(f)); D=np.load('ifd.npy',mmap_mode='r')
for n,r in j['ranges'].items():
    d=np.asarray(D[N.index(n)])[::3,::3].astype('f4'); t=np.sqrt(np.clip((d-r[0])/(r[1]-r[0]),0,1))
    h=np.histogram(t[t>0],bins=48,range=(0,1))[0].astype(float); h=np.minimum(h,np.sort(h)[-3])**.6; r[4]=(h/h.max()*100).astype(int).tolist()
json.dump(j,open(f,'w'))
