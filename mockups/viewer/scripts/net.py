import requests, io, threading
from concurrent.futures import ThreadPoolExecutor
import tifffile, numpy as np
S=requests.Session()
a=requests.adapters.HTTPAdapter(pool_maxsize=24,max_retries=4); S.mount('https://',a)
def rng(url,o,n):
    r=S.get(url,headers={'Range':f'bytes={o}-{o+n-1}'},timeout=60); r.raise_for_status(); return r.content
class F(io.RawIOBase):
    B=1<<18
    def __init__(s,url):
        s.u=url;s.p=0;s.c={};s.n=int(S.head(url,timeout=30).headers['content-length'])
    def seekable(s):return True
    def readable(s):return True
    def tell(s):return s.p
    def seek(s,o,w=0): s.p=o if w==0 else s.p+o if w==1 else s.n+o; return s.p
    def read(s,n=-1):
        if n<0:n=s.n-s.p
        out=b''
        while n>0 and s.p<s.n:
            b=s.p//s.B
            if b not in s.c: s.c[b]=rng(s.u,b*s.B,min(s.B,s.n-b*s.B))
            o=s.p-b*s.B; d=s.c[b][o:o+n]; out+=d; s.p+=len(d); n-=len(d)
        return out
    def readinto(s,b): d=s.read(len(b)); b[:len(d)]=d; return len(d)
def region(url,page,x,y,w,h):
    tw,th=page.tilewidth,page.tilelength; W=page.imagewidth
    nx=(W+tw-1)//tw; spp=page.samplesperpixel
    out=np.zeros((h,w)+((spp,) if spp>1 else ()),page.dtype)
    jobs=[(tx,ty) for ty in range(y//th,(y+h-1)//th+1) for tx in range(x//tw,(x+w-1)//tw+1) if tx<nx]
    def go(t):
        tx,ty=t;i=ty*nx+tx
        if i>=len(page.dataoffsets) or not page.databytecounts[i]: return
        d=rng(url,page.dataoffsets[i],page.databytecounts[i])
        a=page.decode(d,i,jpegtables=page.jpegtables)[0]
        if a is None:return
        a=np.squeeze(a); return tx,ty,a
    with ThreadPoolExecutor(20) as ex:
        for r in ex.map(go,jobs):
            if r is None: continue
            tx,ty,a=r; X=tx*tw-x;Y=ty*th-y
            x0,y0=max(0,X),max(0,Y);x1,y1=min(w,X+a.shape[1]),min(h,Y+a.shape[0])
            if x1>x0 and y1>y0: out[y0:y1,x0:x1]=a[y0-Y:y1-Y,x0-X:x1-X]
    return out
O='https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC33_01/'
IF=O+'P37_S76_01_A24_C59qX_E15_20220302_235136_561323-zlib.ome.tiff'
HE=O+'19510_C33_US_SCAN_OR_001__160715-2-registered.ome.tif'
MASK=O+'P37_S76_01-CRC33_01-mask.ome.tif'
CAM='https://camelyon-dataset.s3.amazonaws.com/CAMELYON16/images/tumor_091.tif'
def levels(url):
    t=tifffile.TiffFile(F(url)); s=t.series[0]; return t,s
