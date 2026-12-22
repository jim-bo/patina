"""Is any planted ink still visible in the blacked-out copies, at any zoom level or in any channel?"""
import csv, json, numpy as np, tifffile, os
from concurrent.futures import ThreadPoolExecutor
from PIL import Image
D=os.environ.get('PHI_PILOT','/tmp/phi-pilot')+'/'; Image.MAX_IMAGE_PIXELS=None
J={j['dst']:j for j in map(json.loads,open(D+'copies.jsonl'))}; out=[]
def one(d):
    j=J[d]; b=os.path.basename(d); kind,s=b.split('-',1); r=dict(slide=s,boxes={'key':'from the answer key','own':"Patina's own boxes"}[kind])
    if not j['ok']: return r|dict(copy='refused',error=j['error'])
    m=np.asarray(Image.open(f"{D}key/{s.split('.')[0]}.png"))>0; worst=0; n=0
    with tifffile.TiffFile(d) as t:
        S=t.series[0]; L=S.levels if len(S.levels)>1 else [t.series[i] for i in range(len(t.series))]
        for l in L:
            a=l.asarray()
            if a.ndim==3 and a.shape[-1]==3: vis=a.max(2)>12
            else: vis=(a.reshape((-1,)+a.shape[-2:])>0).any(0)
            h,w=vis.shape; k=m.shape[1]/w
            if abs(m.shape[0]/k-h)>3: continue
            yy=np.minimum(((np.arange(h)+.5)*k).astype(int),m.shape[0]-1); xx=np.minimum(((np.arange(w)+.5)*k).astype(int),m.shape[1]-1)
            q=m[np.ix_(yy,xx)]; n+=1
            if q.sum(): worst=max(worst,float((vis&q).sum()/q.sum()))
    rep=j['report']; return r|dict(copy='made',levels=n,ink_left_percent=round(100*worst,2),tiles_redacted=rep['tiles_redacted'],error='')
if __name__=='__main__':
    with ThreadPoolExecutor(2) as ex: R=list(ex.map(one,J))
    F=list(dict.fromkeys(k for r in R for k in r))
    with open(D+'blackout-results.csv','w',newline='') as f: w=csv.DictWriter(f,F); w.writeheader(); w.writerows(R)
    for r in R: print(r['boxes'][:8],r['slide'][:8],r['copy'],r.get('levels'),r.get('ink_left_percent'),r['error'])
