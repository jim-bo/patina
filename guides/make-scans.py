"""Make the scan the anatomy demos open (guides/slides/abdomen-ct.zip).

    pip install numpy pydicom
    python guides/make-scans.py FOLDER_WITH_THE_SERIES [OUTLINES.dcm]

The series is StageII-Colorectal-CT-001, venous phase (CC BY 4.0), from the
NCI Imaging Data Commons: b0347222-725b-4b1d-92fe-9462cba1e43b, which
`patina catalog` or the slice viewer downloads. Each slice is halved to
256 x 256, and only what the slice viewer and the outlines need is kept.

A demo does not run the network, a 205 MB download: OUTLINES.dcm is what it
drew on this very scan. So run this once without it, then

    unzip guides/slides/abdomen-ct.zip -d SCAN
    patina anatomy SCAN --out OUTLINES.dcm

and run it again with it. See guides/slides/README.md.
"""

import hashlib
import io
import sys
import zipfile
from pathlib import Path

import numpy as np
import pydicom
from pydicom.dataset import FileDataset, FileMetaDataset
from pydicom.uid import ExplicitVRLittleEndian, generate_uid

OUT = Path(__file__).parent / "slides" / "abdomen-ct.zip"
KEEP = """SOPClassUID Modality Manufacturer SeriesDescription BodyPartExamined PatientID
SeriesNumber InstanceNumber PatientPosition SliceThickness ImagePositionPatient
ImageOrientationPatient RescaleIntercept RescaleSlope WindowCenter WindowWidth""".split()


def halved(d):
    hu = d.pixel_array.astype(np.int32)
    small = hu.reshape(hu.shape[0] // 2, 2, hu.shape[1] // 2, 2).sum(axis=(1, 3))
    return ((small + 2) // 4).astype(np.int16)


def slice_of(d):
    meta = FileMetaDataset()
    meta.TransferSyntaxUID = ExplicitVRLittleEndian
    meta.MediaStorageSOPClassUID = d.SOPClassUID
    out = FileDataset(None, {}, file_meta=meta, preamble=b"\0" * 128)
    for k in KEEP:
        if k in d:
            setattr(out, k, d[k].value)
    # A changed image is another image: UIDs of its own, the same every time.
    for k in ("StudyInstanceUID", "SeriesInstanceUID", "FrameOfReferenceUID", "SOPInstanceUID"):
        setattr(out, k, generate_uid(entropy_srcs=["patina demo", str(d[k].value)]))
    meta.MediaStorageSOPInstanceUID = out.SOPInstanceUID
    out.PatientName = d.PatientID
    out.ImageType = ["DERIVED", "SECONDARY", "AXIAL"]
    out.DerivationDescription = "Halved to 256 x 256 for Patina's guided demos"
    dy, dx = (float(v) for v in d.PixelSpacing)
    out.PixelSpacing = [dy * 2, dx * 2]
    # The first pixel's centre moves by half a pixel.
    o = np.array(d.ImageOrientationPatient, float)
    at = np.array(d.ImagePositionPatient, float) + o[:3] * dx / 2 + o[3:] * dy / 2
    out.ImagePositionPatient = [f"{v:.6g}" for v in at]
    small = halved(d)
    out.Rows, out.Columns = small.shape
    out.SamplesPerPixel, out.PhotometricInterpretation = 1, "MONOCHROME2"
    out.BitsAllocated, out.BitsStored, out.HighBit, out.PixelRepresentation = 16, 16, 15, 1
    out.PixelData = small.astype("<i2").tobytes()
    out["PixelData"].VR = "OW"
    buf = io.BytesIO()
    out.save_as(buf, enforce_file_format=True)
    return buf.getvalue()


def main():
    slices = [pydicom.dcmread(p) for p in Path(sys.argv[1]).rglob("*.dcm")]
    slices = [d for d in slices if d.Modality == "CT"]
    slices.sort(key=lambda d: float(d.ImagePositionPatient[2]))
    files = {f"scan/{i + 1:03}.dcm": slice_of(d) for i, d in enumerate(slices)}
    if len(sys.argv) > 2:
        files["outlines.dcm"] = Path(sys.argv[2]).read_bytes()
    with zipfile.ZipFile(OUT, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for name, data in files.items():
            z.writestr(zipfile.ZipInfo(name, (2026, 1, 1, 0, 0, 0)), data, zipfile.ZIP_DEFLATED, 9)
    data = OUT.read_bytes()
    print(f'name = "{OUT.name}"\nsize = {len(data)}\nsha256 = "{hashlib.sha256(data).hexdigest()}"')


main()
