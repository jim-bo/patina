# R0 spike: DICOM-rs vs dicom-toolkit-rs on real CT

This is the first step of the radiology plan (R0). It answers one question: which Rust DICOM
library should Patina build on? The spike reads real CT series with both libraries. It checks
that the decoded pixels match a pydicom reference bit for bit, that the slice positions agree,
how fast each library is, and whether it builds for the web (`wasm32-unknown-unknown`).

It is a standalone crate with its own `[workspace]`, so it does not touch the Patina build.

## Data

Four public CT series from the NCI Imaging Data Commons (`idc-open-data` bucket, CC BY 4.0),
plus four lossless copies made by pydicom to cover the codecs IDC series rarely use.

| Name | Source (IDC series folder) | Slices | Transfer syntax | Notes |
|---|---|---|---|---|
| explicit | covid_19_ny_sbu `fa7bc19c-888d-4a19-8726-a20e44324a23` | 102 | Explicit VR LE | 512², signed, intercept −1024 |
| implicit | cptac_luad `bbe49be1-458a-48a1-bdce-6bd0d9f8bd53` | 60 | Implicit VR LE | 416×320 |
| jpeg-lossless | nlst `9a214e6a-3c29-459a-9e2e-201ca592ed8c` | 118 | JPEG Lossless SV1 | unsigned |
| jpeg-extended | nlst `55a1d9a2-3514-44f4-bc66-0d7f36cbc53f` | 147 | JPEG Extended, 12-bit lossy | |
| j2k-lossless | explicit, recompressed | 102 | JPEG 2000 lossless | signed |
| jpegls-lossless | explicit, recompressed | 102 | JPEG-LS lossless (CharLS) | signed |
| j2k-unsigned | first 30 of jpeg-lossless | 30 | JPEG 2000 lossless | unsigned |
| jpegls-unsigned | first 30 of jpeg-lossless | 30 | JPEG-LS lossless (CharLS) | unsigned |

No data is committed. To recreate it:

```sh
mkdir data && (cd data && python3 ../scripts/fetch.py)
# needs pydicom, numpy, pylibjpeg, pylibjpeg-openjpeg, pyjpegls
python3 scripts/ref.py data reference.json
```

## Method

For each slice the spike decodes the stored values (no rescale), masks and sign-extends them to
Bits Stored, and hashes them as little-endian `i32`. The hash is compared with pydicom's. It also
compares Image Position Patient z. Time is wall clock per slice for open + decode, single
thread, release build, on the cloud container (4 slow cores), so compare the two columns with
each other rather than with a workstation.

```sh
cargo run --release -- data reference.json both          # DICOM-rs default (pure Rust) + toolkit
cargo run --release --features dicomrs-c-codecs -- data reference.json dicomrs
R0_DUMP_DIR=dump cargo run --release -- data reference.json toolkit   # dump mismatching slices
```

Versions: `dicom-object`/`dicom-pixeldata` 0.10 (DICOM-rs 0.10.1), `dicom-toolkit-*` 0.5.0.

## Results

Times are ms per slice. "exact" means every slice matched pydicom bit for bit and every z agreed.

| Series | DICOM-rs, pure Rust | DICOM-rs + C codecs | dicom-toolkit-rs |
|---|---|---|---|
| explicit | exact, 2.3 | exact, 2.1 | exact, 1.5 |
| implicit | exact, 1.2 | exact, 0.9 | exact, 0.8 |
| jpeg-lossless | exact, 5.5 | exact, 5.9 | exact, 4.6 |
| jpeg-extended (12-bit) | fails: `SamplePrecision(12)` | fails: same | fails: same limit |
| j2k-lossless, signed | not supported | exact, 21.3 | **wrong pixels** on all 102 (offset −32768), 35.8 |
| j2k-unsigned | not supported | exact, 28.0 | exact, 45.3 |
| jpegls-lossless, signed | not supported | exact, 5.1 | fails: "run length exceeds line width" |
| jpegls-unsigned | not supported | exact, 5.9 | fails: "unexpected end of bitstream" |

Where decoding succeeded, slice positions agreed in every case.

### WebAssembly (`wasm32-unknown-unknown`)

| Build | Result |
|---|---|
| DICOM-rs, `native` features (pure Rust) | builds |
| DICOM-rs + `openjpeg-sys` | fails: C headers (`assert.h`) not found |
| DICOM-rs + `charls` | fails: `charls-sys` C++ build |
| dicom-toolkit-rs (data + codec + image) | builds once `uuid` gets `js` and `getrandom` gets `wasm_js` (plus `--cfg getrandom_backend="wasm_js"`) |

## What this means

1. **Use DICOM-rs as the base.** It decoded everything it claims to support exactly, and with the
   C codecs on it decoded every lossless series. dicom-toolkit-rs is a little faster on
   uncompressed data, but it silently returned wrong pixels for signed JPEG 2000. A silent
   wrong-value bug in CT (Hounsfield units off by 32768) is the worst kind of failure for us.
2. **Desktop and server turn the C codecs on** (`charls`, `openjpeg-sys`). Their build already
   works on Mac and Linux CI.
3. **The web build cannot decode JPEG 2000 or JPEG-LS today.** Either the server transcodes to
   an uncompressed or JPEG Lossless syntax on the way out (DICOMweb lets the client ask for a
   transfer syntax), or we wait for a pure-Rust J2K path. Transcoding on the server is the
   simple choice and fits the "server next to storage" idea.
4. **12-bit lossy JPEG (JPEG Extended) works in neither library.** Older scanners and NLST use
   it. It needs a decoder with 12-bit support (for example a libjpeg-turbo binding on desktop,
   or transcoding on import). Not tested: DICOM-rs's GDCM feature.
5. **Report upstream:** the dicom-toolkit-rs signed JPEG 2000 offset and both JPEG-LS failures,
   with these files as reproducers.

Not covered here: multi-frame (enhanced CT/MR), RLE, HTJ2K, deflate, color ultrasound, writing
SEG or SR, and networking (DIMSE). Those belong to later R steps.
