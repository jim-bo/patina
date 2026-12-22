# The DICOM archive (in progress)

Patina is getting its own DICOM archive for radiology (and later DICOM
whole-slide images), so a server needs no second program. It is being built
in steps; see the radiology plan. Orthanc stays supported as a backup.

| Step | What | State |
|---|---|---|
| S1 | Store files, index them, find, retrieve, delete (`patina-dicom-store`) | Done |
| S2 | DICOMweb upload (STOW) and retrieve (WADO) in patina-server | Next |
| S3 | DICOMweb search (QIDO) | Planned |
| S4 | Conformance: OHIF and 3D Slicer open studies from it | Planned |
| S5 | Pulling from a hospital PACS (DIMSE) | Later |

## How it stores

`NativeStore` keeps each instance as the Part 10 file it arrived as, under
`<root>/studies/<study UID>/<series UID>/<SOP instance UID>.dcm`, and indexes
patients, studies, series and instances in SQLite (`<root>/index.db`).
Sending the same bytes again changes nothing; sending the same SOP Instance
UID with other bytes replaces the file. UIDs become file names, so anything
but digits and dots is refused.

Both stores implement the `DicomStore` trait: `NativeStore` and
`OrthancStore` (an Orthanc server with the DICOMweb plugin, over HTTP).
Permissions, PHI checks and the audit log will sit in front of the trait, so
they work the same whichever store is used.

## Testing against Orthanc

`crates/patina-dicom-store/tests/side_by_side.rs` runs one scenario (store two
series, store again, list, retrieve, delete a series, delete the study)
against both stores and compares every answer. Orthanc is the reference: a
difference is a bug in ours or a written-down exception in that file. It runs
when `PATINA_TEST_ORTHANC` names an Orthanc server; CI installs Ubuntu's
`orthanc` and `orthanc-dicomweb` packages and starts one with
`scripts/orthanc-test.json`. Locally:

```sh
sudo apt-get install orthanc orthanc-dicomweb
Orthanc scripts/orthanc-test.json &
PATINA_TEST_ORTHANC=http://localhost:8043 cargo test -p patina-dicom-store
```

Orthanc's own DICOMweb test suite (orthanc-tests, GPLv3) is a checklist of
the hard cases (character sets, parent attributes in search, transcoding,
several Accept types, rendered images, upload errors, multi-frame windowing)
for later steps. Its code is not copied into Patina.
