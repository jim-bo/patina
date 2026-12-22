from net import *
X,Y,W,H=20400,18000,5120,6400
t,s=levels(IF); L=s.levels[1]
A=np.stack([region(IF,L.pages[i],X//2,Y//2,W//2,H//2) for i in range(19)]); np.save('ifd.npy',A)
t,s=levels(HE); np.save('hed.npy',region(HE,s.levels[1].pages[0],X//2,Y//2,W//2,H//2))
t,s=levels(MASK); np.save('md.npy',region(MASK,s.levels[1].pages[0],X//2,Y//2,W//2,H//2))
t,s=levels(CAM); np.save('camd.npy',region(CAM,s.levels[2].pages[0],8000,7168,4096,2816))
