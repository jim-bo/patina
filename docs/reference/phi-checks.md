# PHI checks and de-identification (research)

Researched 2026-12-12 for a proposed Phase 10. Nothing here is built yet.

**Recommendation in one paragraph.** Every slide that enters Patina, through
the desktop library, a local project or the server, gets a fast local PHI
check: a scan of every metadata field in the file (not only what the reader
shows), barcode decoding and OCR on the label and macro images, and a check
of the file name and path. It runs in pure Rust on the user's machine, takes
about a second, never sends anything anywhere, and writes a report with
masked excerpts. Its result moves the slide's existing `phi` flag from
`unknown` to `flagged` or `no_findings`; only a person with the certifier role
can set `deidentified`. An optional second check sends the label, macro,
thumbnail and metadata text to a vision model the user configures (Claude,
OpenAI, Gemini, or a local OpenAI-compatible server) after an explicit
consent step, and can only make the status stricter. De-identification never
touches the original: it writes a new file that copies the pyramid tiles byte
for byte and rebuilds the metadata from an allowlist. One policy function in
`patina-core`, called by the server for every route that serves pixels,
metadata, exports or MCP tools, decides what each state allows, so the
desktop, browser and agents get the same answer.

The rest of this page covers where PHI hides in slide files, what others do,
the two check tiers, the states and gates, the de-identified copy, the Rust
crates, a build order with gates, and open questions.

## Where Patina is today

- `slide_flag.phi` in `server.db` (`crates/patina-server/src/db.rs`) holds a
  text status, default `unknown`, with `phi_set_by` and `phi_set_at`. Nothing
  sets it and nothing reads it except `Db::phi()`. [docs/server.md](../server.md)
  lists it under "Not yet".
- The plan doc has a queued item "PHI status as a first-class flag" with the
  states *certified PHI-free*, *contains PHI* and *unknown*, gating sharing,
  export, cloud AI or agents, and web publishing.
- Slides are opened through `TileSource`. Readers expose `associated` image
  names (`label`, `macro`, `thumbnail`) and some key-value properties, but
  they normalise: private TIFF tags, XMP, unused IFDs and vendor XML that the
  reader skips are invisible to the rest of the app. A PHI scan therefore needs
  its own raw pass over the file.
- Slides arrive in three places: the server's `add_slide` (opens the file
  first, then audits `slide_add`), `LocalStore::add_slide`, and the
  per-computer slide library (`library.db`, [PR 24](https://github.com/jim-bo/patina/pull/24),
  open). All three should queue the same check.
- Models are fetched from their upstream source with a pinned revision and
  SHA-256 (`crates/patina-analysis/src/catalogue.json`), never hosted by
  Patina. OCR models follow the same rule.
- Access rules live in `patina_core::access` and are shared by server and app
  (`Command::requires(Action)` greys menus with a reason). The PHI policy
  should sit next to it and work the same way.

## Where PHI hides in slide files

PHI in a whole-slide image is rarely in the tissue. It is in the label, in
images that capture the label, in text fields the scanner writes, and in the
name of the file. The EMPAIA team's survey of eleven scanners from five
vendors ([Bauer et al. 2023](https://pmc.ncbi.nlm.nih.gov/articles/PMC10185865))
and the NCI 2023 de-identification workshop
([summary](https://www.ncbi.nlm.nih.gov/pmc/articles/PMC11811347/)) list the
same places: file names, public and private metadata tags, the label image,
the macro image (which often shows part of the label), and burned-in text or
pen marks. The workshop also notes that metadata can identify indirectly:
scanner serial number plus acquisition date can narrow a rare-disease case to
one patient, and the gap between sectioning and scanning dates can reveal a
date of birth.

### By format

| Format | Label and macro | Text fields that can hold PHI |
| --- | --- | --- |
| Aperio SVS | Separate TIFF IFDs named `label` and `macro`; the macro shows the whole glass including the label | `ImageDescription` pipe-separated pairs: `Filename`, `Date`, `Time`, `User`, `ScanScope ID`, plus free text; TIFF `DateTime` |
| Hamamatsu NDPI | No separate label: one macro IFD shows the label, so the label cannot be dropped without the macro | Private tags for the slide reference string, scanner serial number and a property map; `DateTime` |
| 3DHistech MRXS | Label, macro and thumbnail stored in the data files, referenced from `Slidedat.ini` | `Slidedat.ini`: slide ID, slide name, creation date and time, project name; barcode text |
| Philips TIFF | Label and macro are base64 JPEGs **inside the XML** in `ImageDescription`, not IFDs | DICOM-style XML attributes: acquisition date and time, device serial number, barcode |
| Philips iSyntax | Base64 label and macro in the XML header (Patina cannot read iSyntax yet) | Same XML attributes |
| Ventana BIF | Label and macro share one image; cannot be removed separately | iScan XMP block: barcode, scan date, scanner unit |
| Leica SCN | Label and macro as extra images in the XML collection | XML: barcode, creation date, device serial |
| DICOM WSI | Separate instances with `ImageType` LABEL and OVERVIEW; flags `Specimen Label in Image` (0048,0010) and `Burned In Annotation` (0028,0301) | Patient and study modules (name, ID, birth date, accession number, dates, referring physician), specimen module (container and specimen identifiers, issuer, free-text descriptions), barcode value, device serial number, institution, operators |
| OME-TIFF, OME-Zarr | Usually none, but converters copy vendor label and macro across as extra images | OME-XML `Experimenter` (names, e-mail), `Instrument` serial numbers, `AcquisitionDate`, image `Name` and `Description`, and `StructuredAnnotations`: Bio-Formats conversions keep the original vendor metadata, including the whole Aperio `ImageDescription`, as `OriginalMetadata` key-values |
| Any TIFF | Any extra IFD | `DocumentName`, `ImageDescription`, `Make`, `Model`, `Software`, `DateTime`, `Artist`, `HostComputer`, `Copyright`, XMP, IPTC, EXIF (dates, body serial number) and GPS IFDs |

Two traps matter for a correct design:

- **Unlinked bytes stay in the file.** Removing a label by rewiring the IFD
  chain leaves the JPEG bytes on disk. wsi-anon blanks the bytes before
  unlinking for this reason. A copy that writes only the tile byte ranges
  it needs avoids the problem altogether.
- **The pyramid is not the only image.** Philips keeps label and macro in
  XML, NDPI and BIF merge label into macro, and OME converters keep them as
  extra series. A check that only looks at associated image names misses
  some of them.

### Outside the file

- **File name and path.** Accession numbers and patient names often appear in
  names such as `S24-01234 A1 HE.svs` or folders such as `/cases/Smith_J/`.
  EMPAIA leaves names to the operating system; Patina sees the path on import
  and should check it.
- **Patina's own data.** Project and slide names, key-value metadata imported
  from CSV, annotation names and descriptions, cached thumbnails (if a
  thumbnail is made from the macro), the tile cache on disk, and the audit log
  can all copy PHI. The check should cover names and key-values; the de-id copy
  should carry none of them over by default.
- **Burned-in text and pen marks in tissue.** Rare, but the workshop and
  MIDI-B reports name it. The workshop's practical advice is to check the
  overview, the top pyramid level and the label, not every high-resolution
  tile.

## Prior art

| Project | What it does | What Patina should take |
| --- | --- | --- |
| [DICOM PS3.15 Annex E](https://dicom.nema.org/medical/dicom/current/output/chtml/part15/chapter_E.html) | Basic Application Level Confidentiality Profile: a per-attribute action table (remove, empty, dummy, keep, clean, new UID) plus options: Clean Pixel Data, Clean Recognizable Visual Features, Clean Graphics, Clean Structured Content, Clean Descriptors, Retain Longitudinal Temporal Information (full or modified dates), Retain Patient Characteristics, Retain Device Identity, Retain Institution Identity, Retain UIDs, Retain Safe Private. Clean Pixel Data sets `Burned In Annotation` to NO and may need human approval ([E.3](https://dicom.nema.org/medical/dicom/current/output/chtml/part15/sect_E.3.html)) | The vocabulary. Patina's de-id profiles should be named after these options so a DICOM-literate reviewer knows what was done. For DICOM WSI input, apply the table itself |
| [wsi-anon](https://pmc.ncbi.nlm.nih.gov/articles/PMC10185865) (EMPAIA, C, MIT) | Anonymises SVS, NDPI, MRXS, iSyntax, BIF and Philips TIFF in the vendor format: blanks label and macro bytes, unlinks the IFD, overwrites metadata strings with same-length filler. Python, JS and WebAssembly bindings; under a second per slide. Works on the file in place (after renaming) | Its per-format knowledge (which tags, which XML nodes) and its test matrix. Not its in-place model: Patina never changes originals |
| [anonymize-slide](https://pmc.ncbi.nlm.nih.gov/articles/PMC10185865) (bgilbert, Python) | Deletes label and macro from older SVS, NDPI and MRXS in place. Unmaintained | Nothing beyond history |
| [svs-deidentifier](https://pearcetm.github.io/svs-deidentifier) | Desktop app: removes label and macro from GT450 SVS, with a copy mode or in place | The copy mode as the only mode |
| [ImageDePHI](https://github.com/DigitalSlideArchive/ImageDePHI) (Kitware, DSA) | YAML rulesets per tag (delete, keep, replace, check type, modify date); unknown metadata makes redaction **fail**; a strict profile keeps only TIFF-required tags; labels replaced by a black square of the same size | The fail-closed rule: a field nobody has classified blocks a `no_findings` result instead of passing. Rules as data, with a site override file |
| NCI MIDI workshop and task group ([summary](https://www.ncbi.nlm.nih.gov/pmc/articles/PMC11811347/), [report](https://arxiv.org/pdf/2303.10473)) | Pixel DeID (detect, OCR, classify), PyLogik, LLMs tested to clean OCR output. MIDI's DICOM pipeline: above 98% per action on the first synthetic set, 85% on the harder second set, mostly missed PHI in free text. Consensus: keep a human in the loop; no test is absolute | Machine checks flag; a person certifies. Free text is where automated checks fail, so the agentic tier should focus there |
| IDC and CRDC practice ([summary](https://www.ncbi.nlm.nih.gov/pmc/articles/PMC11811347/)) | Submitting sites de-identify; a central team checks headers and flags suspicious values (with Amazon Comprehend) for human review. IDC does not de-identify for you | Same split: Patina helps the site de-identify and records who certified |

## Tier 1: the fast local check

Runs on import, in the background, on the machine that holds the file (the
desktop for local slides, the server for server slides). Opening and viewing a
slide never waits for it.

1. **Inventory.** A format-aware raw scanner lists every text value and every
   non-pyramid image: all TIFF IFDs and tags (including private tags, XMP,
   EXIF and IFDs the reader ignores), vendor XML (Philips, Leica, OME),
   `Slidedat.ini`, every DICOM attribute across all instances, and Zarr
   attribute files. Each item gets a location such as
   `ifd[3]/tag 270/Filename` or `dicom/(0040,0512)`.
2. **Field rules.** A versioned rules file per format sorts each field into
   *safe* (pixel size, objective, dimensions, compression, channel names),
   *always PHI* (Aperio `Filename`, `User`, `Date`; DICOM patient module,
   accession number, container identifier; OME `Experimenter`) or *unknown*.
   Following ImageDePHI, an unclassified field is a finding, not a pass.
3. **Value detectors** on every value that is not *safe*, on the file name and
   path, and on project key-values: dates, accession-number shapes
   (`S24-01234`), MRN-like digit runs, phone numbers, e-mail addresses, and a
   site-specific pattern list (each institution's accession and MRN formats)
   kept in the server or app settings.
4. **Images.** For the label, macro and any extra image: decode barcodes
   (DataMatrix, QR, Code 128, PDF417) with rxing, run OCR, and pass the text to
   the detectors. A label image that holds any legible text is a finding even
   if no detector fires, because labels are presumed identifying. An
   optional pass OCRs the overview at about 2,000 px wide for stickers and pen
   writing.
5. **Report.** JSON with the rules version, OCR and barcode engine versions,
   the file's fingerprint (size, modification time and a SHA-256 of the
   header region; a full hash in the background), and findings with location,
   kind, severity and a **masked** excerpt (`S2*-0***4`). The report must not
   become a second copy of the PHI.

Status after tier 1: `flagged` if anything was found, `no_findings` if not.

**Speed.** Metadata scans take milliseconds; barcode decoding on a label of
about 1,000 px is tens of milliseconds; OCR on a label and macro should take
well under a second on CPU once the model is loaded. The target is under one
second per slide after the first, measured on the core corpus and on the Mac
(estimate, not yet measured).

**OCR engine.** Behind a small `OcrEngine` trait:

- [ocrs](https://github.com/robertknight/ocrs) (pure Rust on rten, Apache-2.0
  or MIT, models on [Hugging Face](https://huggingface.co/robertknight/ocrs)).
  No C dependencies and builds for wasm. Latin script only, and the author
  calls it an early preview.
- [oar-ocr](https://docs.rs/crate/oar-ocr) (PaddleOCR PP-OCRv4 to v6 through
  ONNX Runtime via `ort`; many scripts). Stronger on hard text, but brings
  ONNX Runtime, which Patina does not use yet (analysis runs on tract), its
  licence is not stated on the crate page, and its auto-download pulls from
  ModelScope. Models would need pinning to their upstream source.
- Platform OCR (Apple Vision on macOS, `Windows.Media.Ocr` on Windows): good
  and free of downloads, but desktop-only and absent on a Linux server.

Suggested default: ocrs, with oar-ocr behind a Cargo feature once its licence
is confirmed.

## Tier 2: the optional agentic check

Off by default. The shared provider layer (profiles, keys, locality, consent
and audit) is designed in [built-in-ai.md](built-in-ai.md) as Phase 11, and
the agentic PHI check is its first feature; this section covers only what is
specific to the PHI check. A user (desktop) or administrator (server)
configures one provider:

| Provider | Where data goes | Notes |
| --- | --- | --- |
| Anthropic (Claude) | Off the machine | Needs an API key; the organisation's own agreement with the provider decides whether PHI may be sent |
| OpenAI | Off the machine | Same |
| Google Gemini | Off the machine | Same |
| Local OpenAI-compatible server (Ollama, llama.cpp, vLLM, LM Studio) | Stays on the machine only if the URL is loopback | A LAN address is treated as off the machine |

**What it does.** The model gets read-only tools: list the inventory and the
tier 1 findings, fetch an associated image or a region at a capped size, and
fetch a field's full value. It returns a structured verdict (findings with
location, reason and confidence). It is best at the cases tier 1 handles
worst: handwriting, partial labels in the macro, free-text fields, and
deciding whether a flagged word is a person's name or a stain or antibody
name.

**What it may change.** It can move a slide to `flagged`. It can never set
`deidentified` or clear a finding; a certifier reads its verdict next to the
tier 1 report.

**Consent.**

- A first-use dialog per provider names exactly what will be sent (label,
  macro, thumbnail at N px, metadata text), where, and that it leaves the
  machine. The user ticks a box; the choice is stored per provider and can be
  withdrawn.
- On a server, the group administrator must enable external checks for the
  group and confirm that an agreement with the provider covers PHI. Patina
  cannot verify that, so the confirmation is recorded with the administrator's
  name in the audit log.
- Recommended default scope: run the agentic check on the **de-identified
  copy**, which tests that redaction worked and sends no PHI if it did.
  Checking an original that still has its label is a separate, explicit
  choice.
- Every request is audited: provider, model, what was sent (by hash), when,
  and by whom.

**Keys.** On the desktop, in the operating system keychain (`keyring` crate),
never in settings files. On the server, in server configuration, never sent to
clients. The browser build uses the server's configuration only.

**Prompt injection.** Label text and metadata are untrusted. They go to the
model as data, and the model has no tools that change anything, so an injected
instruction can at worst produce a wrong verdict, which a person reviews.

## States, certification and gates

The plan doc's three states become five, because a machine result and a
person's certificate are different things:

| State | Set by | Meaning |
| --- | --- | --- |
| `unknown` | default | Never checked, or the file changed since the last check |
| `flagged` | tier 1, tier 2, or any person | Likely PHI; findings attached |
| `no_findings` | tier 1 | The automated check found nothing. Not a certificate |
| `contains_phi` | any person with Annotate | A person confirms PHI is present and the data is meant to be identified (clinical work or an approved identified study) |
| `deidentified` | a certifier only | A person reviewed the report, the label and the macro and certifies the file holds no PHI |

Rules:

- **Tightening is open, loosening is not.** Anyone who can annotate may move a
  slide to `flagged` or `contains_phi`. Only a certifier may set
  `deidentified`, and only from `no_findings` or after resolving each finding
  with a reason.
- **Certifiers.** Group owners by default, plus users given a new per-group
  `phi_certifier` flag. An optional two-person rule stops the person who added
  the slide from certifying it.
- **Bound to the file.** A certificate records the file's full hash. If the
  file changes, the status returns to `unknown`.
- **Audited.** Every change writes `phi_set` to the audit log with the old and
  new state, the report version and the reason.

### What each state allows (proposed server defaults)

| Action | `unknown` | `flagged` | `no_findings` | `contains_phi` | `deidentified` |
| --- | --- | --- | --- | --- | --- |
| View tiles inside the group (normal permissions) | yes | yes | yes | yes | yes |
| View label and macro images | owner and certifiers | owner and certifiers | owner and certifiers | group | group |
| Share the project with another group, or a read-only group | no | no | no | no | yes |
| Public or anonymous link (future) | no | no | no | no | yes |
| Export pixels (region, thumbnail, OME-TIFF) | owner | owner | owner | owner | group |
| Export annotations and measurements (no pixels) | yes | yes | yes | yes | yes |
| Remote MCP and WebMCP tools that return pixels or metadata | no | no | yes, without label and macro | no | yes |
| Built-in AI features that call an external provider | no | no | no | no | yes |
| Agentic PHI check (tier 2) | with consent | with consent | with consent | no | not needed |
| External readers in a reader study | no | no | no | no | yes |

"Owner" is the slide's owner plus certifiers. A group setting can relax the
defaults (a clinical group working on identified data under its own approval).

**`public_source`** (built 2026-12-16, C4 of the Data catalog): a slide
streamed from a public dataset in Patina's catalog and added without a check.
Its publisher released it, so it allows what `deidentified` allows. It is set
only when the slide is added (never by hand, never over another state), only
for `s3://`, `gs://` and `https://` slides, and a later check that finds
something makes it `flagged`. See `docs/reference/catalog.md`.

### One place to enforce it

- `patina_core::phi` holds `PhiState`, `PhiAction` and
  `fn allows(state, action, access) -> Result<(), Denied>`, next to
  `patina_core::access`, with the reason text the UI shows.
- **The server** calls it in one extractor used by every route that serves a
  slide: tiles, `associated/{name}`, info and metadata, thumbnails, exports,
  sharing changes and the MCP tool handlers. The desktop app through
  `ServerStore`, the browser build and remote agents all reach slides through
  these routes, so the server is the single enforcement point for shared data.
- **The desktop app** calls the same function to grey out menus and tools
  (as `Command::requires(Action)` does today) and to gate its own outbound
  actions: external AI calls and exports.
- **Desktop without a server.** The user owns the files on their own machine,
  so viewing and local export are not blocked. The only hard gate is anything
  that sends data off the machine (external AI, agentic check without consent,
  the local MCP server when the client is a remote model). The status and the
  report still show, and travel with a project when it is uploaded to a
  server.

## The de-identified copy

The original is never modified. `patina deid <slide> --profile <name> --out <dir>`
(and a menu command) writes a new file:

- **Pyramid tiles are copied byte for byte**, with no decode or re-encode, so
  the copy is lossless and fast. Only referenced tile byte ranges are written,
  so no unlinked label bytes come across.
- **Label dropped.** Macro dropped by default; an option keeps it with the
  label region blanked, using the label rectangle found by OCR and a
  person's confirmation in the dialog.
- **Metadata rebuilt from an allowlist** (pixel size, objective, dimensions,
  channels and colours, compression parameters, ICC profile), not by deleting
  known-bad fields. Profile options follow PS3.15: dates removed, shifted by a
  per-project offset, or kept (Retain Longitudinal Temporal Information);
  scanner serial removed unless Retain Device Identity; institution removed
  unless Retain Institution Identity.
- **New name.** The copy is named with a generated ID. The mapping from
  original to copy is a linkage key and stays only in the owner's private
  store, if kept at all.
- **Output format.** SVS, generic TIFF, OME-TIFF and Philips TIFF are
  rewritten as the same TIFF family; MRXS and NDPI become OME-TIFF (MRXS is
  many files; NDPI merges label and macro); DICOM WSI is rewritten as DICOM
  with the PS3.15 basic profile, LABEL and OVERVIEW instances dropped, new
  UIDs, and `Specimen Label in Image` and `Burned In Annotation` set to NO.
- **Verified before it is offered.** Tier 1 runs on the copy and must return
  `no_findings`; every pyramid tile in the copy is checked against the
  original by hash; the original's hash is checked unchanged. The copy is
  added as a new slide with `derived_from` (original slide ID and hash,
  profile and version) and waits for a certifier.

wsi-anon (MIT) is the best reference for per-format details; its tables should
be credited if ported. Wrapping it through FFI for formats Patina cannot write
(BIF, iSyntax) is possible but adds a C build; converting them to OME-TIFF
avoids that.

## Rust building blocks

| Need | Crate or approach | Notes |
| --- | --- | --- |
| TIFF tag and IFD scan | Patina's own TIFF parser (`ome_tiff.rs`) extended to list every tag | Already handles BigTIFF and OME |
| DICOM attributes and PS3.15 actions | [dicom-rs](https://github.com/enet4/dicom-rs) for parsing; [dicom-anonymization](https://docs.rs/crate/dicom-anonymization/latest) as a reference | dicom-anonymization 0.3.1 is a work in progress (its README says so) and does not state which PS3.15 options it implements; an own action table is safer |
| Barcodes | [rxing](https://docs.rs/crate/rxing/latest) (pure Rust port of ZXing) | DataMatrix, QR and 1D codes |
| OCR | ocrs by default; oar-ocr optional | See tier 1 |
| Text detectors | `regex` plus rules files | Site patterns in settings |
| Keys | `keyring` | OS keychain |
| Providers | Plain HTTPS with `ureq` (already used) | One request shape per provider; local servers speak the OpenAI API |

## Proposed Phase 10: PHI checks and de-identification

Needs Phase 5 for server enforcement; tier 1 and the copy can start on the
desktop alone.

| Step | Scope | Gate |
| --- | --- | --- |
| 10a Inventory and tier 1 | `patina-phi` crate, raw scanners for the core formats, rules files, detectors, rxing and ocrs, background queue on import in the library, local projects and the server, report storage, status badge, `patina phi check` CLI and MCP tool | A synthetic corpus with planted PHI (generated by a script, never real data: names and MRNs on labels as text and barcodes, Philips XML, DICOM tags, OME `OriginalMetadata`, file names) is caught 100% for metadata and at least 95% for label text, with no `no_findings` on any slide that has a label; under 1 s per slide median on the Mac after model load |
| 10b States and enforcement | `patina_core::phi`, five states, certifier flag, one server extractor on every slide route and MCP tool, greyed UI with reasons, audit entries | A route-by-state test matrix passes; certifying requires the certifier flag; a changed file returns to `unknown` |
| 10c De-identified copy | `patina deid` with PS3.15-named profiles, TIFF-family rewrite, OME-TIFF for MRXS and NDPI, DICOM profile, provenance | For each core format: copy passes tier 1, tile hashes match, original unchanged, the original label JPEG bytes do not occur in the copy |
| 10d Agentic check | Provider settings, keychain, consent dialog, server group setting and attestation, read-only tools, structured verdict, audit | Against a mock provider: no request is sent without consent, every request is audited, the verdict can flag but never certify; one manual run each with a cloud provider and a local model |

## Open questions for the owner

1. Are the five states right (`unknown`, `flagged`, `no_findings`,
   `contains_phi`, `deidentified`), or is three enough?
2. Who certifies: group owners plus a `phi_certifier` flag? Should the two-person
   rule be on by default?
3. On a server, should `unknown` and `no_findings` slides block remote agents
   and external sharing (strict, proposed), or only warn?
4. Are label and macro images always treated as PHI, visible only to the owner
   and certifiers until certified?
5. On a desktop with no server, is gating only off-machine actions enough?
6. De-identified copy format: same format where possible (proposed), or always
   OME-TIFF, or DICOM WSI?
7. Dates in the copy: remove, shift per project, or keep the year?
8. OCR: start with ocrs (pure Rust, Latin only, early preview) and add
   PaddleOCR later, or start with PaddleOCR and ONNX Runtime?
9. Agentic check: run on de-identified copies only by default, with originals
   as a separate opt-in? Should a server require the administrator's
   attestation of a provider agreement?
10. Where does this sit in the order: before Phases 6 to 8, alongside single
    sign-on for a hospital deployment, or after?
