#!/usr/bin/env python3
"""Fetch the lung CT that the Image Biomarker Standardisation Initiative (IBSI)
has reference values for, and write it as crates/patina-radiomics/tests/ibsi.rs
reads it.

    pip install numpy scipy
    python3 scripts/ibsi-phantoms.py FOLDER
    PATINA_IBSI=FOLDER cargo test --release -p patina-radiomics -- --include-ignored

The scan is by Philippe Lambin (doi:10.17195/candat.2016.08.1), CC BY-NC 3.0:
for checking only, so it is not kept in this repository.
"""

import gzip
import os
import struct
import sys
import urllib.request

import numpy as np
from scipy.ndimage import map_coordinates

BASE = (
    "https://raw.githubusercontent.com/theibsi/data_sets/master/"
    "ibsi_1_ct_radiomics_phantom/nifti/"
)


def fetch(name):
    """A NIfTI-1 file as (slices, rows, columns) and its spacing (x, y, z)."""
    with urllib.request.urlopen(BASE + name) as r:
        b = gzip.decompress(r.read())
    dims = struct.unpack("<8h", b[40:56])
    kind = struct.unpack("<h", b[70:72])[0]
    spacing = struct.unpack("<8f", b[76:108])[1:4]
    start = int(struct.unpack("<f", b[108:112])[0])
    dtype = {2: "u1", 4: "<i2", 8: "<i4", 16: "<f4", 64: "<f8", 512: "<u2"}[kind]
    data = np.frombuffer(b[start:], dtype, count=np.prod(dims[1:4]))
    return data.reshape(dims[3], dims[2], dims[1]).astype(float), spacing


def resample(a, spacing, mm, order):
    """To cubes of `mm`, the grids sharing their centre."""
    axes = []
    for n, s in zip(a.shape, spacing[::-1]):
        m = int(np.ceil(n * s / mm - 1e-6))
        axes.append((0.5 * ((n - 1) * s - (m - 1) * mm) + np.arange(m) * mm) / s)
    grid = np.meshgrid(*axes, indexing="ij")
    return map_coordinates(a, grid, order=order, mode="nearest")


def write(path, values, mask, spacing):
    with open(path, "wb") as f:
        f.write(struct.pack("<3I3f", *values.shape[::-1], *spacing))
        f.write(values.astype("<f4").tobytes())
        f.write(mask.astype("u1").tobytes())


def main():
    folder = sys.argv[1]
    os.makedirs(folder, exist_ok=True)
    image, spacing = fetch("image/phantom.nii.gz")
    mask, _ = fetch("mask/mask.nii.gz")
    image, mask = np.round(image), np.round(mask)
    write(os.path.join(folder, "ct.bin"), image, mask, spacing)
    # IBSI 2's filters in 3D are for 1 mm voxels by cubic spline, which
    # Patina doesn't do itself.
    fine = np.round(resample(image, spacing, 1.0, 3))
    inside = resample(mask, spacing, 1.0, 1) >= 0.5
    write(os.path.join(folder, "ct-1mm.bin"), fine, inside, (1.0, 1.0, 1.0))


if __name__ == "__main__":
    main()
