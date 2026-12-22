from net import *
from PIL import Image
t,s=levels(IF); L=s.levels[4]
names=S.get(O+'markers.csv').text.split()
print(names)
W,H=2273,3297
A=np.stack([region(IF,L.pages[i],0,0,W,H) for i in range(19)])
np.save('if4.npy',A)
t,s=levels(HE); h=region(HE,s.levels[4].pages[0],0,0,W,H); np.save('he4.npy',h)
t,s=levels(CAM); c=region(CAM,s.levels[4].pages[0],0,0,3840,3360); np.save('cam4.npy',c)
Image.fromarray(h[::3,::3]).save('he.png'); Image.fromarray(c[::4,::4]).save('cam.png')
for n,a in zip(names,A): print(n,np.percentile(a,[1,50,90,99,99.9]))
def comp(ids,cols):
    o=np.zeros((A.shape[1]//3+0,A.shape[2]//3+0,3))
    for i,c in zip(ids,cols):
        a=A[i,::3,::3][:o.shape[0],:o.shape[1]].astype(float); lo,hi=np.percentile(a,[30,99.5]); a=np.clip((a-lo)/(hi-lo),0,1)
        o+=a[...,None]*np.array(c)
    return np.clip(o*255,0,255).astype('uint8')
Image.fromarray(np.hstack([h[::3,::3][:1098,:757],comp([names.index('Hoechst'),names.index('Pan-CK'),names.index('CD45'),names.index('SMA')],[(.2,.3,1),(0,1,.4),(1,.2,.8),(1,.6,0)])[:1098,:757],np.zeros((1098,10,3),'uint8')])).save('ov.png')
