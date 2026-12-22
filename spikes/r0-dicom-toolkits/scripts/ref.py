# Reference decode with pydicom. Also writes JPEG 2000 and JPEG-LS lossless copies of the
# explicit (signed) series and of 30 slices of the jpeg-lossless (unsigned) series.
# Usage: python ref.py <data-dir> <reference.json>
import sys, os, json, hashlib, glob, numpy as np, pydicom
from pydicom.uid import JPEG2000Lossless, JPEGLSLossless
D=sys.argv[1]
for src,dst,ts,n in [('explicit','j2k-lossless',JPEG2000Lossless,None),('explicit','jpegls-lossless',JPEGLSLossless,None),
                     ('jpeg-lossless','j2k-unsigned',JPEG2000Lossless,30),('jpeg-lossless','jpegls-unsigned',JPEGLSLossless,30)]:
    os.makedirs(f'{D}/{dst}',exist_ok=True)
    for f in sorted(glob.glob(f'{D}/{src}/*.dcm'))[:n]:
        ds=pydicom.dcmread(f); ds.compress(ts); ds.save_as(f'{D}/{dst}/'+os.path.basename(f), enforce_file_format=True)
out={}
for s in sorted(os.listdir(D)):
    items=[]
    for f in sorted(glob.glob(f'{D}/{s}/*.dcm')):
        ds=pydicom.dcmread(f)
        a=ds.pixel_array  # stored values, no rescale
        items.append(dict(file=os.path.basename(f), ts=str(ds.file_meta.TransferSyntaxUID), rows=int(ds.Rows), cols=int(ds.Columns), bits=int(ds.BitsAllocated), signed=int(ds.PixelRepresentation),
          sha=hashlib.sha256(np.ascontiguousarray(a.astype('<i4')).tobytes()).hexdigest(), z=float(ds.ImagePositionPatient[2]) if 'ImagePositionPatient' in ds else None,
          slope=float(getattr(ds,'RescaleSlope',1)), intercept=float(getattr(ds,'RescaleIntercept',0))))
    out[s]=items; print(s,len(items),items[0]['ts'],items[0]['rows'],items[0]['cols'],items[0]['bits'],items[0]['signed'])
json.dump(out,open(sys.argv[2],'w'),indent=0)
