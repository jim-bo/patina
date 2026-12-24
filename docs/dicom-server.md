# The DICOM archive (in progress)

Patina is getting its own DICOM archive for radiology (and later DICOM
whole-slide images), so a server needs no second program. It is being built
in steps; see the radiology plan. Orthanc stays supported as a backup.

| Step | What | State |
|---|---|---|
| S1 | Store files, index them, find, retrieve, delete (`patina-dicom-store`) | Done |
| S2 | DICOMweb upload (STOW) and retrieve (WADO) in patina-server | Done |
| S3 | DICOMweb search (QIDO) | Done |
| S4 | Conformance: OHIF and 3D Slicer open studies from it | Done: OHIF 3.12, 3D Slicer 5.12, dicomweb-client |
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
Permissions, PHI checks and the audit log sit in front of the trait, so they
work the same whichever store is used.

## DICOMweb on the server

patina-server has one archive for the whole server, `<data>/dicom`, opened
the first time a study arrives. With a
[`[database]`](server.md#in-a-database-instead-of-files) it is there instead,
the same for every copy of the server. Each project's studies are under
`/api/v1/projects/{p}/dicomweb`:

| Request | What |
|---|---|
| `POST studies` | Store files (STOW-RS): a `multipart/related; type="application/dicom"` body, one Part 10 file per part |
| `POST studies/{study}` | The same, refusing files of any other study |
| `GET studies/{study}` | The study's files (WADO-RS), `multipart/related` |
| `GET studies/{study}/series/{series}` | One series' files |
| `GET studies/{study}/series/{series}/instances/{sop}` | One file |
| `GET .../metadata` (at each of the three levels) | Attributes as DICOM JSON, one object per instance, binary values by `BulkDataURI` |
| `GET .../instances/{sop}/frames/{1,2,...}` | Frames (WADO-RS), `multipart/related; type="application/octet-stream"`, one part per frame |
| `GET .../instances/{sop}/bulk/{tag}` | One attribute's value (bulk data), `multipart/related; type="application/octet-stream"` |
| `GET .../instances/{sop}/rendered`, `.../frames/{n}/rendered` | The frame as a JPEG, or a PNG with `Accept: image/png` |
| `DELETE studies/{study}` | Take the study out of the project and the archive |
| `GET studies` | Search the project's studies (QIDO-RS) |
| `GET series`, `GET studies/{study}/series` | Search series, across the project or in one study |
| `GET instances`, `GET studies/{study}/instances`, `GET studies/{study}/series/{series}/instances` | Search instances |

Sign in as for the rest of the API (`Authorization: Bearer <token>`).
DICOM programs that only know a user name and a password can send
`Authorization: Basic` instead, with the **token as the password** and any
user name. This works on the DICOMweb addresses only. The account's own
password is not accepted there, and a change with an `Origin` header (sent
by a web page) also needs the `x-patina-csrf` header.

- **Permissions.** The archive knows nothing of projects; the server
  database records which project holds which study. Retrieving needs the
  right to see the project. Storing and deleting need the right to change
  it, as adding slides does.
- **One project per study.** A study belongs to the project that first
  stored it. Another project's files for the same study are refused (failure
  reason `0124`, not authorised), and other projects cannot see it. When a
  project goes to the trash, it lets go of its studies, and their files
  are deleted from the archive, so the space comes back and another
  project may store the same study. The project file in `trash/` does not
  hold the scans: bringing it back does not bring them back. With
  `[dicom] keep_public_studies = true`, the files of studies pulled from
  the Imaging Data Commons stay, and the next pull of the same series
  uses them without downloading (the job's result counts them as
  `reused`).
- **Cut-off and damaged files are refused** (`C000`) before anything is
  written, so they never replace a good copy of the same instance.
- **Retrieve URLs are absolute**, built from `[server] public_url` or the
  request's host.
- **One instance** may also be asked for as a bare `application/dicom`
  body instead of `multipart/related`.
- **STOW answers** follow PS3.18 10.5.3: 200 when every file was stored,
  202 when some were, 409 when none were. The DICOM JSON body lists the
  stored instances (`00081199`) and the refused ones with a reason
  (`00081198`): `C000` not DICOM, `C409` another study than the URL's,
  `0124` another project's study, `0110` could not be stored.
- **Files come back as stored.** WADO does not transcode whole files; each
  part's `Content-Type` names the file's transfer syntax.
- **Frames** come as stored when the request accepts `transfer-syntax=*`
  (OHIF's default) or an image type: native pixel data split per frame, or
  each frame's compressed bitstream. Otherwise compressed frames are decoded
  to Explicit VR Little Endian, the DICOMweb default; each part names its
  transfer syntax. A request for some other transfer syntax is refused
  (406), since Patina does not re-encode. Decoding covers JPEG baseline,
  RLE, deflate, JPEG-LS, JPEG 2000 and 12-bit JPEG Extended. JPEG 2000 goes
  through OpenJPEG, a C library built along with the server. JPEG-LS and
  12-bit JPEG go through Rust decoders in `crates/patina-dicom-codecs`
  (`j2k-jpegls` and `j2k-jpeg`), so building Patina needs no cmake. They
  replaced CharLS and libjpeg-turbo after decoding the same files to the
  same samples: 147 12-bit JPEG slices of an NLST CT, 220 CT slices
  recompressed as JPEG-LS, and pydicom's sample files. JPEG-LS takes 2 to 3
  times as long as with CharLS (about 9 ms rather than 4 for a 512 x 512 CT
  slice), 12-bit JPEG about 1.5 times. Some scanners write a sequential JPEG
  scan with a spectral end of 0 instead of 63; libjpeg 6b ignores it,
  `j2k-jpeg` refuses it, so Patina corrects it before decoding. 12-bit JPEG
  colour frames come out as RGB.
- **Bulk data.** As in Orthanc, metadata refers to every binary value at
  the top level (Pixel Data and any other OB, OW, OF, OD, OL, OV or UN
  attribute) by an absolute `BulkDataURI`, `.../instances/{sop}/bulk/{tag}`,
  instead of sending it inline. Binary values inside sequences stay inline.
  The bulk data route gives the value as one part, or for compressed Pixel
  Data the offset table and then each fragment, one part each, the same
  bytes Orthanc gives. `Accept: application/octet-stream` gets a single
  value as a bare body.
- **Rendered** images use the file's first window, or a window from the
  pixel values when it has none.
- **Limits.** A request body may be at most `[limits] max_request_mb`
  (256 MB by default), so send a large study in several requests. Answers
  are built in memory.
- **Search** runs on the index, so it can match and return the indexed
  attributes only: at study level StudyInstanceUID, PatientName, PatientID,
  PatientBirthDate, PatientSex, StudyDate, StudyTime, AccessionNumber,
  StudyID, StudyDescription, ReferringPhysicianName, ModalitiesInStudy and
  the counts; at series level SeriesInstanceUID, Modality, SeriesNumber,
  SeriesDescription, BodyPartExamined; at instance level SOPInstanceUID,
  SOPClassUID, InstanceNumber, Rows, Columns, NumberOfFrames,
  AvailableTransferSyntaxUID. Give them by keyword or tag (`PatientID` or
  `00100020`). A search may use attributes of the levels above it. Matching
  follows PS3.4 C.2.2.2: UID lists (`1.2.3,1.2.4`), date and time ranges
  (`20240101-20241231`, `-2024`, `2024-`), `*` and `?` wildcards, and person
  names regardless of case. `limit` and `offset` page the results;
  `includefield` is accepted, and every indexed attribute is always
  returned. Searching by any other attribute is refused (400) rather than
  ignored, and `fuzzymatching` is not offered.

### 3D Slicer

Checked with 3D Slicer 5.12.4. The server address is
`https://<server>/api/v1/projects/<project id>/dicomweb`, and the token is
the one `POST /api/v1/auth/login` returns ([api.md](api.md)). It ends as any
sign-in does ([sign-in.md](sign-in.md)).

The simplest way to sign Slicer in is a `.netrc` file in your home folder,
which its DICOMweb library reads for every request. Keep it readable by you
only (`chmod 600 ~/.netrc`), since the token is in it:

```
machine <server> login token password <token>
```

- **Open a study.** In Slicer's Python console:
  `DICOMUtils.importFromDICOMWeb(address, study_uid, accessToken=token)`
  after `from DICOMLib import DICOMUtils`. Links of the form
  `slicer://viewer/?studyUID=...&dicomweb_endpoint=...&access_token=...` do
  the same.
- **Store results.** In the DICOM module, send a study or series from its
  right-click menu, choose the protocol *DICOMweb*, and give the address.
- **Browse.** The *DICOMweb Browser* extension lists the project's studies
  and series. Its build for Slicer 5.12.4 (`01ee03d`) can't download from any
  server, Orthanc included: it calls `pydicom.filewriter.write_file`, which
  pydicom 3 removed. Until that is fixed, run this in the Python console
  first: `import pydicom.filewriter as w; w.write_file = w.dcmwrite`.

The token can also go in the address
(`https://token:<token>@<server>/...`), but Slicer remembers addresses, and
its library then sends a wrong `Host` header, which a reverse proxy may
refuse. Use `.netrc` instead.

### Studies from the Imaging Data Commons

Patina can pull public studies from the NCI
[Imaging Data Commons](https://portal.imaging.datacommons.cancer.gov) (IDC)
into a project's archive. It fetches them from IDC's own public copy
(`s3://idc-open-data`) to the server, and never re-hosts them.

| Request | What |
|---|---|
| `GET /api/v1/idc/studies?collection=&modality=&patient=&study=&body_part=&text=&limit=&offset=` | Search IDC's studies. A study matches when one of its series meets every filter; `text` looks in study and series descriptions |
| `GET /api/v1/idc/studies/{study}/series` | One IDC study's series, with their sizes, licence and DOI |
| `POST /api/v1/projects/{p}/dicomweb/idc` | Pull `{"studies": [...], "series": [...]}` into the project, in a background job (`GET /api/v1/jobs/{id}` follows it) |

- **The index.** Searching uses IDC's own index, the `idc_index.parquet`
  that each IDC release publishes (the file the `idc-index` Python
  package reads, about 80 MB, 1.1 million series). The first search
  downloads it and keeps the searchable columns in SQLite under
  `<data>/dicom/idc/`. That takes about half a minute; after that,
  searches are immediate. `[dicom] idc_version` picks the release
  (default `26.0.0`).
- **Pulling.** Each series is one folder in the bucket. The job lists the
  folder, fetches each file (six at a time), checks its size and MD5
  against the bucket's listing, and stores it as STOW would: the study
  then belongs to the project, and a study another project holds is
  refused (403) before anything is fetched. One pull may fetch at most
  `[dicom] idc_max_gb` (20 GB by default). The job's result lists each
  series' collection, licence and DOI, for citing.
- **Checked:** `scripts/ohif-check/run.sh idc:<StudyInstanceUID>` pulls a
  study and then runs the OHIF and dicomweb-client checks on it. A
  six-series chest CT from COVID-19-NY-SBU (583 files, 309 MB) came
  through whole, and OHIF
  showed every series.

```toml
[dicom]
idc_version = "26.0.0"
idc_max_gb = 20
keep_public_studies = false   # true: keep pulled studies when their project is deleted
```

To use an Orthanc server as the archive instead, add to `server.toml`:

```toml
[dicom]
orthanc = "http://127.0.0.1:8042"
orthanc_user = "patina"              # when Orthanc asks for a password
orthanc_password_env = "ORTHANC_PASSWORD"
```

Keep that Orthanc private: Patina is the only door to it.

## Testing against Orthanc

Two tests compare Patina with Orthanc. `crates/patina-dicom-store/tests/side_by_side.rs` runs one scenario (store two
series, store again, list, retrieve, delete a series, delete the study)
against both stores and compares every answer. Orthanc is the reference: a
difference is a bug in ours or a written-down exception in that file. It runs
when `PATINA_TEST_ORTHANC` names an Orthanc server.
`crates/patina-server/tests/dicomweb.rs` sends the same files to Patina's
and Orthanc's DICOMweb and checks that the STOW answers, the metadata (every
attribute with a value), nine searches, the retrieved files and frames agree. Patina writes DS and
IS values as JSON numbers, as PS3.18 F.2.3 and DICOMweb plugin 1.16 do;
plugin 1.22 writes them as strings, so the test compares them as numbers. CI installs Ubuntu's
`orthanc` and `orthanc-dicomweb` packages and starts one with
`scripts/orthanc-test.json`. Locally:

```sh
sudo apt-get install orthanc orthanc-dicomweb
Orthanc scripts/orthanc-test.json &
PATINA_TEST_ORTHANC=http://localhost:8043 cargo test -p patina-dicom-store
PATINA_TEST_ORTHANC=http://localhost:8043 cargo test -p patina-server --test all dicomweb::
```

Orthanc's own DICOMweb test suite (orthanc-tests, GPLv3) is a checklist of
the hard cases (character sets, parent attributes in search, transcoding,
several Accept types, rendered images, upload errors, multi-frame windowing)
for later steps. Its code is not copied into Patina.

## Checking with real clients

`scripts/ohif-check/run.sh FOLDER...` starts a fresh server, stores the
DICOM files in the folders, and then checks it with two real clients:

- **dicomweb-client**, the Python library 3D Slicer's DICOMweb browser uses:
  searches, series metadata, a whole series, one instance, frames as stored
  and decoded, a rendered PNG, and an upload.
- **OHIF** (its prebuilt npm package, in headless Chromium) through a small
  proxy that adds the sign-in token. It saves screenshots of the study list
  and the viewer, and logs every request OHIF made.

On public IDC chest CT (JPEG 2000 and JPEG lossless), every OHIF request
answered 200 and the viewer's screenshot was identical, pixel for pixel, to
OHIF showing the same study from Orthanc. It needs a built patina-server,
npm, node with Playwright, and python3 with `dicomweb-client`.

`scripts/slicer-check/run.sh SLICER_FOLDER FOLDER...` does the same with the
real **3D Slicer** app. Slicer imports every study over DICOMweb and loads
each series; the voxels, positions and segments must equal what Slicer reads
from the same files on disk. Then a segmentation and a processed volume made
in Slicer go back through its Send window and are loaded again. On four public
IDC studies (CT, MR, PET/CT, and AI segmentations with 77 and 3 segments; 358
files) and JPEG 2000 and RLE copies of the MR, everything matched. The
uncompressed studies were also loaded from Orthanc, with the same result.
