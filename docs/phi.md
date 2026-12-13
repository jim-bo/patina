# PHI check

Patina can check a slide for protected health information (PHI) before you
share it, publish it, or send it to an AI model. The check runs on your
computer, sends nothing anywhere, and never changes the slide. This is
Phase 10a of the plan; the research behind it is
[reference/phi-checks.md](reference/phi-checks.md).

A clean result means the check found nothing, not that the slide is
de-identified. Only a person can certify that (Phase 10b), and the review
queue ([review.md](review.md)) is where a person looks.

## Running it

```
patina phi check slide.svs other.ndpi folder-of-dicom/
patina phi check --json --out reports/ *.svs
patina phi inventory slide.svs
```

`check` prints each slide's result and findings. The exit status is 0 when
every slide has no findings, 1 when any is flagged and 2 on errors, so a
script can stop before an upload. `--json` prints the reports;
`--out DIR` writes `DIR/<slide>.phi.json`. `inventory` lists every field the
check found in one slide, with the class its rule gives it and a masked
value, which is what you need to write site rules.

## What it reads

The slide reader shows only what it understands, so the check reads the
file itself:

| Where | What |
| --- | --- |
| File name and up to five folders above it | Detectors only (`name`, `path/0`…) |
| TIFF, SVS, NDPI, Philips TIFF, OME-TIFF, SCN, BIF | Every tag of every page, SubIFDs and EXIF, GPS and interoperability IFDs, private tags included. ImageDescription is split when it is Aperio (`Key = Value` after `\|`), XML (OME, Philips, Leica, Ventana) or `key=value` lines (NDPI, ImageJ). XMP is read as XML. OME `OriginalMetadata` and map annotations are located by their keys |
| DICOM WSI | Every attribute of every instance in the folder, inside sequences too, without the pixel data |
| MRXS | `Slidedat.ini` in the slide's folder |
| Hamamatsu VMS and VMU | The key=value file |
| OME-Zarr | Every `.zattrs`, `zarr.json`, `.zarray`, `.zgroup` and bioformats2raw's `OME/METADATA.ome.xml` |
| Images | Which label, macro and other non-pyramid images exist (`image/label`) |

Each value gets a location such as `tiff/ifd[0]/tag 270/aperio/Filename`,
`dicom/file[0]/(0010,0010)` or `zarr/.zattrs/omero/name`.

## Rules

[`crates/patina-phi/rules/default.toml`](../crates/patina-phi/rules/default.toml)
sorts locations into three classes. The first rule that matches wins.

| Class | Meaning |
| --- | --- |
| `safe` | Not checked: dimensions, pixel size, compression, channel settings |
| `phi` | A finding whenever it holds a value: patient fields, accession and barcode fields, dates and times, operators, scanner serial numbers |
| `check` | The value detectors decide |

**A text field no rule knows is a finding** (`unclassified`, low severity).
A field nobody has looked at blocks a clean result instead of passing, as in
Kitware's ImageDePHI. Numbers no rule knows go to the detectors.

The field lists come from wsi-anon's per-format work (EMPAIA, MIT), Bauer et
al. 2023, ImageDePHI's rule sets and DICOM PS3.15 Annex E.

### Site rules

A site adds its own file with `--rules site.toml`. Its rules come before the
defaults, and its patterns are added to the detectors:

```toml
version = "site-2026-12"

[[rule]]
match = "tiff/**/aperio/Rack"   # we do not consider rack numbers PHI
class = "safe"

[[pattern]]
name = "accession"
regex = 'QX\d{2}-\d{5}'
```

`match` is a glob over the location, case-insensitive: `*` stays inside one
segment, `**` crosses segments, `{a,b}` gives alternatives.

## Detectors

Dates (ISO, US and European orders, month names, `YYYYMMDD`), surgical
pathology accession numbers (`S24-01234`, `SP-24-1234`), MRN-like runs of 6
to 10 digits (not in numeric fields, where sizes and offsets look the same),
phone numbers, US social security numbers, e-mail addresses, and the site's
patterns. They are loose on purpose: a false alarm costs a reviewer a
second; a miss can leak a patient. Values that are never PHI are made safe
by a rule, not by narrowing a detector.

## The report

```json
{
  "schema": 1,
  "status": "flagged",
  "checked_at": "2026-12-13T18:33:23Z",
  "format": "tiff",
  "rules_version": "2026-12-13.1",
  "engines": { "patina-phi": "0.1.0" },
  "file": { "size": 177552579, "modified": "…", "head_sha256": "…" },
  "counts": { "items": 140, "safe": 120, "checked": 18, "unclassified": 0, "images": 2 },
  "findings": [
    { "location": "tiff/ifd[0]/tag 270/aperio/Filename", "kind": "aperio-field",
      "severity": "high", "excerpt": "S**-0***4", "rule": "tiff/**/aperio/{Filename,…}", "repeats": 2 }
  ]
}
```

- **Excerpts are masked**: in each run of letters or digits the first
  character stays, and the last in runs of four or more. The report never
  holds a value from the slide, and leaves out the file's path, because a
  file name can itself be PHI.
- `repeats` counts the same finding in other pages, instances or sequence
  items.
- `status` is `flagged` when there is any finding, else `no_findings`.
- The fingerprint lets a later check notice that the file changed.

On the public sample slides (OpenSlide's CMU-1 SVS, OS-2 NDPI, a JPEG 2000
DICOM WSI, CyCIF OME-TIFF, Leica OME-TIFF, CMU-1 VMS) a check takes about
0.1 s and flags the scan dates, file names, user and scanner fields those
files really carry.

## Not yet

- Reading the label and macro images (barcodes and OCR) and pen writing on
  the overview. Until then a label or macro image is a finding of its own.
- Running on import, showing a badge, and filling the review queue.
- PHI states and certification (10b), de-identified copies (10c), and the
  optional agentic check (10d).
