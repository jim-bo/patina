# Public slide datasets: inventory and loading (research)

Researched 2026-12-13 for a proposed Phase 13. **Status:** 13a (catalog
and resolver, S3 only) and the first part of 13b (streaming TIFF-based
slides from S3 and GCS) are built; see [catalog.md](catalog.md) for what
exists and how it differs from the sketch below. The decisions at the end
were taken at their recommended defaults for that work.

**Recommendation in one paragraph.** Patina should load public data the way
it already loads test slides: from the source that publishes it, never from a
copy we host. Describe each public dataset once, in a small, versioned
**catalog entry** (TOML, reviewed in this repository) that says where the data
lives, how to list it, its licence and terms, how its files map to cases,
slides, stains and pairs, and which sidecar tables and annotation files go
with it. **Resolving** an entry asks the source for its current file list and
writes a **lock file**: one row per file with its URL, size and the source's
own checksum, so a study can be reproduced and drift is visible. The lock file
has the same columns as a [bulk import](bulk-import.md) plan plus a URL, so
the resolved dataset goes straight into the one import pipeline that Phase 12
designs, with the same review step, content fingerprints and jobs. Each slide
is then either **streamed in place** with HTTP range reads and a local block
cache (OME-Zarr, DICOM WSI, tiled TIFF/SVS/OME-TIFF on S3, GCS, Zenodo and
plain HTTPS), or **downloaded** into the person's own data folder when the
source cannot serve ranges (zips, Kaggle, Synapse, Globus, Aspera; the catalog now has eleven
of the Cancer Imaging Archive's Aspera sets, see [catalog](catalog.md)). The
public datasets we import this way are also how the study templates of
Phase 12e get learned. Of the sources surveyed, the largest open, CC BY,
range-readable pool is the NCI Imaging Data Commons: 76,300 slide series
(49 TB) in 73 collections, including all of TCGA's and CPTAC's slides as DICOM,
on public S3 and GCS buckets with free egress.

**The owner's rule.** Patina never re-serves or hosts data. It fetches from
the primary source and converts or transforms locally, on the person's
computer or their own server, as the test corpus and model weights already do.

The rest of this page has the inventory, what we checked, the catalog format,
streaming versus download, mapping into Patina's projects, licences and
credentials, how it ties to bulk import and the test corpus, a build order with
gates, and the decisions the owner needs to make.

## How this was checked

Each row in the inventory says how its facts were obtained:

| Mark | Meaning |
| --- | --- |
| **probed** | Listed or range-read from the cloud container on 2026-12-13: bucket listing, object sizes, and a `Range: bytes=0-1023` request answered `206 Partial Content` |
| **index** | Counted from IDC's own index (`idc-index-data` 25.1.1, IDC release v25 of 2026-09-26) or the GDC API |
| **docs** | Read from the source's own page on 2026-12-13 (linked) |
| **memory** | From general knowledge, not re-checked; treat sizes and licences as approximate until a catalog entry is written |

Reachability from the cloud container: AWS S3 (IDC, CAMELYON, Orion, MCMICRO,
TIGER), Google Cloud Storage (IDC), Zenodo, Hugging Face and the BioStudies
search API answered. The GDC API, TCIA, IDR, EBI's S3 and FTP, HuBMAP, HTAN's
portal, Synapse, Kaggle, figshare, Dataverse, 10x Genomics, the Human Protein
Atlas, GTEx and openslide.cs.cmu.edu were refused by the container's network
policy, so their rows rely on docs or memory. The GDC numbers below come from
its API through a web fetch. None of these refusals says anything about the
person's own computer or GitHub's CI runners, which already fetch from
openslide.cs.cmu.edu.

## Inventory

Sizes are as published or as listed; "TB" is 10^12 bytes. "Range" says whether
a slide can be read in place with HTTP range requests (the precondition for
streaming).

### Data commons and archives

| Source | What | Size | Formats | Access and API | Auth | Licence | Metadata and annotations | Range | Checked |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| [NCI Imaging Data Commons (IDC)](https://datacommons.cancer.gov/repository/imaging-data-commons) | 76,300 slide (SM) series in 73 collections, 22,646 patients: TCGA (30,075 series), CPTAC, GTEx (25,503), CCDI, CGCI, NLST pathology, CMB, HTAN subsets, PDXNet and more | 49 TB of slides (IDC as a whole is over 100 TB) | DICOM WSI (JPEG 60k series, JPEG 2000 11k, a few lossless); one folder per series, one `.dcm` per instance (level) | Buckets `s3://idc-open-data` (also `-two`, `-cr` for NC data) in us-east-1, mirrored at `gs://idc-open-data`; path `<crdc_series_uuid>/<crdc_instance_uuid>.dcm`. Index: `idc-index` / `idc-index-data` parquet (series, collection, patient, licence, URL, size), BigQuery, a public DICOMweb proxy, portal and Slim viewer | None; free egress | Per series: CC BY 4.0 (44,966 series) or CC BY 3.0 (31,334, TCGA); NC data in the `-cr` bucket | DICOM attributes (specimen, stain, objective, pixel spacing); `sm_index`, clinical tables, analysis results (some segmentations and annotations as DICOM SEG/ANN) | Yes, on both S3 and GCS; GCS also returns an MD5 per object | **probed**, **index**, [docs](https://registry.opendata.aws/nci-imaging-data-commons/) |
| [NCI Genomic Data Commons (GDC)](https://docs.gdc.cancer.gov/API/Users_Guide/Downloading_Files) | Original scanner files: 35,863 SVS slides, all open access: TCGA 30,326, CGCI 3,038, ALCHEMIST 1,349, HCMI 810, CCG 291, CDDP_EAGLE 49. Tissue slides 23,962, diagnostic slides 11,901 | Tens of TB (not measured) | Aperio SVS | REST: `/files` query with filters, `/data/<uuid>` download, `/manifest` for the GDC transfer tool; MD5 and size per file | None for slides (open tier); token only for controlled data | [NIH GDC data use](https://gdc.cancer.gov/access-data/data-access-processes-and-tools); TCGA open data citable | Rich clinical and biospecimen JSON via the same API; TCGA barcodes in file names | Unknown from here (API refused); gdc-client resumes downloads, which suggests ranges | **index** (API through web fetch), docs |
| [TCIA](https://www.cancerimagingarchive.net/histopathology-imaging-on-tcia/) | Pathology collections not (yet) in IDC, e.g. Hungarian colorectal screening, CPTAC originals; most TCIA pathology is now also in IDC as DICOM | Varies by collection | SVS and other vendor formats | Cohort-builder CSV manifests; downloads by Aspera (IBM Aspera Connect) or a TCIA notebook | Usually none; some collections need a data use agreement | Mostly CC BY 4.0 per collection | Clinical spreadsheets per collection | No (Aspera) | docs, memory |
| [HTAN](https://www.cancer.gov/about-nci/organization/dcb/funding/resources/aacr-2025-htan-data-in-crdc) | Human Tumor Atlas Network imaging: H&E, CyCIF, mIHC, IMC, CODEX, MIBI across 10+ atlases | Several TB | DICOM in IDC (`htan_hms` t-CyCIF 16 series 1.2 TB, `htan_ohsu` mIHC 61, `htan_wustl` IMC 150, `htan_vanderbilt` and `htan_tnp_sardana` H&E); Level 2 OME-TIFF in the Cancer Data Service | IDC (open, as above); [NCI's General Commons](catalog.md#ncis-general-commons-general-commons), which hands out an address per file; Synapse for older releases | None in IDC and the General Commons; Synapse account otherwise | CC BY 4.0 for open imaging | HTAN data model: participant, biospecimen and imaging-level manifests with channel metadata | Yes in IDC and the General Commons | **index**, docs |
| [Image Data Resource (IDR)](https://idr.openmicroscopy.org/) | Curated reference image studies (cells, tissues, some histology and multiplex, e.g. idr0062 and tissue IMC) | Hundreds of TB overall | Original formats; many studies also as OME-Zarr (NGFF) on EBI S3 | OMERO JSON and web APIs; OME-Zarr at `uk1s3.embassy.ebi.ac.uk`; downloads over HTTP and Aspera | None | Per study, mostly CC BY 4.0 | Per-study annotation tables: first column the image, the rest attributes | Yes for OME-Zarr | memory (EBI refused here); the test corpus already lists idr0062 |
| [BioImage Archive (BIA)](https://www.ebi.ac.uk/bioimage-archive/help-zarr/) | General bioimage archive; studies `S-BIAD…`, some histopathology (36 hits for "histopathology", e.g. IMPC mouse histopathology S-BIAD3040, 12,669 files, CC BY 4.0) | Petabyte scale overall | As submitted; growing set of OME-Zarr conversions | BioStudies REST API (`/biostudies/api/v1/studies/<acc>`, search), file lists, HTTP/FTP/Aspera/Globus, OME-Zarr on EBI S3 | None | Per study; CC0 or CC BY common | REMBI metadata, file-list TSV with per-file attributes | Zarr yes; others over HTTP probably | **probed** (search API), docs |
| [HuBMAP](https://docs.hubmapconsortium.org/apis) | Healthy human atlas: CODEX, IMC, MxIF, H&E, AF microscopy | Large | OME-TIFF (processed), raw instrument output | Search and Entity APIs (Elasticsearch), Globus transfer, HuBMAP CLT | Public datasets: Globus (account needed for Globus transfer) | CC BY 4.0 for public data (memory) | Donor, sample and dataset entities; channel metadata; segmentation masks for processed CODEX | Globus no; an assets HTTP server exists (memory) | docs, memory |
| [Synapse (Sage)](https://www.synapse.org/) | Where many papers put imaging (CyCIF, IMC, Orion companions, HTAN releases, TOPACIO, Launonen 2024 and others in the knowledge base's [data catalog](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/data/datasets/catalog.md)) | Varies | OME-TIFF, MCD, CSV | REST API and Python client; file handles behind pre-signed S3 URLs | Free login and a personal access token; some projects need terms acceptance | Per project | Annotations on entities (key-values), wikis | Pre-signed URLs support ranges (memory), but tokens expire | memory, knowledge base catalog |

### Challenge and benchmark sets

| Source | What | Size | Formats | Access and API | Auth | Licence | Metadata and annotations | Range | Checked |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| [CAMELYON16 and 17](https://registry.opendata.aws/camelyon/) | Lymph node metastases in breast cancer: 399 slides (C16: normal, tumor, test) and 1,000 slides from 5 centres, 5 nodes per patient (C17) | C16 0.76 TB (1,366 objects); C17 2.98 TB (1,157 objects) | Generic tiled TIFF (converted with ASAP) | `s3://camelyon-dataset/CAMELYON16/` and `/CAMELYON17/` with `images/`, `annotations/`, `masks/`, `evaluation/`; also on grand-challenge and GigaDB | None | CC0 (license.txt in the bucket) | ASAP XML polygons (Tumor, Exclusion groups); masks; C16 `evaluation/reference.csv` (image, type, class, centre); C17 `stages.csv` (pN stage per patient, label per slide); `checksums.md5` | Yes | **probed** |
| [PANDA](https://panda.grand-challenge.org/data) | Prostate biopsies, Gleason grading, two centres | About 10,600 slides, roughly 400 GB (memory) | Generic tiled TIFF; label masks | Kaggle competition data (`kaggle competitions download`) | Kaggle account and acceptance of the competition rules | CC BY-SA-NC 4.0 (as the challenge page writes it) | `train.csv` (image id, data provider, ISUP grade, Gleason score); per-pixel label masks | No (Kaggle downloads are signed bulk files) | docs |
| [TIGER](https://tiger.grand-challenge.org/Data/) | Tumour-infiltrating lymphocytes in breast cancer: WSIROIS 195 slides (151 TCGA-BRCA), WSIBULK 93, WSITILS 82 | 182 GB, 5,633 objects | Multi-resolution TIFF at 0.5 µm/px (TCGA slides converted from SVS) | `s3://tiger-training` (us-west-2): `wsirois/`, `wsibulk/`, `wsitils/` | None | Annotations CC BY-NC 4.0; TCGA slides keep TCGA's terms | ASAP XML and TIFF masks (7 tissue classes), COCO boxes for lymphocytes and plasma cells, per-slide TIL scores CSV | Yes | **probed**, docs |
| AWS Open Data grand-challenge sets: [MONKEY, COBRA, LEOPARD, CHIMERA, REG2026, GRAPE](https://registry.opendata.aws/tag/computational-pathology/) | Kidney transplant biopsies (PAS), 7,000+ skin slides (basal cell carcinoma), prostate recurrence, multimodal prognosis, report generation, 1,523 lymph node slides (Guy's) | Not stated | Mostly TIFF | Public S3 buckets in the AWS Open Data registry | None | Per dataset, often CC BY-NC | Per challenge | Yes (S3) | docs (bucket names not yet read) |
| [ACROBAT](https://researchdata.se/en/catalogue/dataset/2022-190-1) | Breast cancer, 4,212 slides from 1,153 patients: one H&E plus 1 to 4 IHC (ER, PGR, HER2, KI67) per patient; **registration** set | 448.6 GiB in 7 zips (5 training parts of about 70 GB, validation 21.8 GB, test 68.1 GB) | Generic tiled TIFF at 10x and below (converted from NDPI with libvips) | Swedish National Data Service (SND) download | None | CC BY 4.0 | 37,000+ landmark pairs (evaluated on the challenge site); SHA1 checksums | No (zip archives) | docs |
| [ANHIR](https://anhir.grand-challenge.org/Data/) | Registration of consecutive stained sections: 50+ sets across 8 tissues | Originals 15k to 50k px wide, downscaled copies at 5 to 100% | JPG and PNG | grand-challenge download after registering and joining the challenge | grand-challenge account | CC BY-NC-SA | Landmarks as CSV (ImageJ convention); some withheld for evaluation | No | docs |
| Other well-known sets: BRACS, BCSS, MIDOG, PanNuke, Lizard, CoNIC, HER2 (Warwick), SPIDER, BEETLE | Mostly ROIs or patches, some WSIs | Varies | PNG, TIFF, SVS | Zenodo, FTP, grand-challenge | Varies | Varies, often NC | Per set | Varies | memory; patch sets are low priority because Patina is a slide viewer |

### Multiplex and spatial sets

| Source | What | Size | Formats | Access and API | Auth | Licence | Metadata and annotations | Range | Checked |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| [Orion CRC (Lin et al. 2023)](https://zenodo.org/records/7637988) | 40 colorectal cancers (CRC01 to CRC40): 19-channel Orion IF and H&E of the **same section**; registration pairs | 4.56 TB, 206 objects | OME-TIFF (zlib, 100+ GB each for IF), registered H&E OME-TIFF, mask OME-TIFF, single-cell CSV | `s3://lin-2023-orion-crc/data/CRCnn/` (us-east-1); index and scripts on Zenodo and GitHub | None | Code MIT; data terms per the paper (check before a catalog entry) | `markers.csv` (channel names), cell tables, masks | Yes | **probed** |
| [MCMICRO exemplars](https://mcmicro.org/datasets/) | CyCIF exemplar-001 (tonsil, 6 cycles), exemplar-002 (TMA), 003 | 8 GB, 80 objects; zips of 254 MB and 2.7 GB | OME-TIFF per cycle, illumination profiles, `markers.csv`, `data.yaml` | `s3://mcmicro/exemplars/` | None | Free for use (check exact terms) | Markers, cycle structure | Yes | **probed**; not used: the files are raw, unstitched cycles (dozens of fields each) and no stitched output is published |
| [HTAN multiplex in IDC](https://portal.imaging.datacommons.cancer.gov/about) | HMS t-CyCIF, OHSU mIHC, WUSTL IMC | 1.2 TB (HMS) plus smaller sets | DICOM WSI, MONOCHROME2 per channel | IDC buckets | None | CC BY 4.0 | Channel names in DICOM optical paths | Yes | **index** |
| [HEST-1k](https://huggingface.co/datasets/MahmoodLab/hest) | 1,276 spatial transcriptomics profiles with H&E slides, 26 organs, 25 cancer types | 2.01 TB | Pyramidal TIFF; `.h5ad`; Xenium parquet; CellViT segmentation | Hugging Face dataset repo (`huggingface_hub`), metadata `HEST_v1_3_0.csv` | Hugging Face account and accepting the terms (granted automatically) | CC BY-NC-SA 4.0 | Per-sample metadata, spot coordinates, tissue masks, nuclei | Yes once a token is sent (401 without) | **probed**, docs |
| IMC: Jackson, Fischer 2020 breast; Danenberg 2022 METABRIC ([Zenodo 5850952, 6036188](https://zenodo.org/records/5850952)) | Imaging mass cytometry of breast cancer TMAs | Tens of GB each | TIFF stacks, MCD, cell tables | Zenodo REST API (`/api/records/<id>`), files with MD5 | None | CC BY 4.0 (memory) | Panels, cell tables; METABRIC ids link to clinical data | Yes (Zenodo answers ranges) | **probed** (Zenodo ranges), memory |
| CODEX and MIBI: Schürch 2020 CRC (TCIA), Keren 2018 TNBC MIBI (Angelo lab), HuBMAP CODEX | Multiplex tissue atlases | Tens to hundreds of GB | TIFF stacks, OME-TIFF | TCIA (Aspera), lab sites, Globus | Varies | CC BY 4.0 for the TCIA set (memory) | Cell tables, segmentation | Mostly no | memory |
| 10x Genomics datasets | Visium, Visium HD and Xenium runs, each with an H&E (and some IF) image | 1 to 50 GB each | TIFF and OME-TIFF images; Zarr and parquet outputs | Direct HTTPS downloads from `cf.10xgenomics.com` | None (some need a form) | CC BY 4.0 (memory) | Spot or cell coordinates registered to the image | Probably (static files) | memory (refused here) |
| Papers in the knowledge base | 73 open and 18 Synapse datasets cited by the corpus, several of them CyCIF and IMC | — | — | [data catalog](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/data/datasets/catalog.md) | — | — | — | — | knowledge base |

### Format test data

| Source | What | Size | Access | Licence | Range | Checked |
| --- | --- | --- | --- | --- | --- | --- |
| [OpenSlide test data](https://openslide.cs.cmu.edu/download/openslide-testdata/) | One or more slides per vendor format (Aperio, Hamamatsu, MIRAX, Philips, Leica, Ventana, DICOM, Olympus, Zeiss) | About 10 GB | HTTPS; `index.json` with SHA-256 | CC0 or freely redistributable, per file | Yes (static files) | Already in [test-corpus/corpus.toml](https://github.com/jim-bo/patina/blob/main/test-corpus/corpus.toml); refused from the cloud container, fetched by CI |
| [OME sample images](https://ome-model.readthedocs.io/en/stable/ome-tiff/data.html) | OME-TIFF reference files (brightfield and fluorescence) | A few GB | HTTPS at downloads.openmicroscopy.org | Per image | Yes | In the corpus; refused here |
| Orion registration pairs | H&E and IF crops of Orion CRC01 made locally by `scripts/make-registration-pairs.py` | Derived | Built from the Orion bucket | As Orion | — | Already in the project |

### What stands out

- **IDC is the backbone.** It holds TCGA, CPTAC, GTEx and HTAN slides as
  DICOM, open, CC BY, with a parquet index that already has every series'
  collection, patient, licence, bucket URL and size, and free egress from
  both clouds. One adapter reaches 76,300 slides.
- **The same tissue exists in several sources as different bytes.** A TCGA
  slide is an SVS at the GDC, a DICOM series in IDC and a converted TIFF in
  TIGER (whose file names keep the TCGA barcode). Content fingerprints will
  rightly call them different slides; the catalog must link them as the same
  physical slide (see "Identity across sources").
- **Range reads work where it matters.** Every S3 and GCS bucket and Zenodo
  answered `206`. Zips, Kaggle, grand-challenge, Synapse, Globus and Aspera
  are download-only.
- **Checksums are uneven.** GDC (MD5 per file), GCS (MD5 header per object),
  Zenodo (MD5), CAMELYON (`checksums.md5`), ACROBAT (SHA1) and Hugging Face
  (SHA-256 for LFS files) publish them; plain S3 does not (multipart ETags are
  not MD5s), so Orion, MCMICRO and TIGER need a first-fetch hash pinned in the
  lock file.
- **Licences vary inside one source.** IDC tags each series; TIGER has CC BY-NC
  annotations on slides that keep TCGA's terms; PANDA, ANHIR and HEST are
  non-commercial and some are share-alike. Licence must be a per-slide fact
  in Patina, not a per-catalog one.

## Loading: the pieces

```
catalog entry (TOML, in this repo)          what the dataset is and where it lives
        │  patina catalog resolve
        ▼
lock file (TSV, one row per file)            URL, size, checksum, case, slide, role, licence
        │  = an import plan with URLs
        ▼
bulk import pipeline (Phase 12)              review → validate → fingerprint → place → PHI → organise
        │                    │
        ▼                    ▼
  stream in place       download into the data folder
  (range reads +        (zips, Kaggle, Synapse, Globus;
   block cache)          or the person's choice)
```

### The catalog entry

One TOML file per dataset under `catalog/` in this repository, reviewed by
pull request like any code. It holds only metadata we wrote; no slide data and
no copies of the source's own tables. Fields:

```toml
schema = 1                               # catalog format version
id = "camelyon16"
version = "2016.1"                        # the dataset's own release, or the date we pinned
title = "CAMELYON16: lymph node metastases in breast cancer"
homepage = "https://camelyon16.grand-challenge.org"
citation = "doi:10.1001/jama.2017.14585"
licence = "CC0-1.0"                       # SPDX; per-file overrides in [[files]] or from the source
terms = "none"                            # none | accept-on-source | login | request | controlled
modalities = ["brightfield"]
stains = ["H&E"]
size_bytes = 762_000_000_000              # from the last resolve
access = ["s3", "https"]                  # what the resolver may use, best first

[source]
adapter = "s3"                            # s3 | gcs | https-list | gdc | idc | zenodo | hf | bia | idr | synapse | kaggle | globus
bucket = "camelyon-dataset"
region = "us-east-1"
prefix = "CAMELYON16/"
anonymous = true
checksums = { file = "CAMELYON16/checksums.md5", kind = "md5" }

[layout]                                  # the study template (bulk import "Study templates")
slides = "images/{name}.tif"
case = "{name}"                           # C16 has one slide per patient
labels = { from = "name", pattern = "^(?P<label>normal|tumor|test)_(?P<n>\\d+)$" }
dataset = "{label}"                       # Patina datasets: normal, tumor, test

[[sidecar]]                               # tables joined onto slides as key-values
file = "evaluation/reference.csv"         # header: image,type,class,center
join = { column = "image", to = "{name}.tif" }
keys = { type = "camelyon.type", class = "camelyon.class", center = "camelyon.centre" }

[[annotations]]
files = "annotations/{name}.xml"          # present for tumour and some test slides only
format = "asap-xml"                       # asap-xml | geojson | qupath-geojson | label-mask | coco | dicom-ann | dicom-seg
classes = { Tumor = "Tumor", Exclusion = "Ignore" }   # ASAP group name -> Patina class

[[annotations]]
files = "masks/{name}_mask.tif"
format = "label-mask"
values = { 1 = "Tissue", 2 = "Tumor" }    # value meanings checked per dataset when the entry is written
```

Adapters that query rather than list (GDC, IDC, Zenodo, Hugging Face, BIA)
take a query instead of a prefix:

```toml
[source]
adapter = "idc"
index = "idc-index-data"                  # parquet index published by IDC; pinned by IDC release
release = "v25"
where = "Modality = 'SM' AND collection_id = 'tcga_luad'"
mirror = ["s3://idc-open-data", "gs://idc-open-data"]

[layout]
case = "{PatientID}"                      # TCGA-XX-XXXX
slide = "{ContainerIdentifier}"           # TCGA slide barcode, from sm_index
same_as = "tcga-slide:{ContainerIdentifier}"
```

A **group or person can keep their own catalog** (a folder of the same TOML
files) for private sources such as a hospital's S3 bucket; the format is the
same and nothing in it is public.

### The lock file

`patina catalog resolve camelyon16` asks the source for its files and writes
`camelyon16@2016.1.lock.tsv` next to the person's import plans:

| key | url | size | checksum | case | slide | role | dataset | licence | action |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| normal_001 | s3://camelyon-dataset/CAMELYON16/images/normal_001.tif | 1255854916 | md5:… | normal_001 | normal_001 | main | normal | CC0-1.0 | stream |
| normal_001.xml | … | … | md5:… | normal_001 | normal_001 | annotation | normal | CC0-1.0 | download |

These are the bulk import plan's columns (file, case, slide, dataset, tags,
pair, action, key) plus `url`, `size`, `checksum` and `licence`, so the plan
review, the job stages, dedup and the "already have it" checks are the ones
Phase 12 builds; the lock file *is* the plan for a public study. Rules:

- **Pinned.** A lock file names the catalog entry version, the source release
  (IDC v25, a GDC data release, an S3 listing date) and every file's size and
  checksum. Re-resolving later writes a new lock and shows the difference:
  files added, removed, or changed (CAMELYON17 replaced
  `patient_103_node_1.tif` after corruption; IDC gives a changed series a new
  UUID and keeps the old one).
- **Checksums.** Use the source's own (MD5 from GDC, GCS, Zenodo, CAMELYON;
  SHA1 from ACROBAT; SHA-256 from Hugging Face). Where the source has none
  (plain S3), record size and ETag at resolve time and the BLAKE3 content hash
  after the first full read ("trust on first fetch"), and say so in the lock.
- **Not published by us.** Lock files are generated on the person's computer.
  Small ones (under about 5,000 files) may be committed to `catalog/locks/`
  for reproducible tests, since they hold file names, sizes and hashes only;
  GDC and IDC locks are always generated.
- **Shareable.** A lock file is how a group says "this study used exactly
  these files": attach it to a project or a paper and anyone can rebuild the
  same project from the sources.

### Stream in place or download

| Mode | How | When |
| --- | --- | --- |
| **Stream** (default where the source allows) | The slide stays at its URL. Patina reads it through a byte source that turns reads into HTTP range requests, coalesces neighbouring ranges, and keeps a disk block cache in the person's data folder (size-capped, least recently used out) | S3, GCS, Zenodo, Hugging Face (with token), plain HTTPS that answers `206`; formats whose tiles can be found from a small header: OME-Zarr, DICOM WSI (one instance per level, frames by offset table), tiled TIFF, SVS, OME-TIFF, BigTIFF, NDPI |
| **Download** | The file is fetched whole into the data folder (resumable, checksum-verified), then opened as a local slide. It is still recorded as coming from its URL | Zips (ACROBAT, MCMICRO zips), Kaggle, grand-challenge, Synapse, Globus, Aspera; multi-file formats with many small parts (MRXS, VMS); striped (untiled) TIFF; slides the person will analyse heavily or use offline |
| **Pin** | A streamed slide whose cached blocks are kept and topped up to the whole file in the background, so it works offline | A person's choice per slide or project |

What streaming needs in Patina:

1. **A byte-source layer under the readers.** Today `OmeTiffSlide`,
   `OmeZarrSlide` and the TIFF parser open a `Path`. They need a small
   `ByteSource` trait (`len`, `read_at(offset, len)`) with local-file, HTTP
   and object-store implementations. `zarrs` already has HTTP and
   object-store storage adapters. wsi-rs 0.9.2 opens by path; whether it can
   take a reader needs checking, and if not, vendor formats stream through
   our own TIFF parser (SVS, generic TIFF, OME-TIFF) and download otherwise.
2. **DICOM WSI.** IDC slides are one `.dcm` per level. Read the header and the
   Basic Offset Table (or Extended Offset Table) with one range request each,
   then fetch frames by offset. Our corpus already passes DICOM through wsi-rs
   from local files.
3. **The fingerprint without the full file.** The bulk import quick
   fingerprint (size plus BLAKE3 of the first and last 4 MiB) needs two range
   reads, so a streamed slide has an identity from the start. The full
   content hash runs only when the slide is pinned or downloaded; until then
   the source checksum in the lock stands in.
4. **Latency.** A first tile needs the header plus one tile: two or three
   round trips (about 0.1 to 0.3 s each from a laptop to us-east-1). The tile
   cache and prefetch from Phase 1 hide the rest; the gate below measures it.
5. **The browser build** cannot read S3 directly without CORS; IDC's GCS
   bucket and Zenodo do send CORS headers for some paths (to check). The
   browser therefore streams through its Patina server (next section) or not
   at all.

### On a Patina server

A server registers public slides **in place**, the same way it registers
slides on a share: the "storage location" of the slide is the public URL. The
server streams from the source and caches blocks; it does not copy the
dataset into managed storage unless an administrator chooses download. This
keeps the owner's rule (we never host the data) while letting signed-in group
members open public slides in the browser, through the server, with the
server's permissions. Whether a server may pass tiles of public data to its
own signed-in users is a decision below; it must never expose them
anonymously or act as a public mirror.

## Mapping datasets into Patina's structure

Patina has a slide library, projects, datasets, slides, tags, key-values,
annotations, detections and registrations; Phase 12 proposes a case record.
A catalog entry's `[layout]` maps a public study onto them:

| Source concept | Patina | Examples |
| --- | --- | --- |
| Dataset (collection, challenge, paper) | Project, named from the catalog title, with the catalog id and version as project key-values | `tcga_luad (IDC v25)`, `CAMELYON16` |
| Split, centre, cohort, arm | Dataset inside the project | C16 normal/tumor/test, C17 centres, PANDA providers, ACROBAT train/valid/test |
| Patient, participant, donor | Case (Phase 12 option B) or `case` key on slides (option A) | TCGA participant barcode, C17 `patient_NNN`, ACROBAT case id, Orion `CRCnn` |
| Slide, series, image | Slide | GDC file, IDC series, Orion OME-TIFF |
| Stain, marker panel | Tag and key-value (`stain = H&E`); channel names from `markers.csv` or DICOM optical paths | ACROBAT ER/PGR/HER2/KI67, Orion 19 markers |
| Clinical and label tables | Key-values on case or slide, from sidecars with a declared join | `stages.csv`, PANDA `train.csv`, GDC clinical, IDC clinical index |
| Annotations | Annotations in the slide's annotation set, class names mapped | ASAP XML (CAMELYON, TIGER), GeoJSON, label masks (PANDA, CAMELYON), COCO boxes (TIGER), DICOM ANN/SEG (IDC) |
| Same-section or serial-section pairs | Pending registration rows (Phase 7 table), landmarks attached | Orion H&E and IF, ACROBAT H&E and IHC, ANHIR sets |
| Cells and features | Detections (Phase 4 format) when the table has coordinates | Orion and HTAN cell tables, HEST nuclei |
| Licence, citation, terms, source URL, source checksum | Per-slide provenance key-values, shown in slide info and carried into exports | every slide |

**Identity across sources.** Content fingerprints identify bytes. A catalog
can also declare a `same_as` key (for TCGA, the slide barcode such as
`TCGA-05-4244-01Z-00-DX1`), stored on the slide. Patina then links the GDC
SVS, the IDC DICOM series and the TIGER TIFF of one glass slide as "same
physical slide, different file", so annotations made on one can be offered on
the others (through an identity or registration transform) and a study does
not count the same tissue twice.

## Licences, terms and credentials

- **Shown, carried, never stripped.** Each slide's licence and citation are
  key-values from the lock; slide info shows them, exports and `.patina` files
  carry them, and the project shows a summary ("312 slides: 300 CC BY 4.0,
  12 CC BY-NC 4.0").
- **Non-commercial and share-alike flags.** A project that mixes NC or SA
  data shows a banner; export to a format that drops metadata warns.
- **Terms are accepted on the source's site, by the person.** Patina never
  clicks through a challenge's or Kaggle's rules. A catalog entry with
  `terms = "accept-on-source"` links to the page and waits for the person's
  credential to work.
- **Credentials are the person's own.** Hugging Face, Kaggle, Synapse and
  grand-challenge tokens go in the OS keychain (or server secrets) the way
  Phase 11 stores AI keys; they are sent only to their own host. Controlled
  data (dbGaP, GDC controlled tier) is out of scope.
- **PHI.** Public datasets are de-identified by their publishers, but Phase
  10's check still runs: label and macro images in older SVS files have
  carried text before. A slide from a catalog starts in PHI state `unknown`
  like any other.

## How it ties to bulk import and the test corpus

- **One pipeline.** A resolved lock file is a bulk import plan with URLs.
  Streaming is a new `place` option (`stream`) beside `in place`, `upload` and
  `copy`; downloading is `copy` from a URL. Jobs, resumption, dedup,
  validation and the in-process state on a server are Phase 12's.
- **Study templates from public studies (Phase 12e).** A catalog entry's
  `[layout]` is a study template with a source attached. Writing the entries
  for TCGA, CAMELYON, PANDA, TIGER, Orion CRC, MCMICRO, ACROBAT, HTAN and an
  IDR or BIA study is how the built-in templates get learned: each layout
  that generalises (TCGA barcodes, flat folder plus label table, case folders
  with markers.csv, H&E plus IHC per case) becomes a built-in template that
  also works on a hospital's own folders.
- **The test corpus becomes a catalog.** `test-corpus/corpus.toml` already
  has id, URL, SHA-256, archive and file glob per slide. It becomes a catalog
  with an `expect` field, and `scripts/fetch-corpus.py` becomes
  `patina catalog fetch --tier core`, so CI exercises the same resolver and
  download code people use. Its known problems (truncated BIF and LuCa
  downloads that change hash each time, no size check) are exactly what the
  lock file's size-then-checksum rule fixes.
- **Registration pairs.** The Orion pairs are a derived dataset: a catalog
  entry pointing at Orion with a local recipe (`make-registration-pairs.py`'s
  crop and warp) instead of new data. ACROBAT and ANHIR add real serial-section
  pairs with landmarks for the Phase 7 accuracy gate.
- **The study import assistant (12f)** can propose a catalog entry for a new
  public dataset the same way it proposes a plan for a folder: list the
  source, read the sidecar headers, ask what it cannot infer.

## Commands and agents

`catalog.list`, `catalog.show`, `catalog.resolve`, `catalog.plan` (lock file
to import plan with a filter, for example "only LUAD diagnostic slides with
stage III") and `catalog.import` join the command registry, so the MCP
server, the in-app assistant and the CLI use the same commands. Resolving is
read-only and safe for agents. Starting an import follows Phase 12's rule for
agents (the person starts large jobs), and downloads above a size the person
sets (default 50 GB) need their OK.

The CLI mirrors them: `patina catalog list`, `patina catalog resolve tcga-luad
--where "stage = 'III'"`, `patina import --plan tcga-luad@v25.lock.tsv
--place stream`.

## Proposed Phase 13: Public datasets

Needs Phase 12a (the desktop import pipeline). 13b can start in parallel with
12a; 13d replaces Phase 12e.

| Step | Scope | Gate |
| --- | --- | --- |
| 13a Catalog and resolver | Catalog TOML schema v1, lock file, resolvers for S3, GCS, plain HTTPS listings and Zenodo; `patina catalog list/show/resolve/fetch`; size-then-checksum verification; drift report; the test corpus moved onto it | `corpus.toml` expressed as a catalog fetches the same files with the same hashes on Linux and macOS CI; a truncated download is caught by size before hashing; re-resolving an unchanged source reports no drift |
| 13b Streaming | `ByteSource` trait under the TIFF, OME-TIFF and OME-Zarr readers and the DICOM path; HTTP and object-store sources with range coalescing and a disk block cache; quick fingerprint by range reads; pin to download | A CAMELYON16 slide and an IDC TCGA DICOM slide open over the network from a laptop: first tile under 2 s, the Phase 1 pan benchmark under 100 ms p95 after warm-up, pixels identical to a downloaded copy, and less than 5% of the file fetched for a 30-second pan |
| 13c Query adapters and credentials | IDC (parquet index, release-pinned), GDC (`/files` filters, MD5, `/data`), Hugging Face, Kaggle and Synapse with the person's tokens in the keychain; licence and terms per file; `catalog.*` commands | `tcga_luad` from IDC and the same cohort from GDC resolve to locks whose slides link by `same_as` barcode; a gated dataset without a token stops with a link to the terms page, not an error |
| 13d Public study templates | Catalog entries and layouts for TCGA (IDC and GDC), CAMELYON16/17, PANDA, TIGER, Orion CRC, MCMICRO, ACROBAT, HTAN (IDC), one IDR or BIA study; annotation import for ASAP XML, label masks, COCO and DICOM ANN | Each study imports from its entry with no hand edits; annotations land with the right classes (CAMELYON tumour polygons match the published masks to 1 pixel at level 5); a second import adds nothing |
| 13e Browse public data | **Browse public datasets…** on the start screen and in Import study: search the catalog, filter (collection, stain, organ, licence), see count, size and licence, choose stream or download, review the plan; server registration in place from public URLs | A person goes from the start screen to a 20-slide TCGA LUAD project, streamed, in under 3 minutes, and the same plan run on a server makes the slides openable in the browser for group members |

## Decisions

For the owner. The 13a/13b build (December 2026) assumed the recommended
answer to each; where it did not exercise one, it says so:

| # | Assumed | In the build |
| --- | --- | --- |
| 1 | Catalog in this repository under `catalog/` | Yes, compiled into the app; groups add their own folder |
| 2 | Stream where the source allows, download otherwise | Slides in TIFF-based formats stream; masks, tables and annotations are `download` |
| 3 | A server may stream public slides to its signed-in users | Not exercised: no server part yet |
| 4 | Non-commercial data allowed with labels | Not exercised: both first entries are CC0 or state no licence |
| 5 | The person's own tokens for gated sources | Yes for Hugging Face and Synapse, in the desktop app ([how](catalog.md#datasets-that-need-your-own-account)); Kaggle is not built |
| 6 | Commit locks for small datasets | Yes: `catalog/locks/` holds CAMELYON16 and Orion CRC |
| 7 | Link copies across sources by `same_as` | Not exercised: no second source of the same slides yet |
| 8 | Which first | CAMELYON16 and Orion CRC (asked for: open, on S3); TCGA through IDC next |
| 9 | Phase 13 after 12a, 13d replacing 12e | 13a and 13b went ahead of 12a, which the plan allowed for 13b |

The questions as first put:

1. **Where the catalog lives:** in this repository under `catalog/`
   (recommended: reviewed like code, versioned with the app, and the test
   corpus is already here), in its own repository, or in the knowledge base?
2. **Default mode:** stream where the source allows and download otherwise
   (recommended), or always download into the data folder?
3. **Server and public data:** may a Patina server stream public slides to
   its own signed-in users through its cache (recommended: yes, never
   anonymously and never as a mirror), or must every client fetch from the
   source itself?
4. **Non-commercial data in the built-in catalog:** include PANDA, TIGER
   annotations, ANHIR, HEST and similar with clear labels (recommended), or
   ship only CC0 and CC BY entries?
5. **Gated sources:** support the person's own Hugging Face, Kaggle and
   Synapse tokens in 13c (recommended), or open sources only for now?
6. **Committed lock files:** commit locks for small datasets so tests and
   papers are reproducible (recommended), or always resolve live?
7. **Same physical slide across sources:** link GDC, IDC and challenge
   copies by a `same_as` key (recommended), or treat them as unrelated slides?
8. **Which first:** recommended order is CAMELYON16 (CC0, S3, simple),
   TCGA through IDC (DICOM, the largest open pool), Orion CRC (multiplex and
   pairs), then ACROBAT (download-only, IHC pairs) and PANDA (Kaggle).
9. **Phase order:** Phase 13 after 12a, with 13d replacing 12e
   (recommended), or fold the whole of it into Phase 12?

## Sources

- NCI Imaging Data Commons: [CRDC overview](https://datacommons.cancer.gov/repository/imaging-data-commons), [AWS Open Data registry](https://registry.opendata.aws/nci-imaging-data-commons/); counts from `idc-index-data` 25.1.1 (`idc_index.parquet`, IDC v25).
- GDC: [Downloading files](https://docs.gdc.cancer.gov/API/Users_Guide/Downloading_Files); counts from the `/files` endpoint with `data_format = SVS`.
- HTAN: [HTAN data in the CRDC](https://www.cancer.gov/about-nci/organization/dcb/funding/resources/aacr-2025-htan-data-in-crdc), [accessing images via CDS](https://jen-dfci.github.io/htan_missing_manual/open_access/cds_imaging/).
- TCIA: [histopathology on TCIA](https://www.cancerimagingarchive.net/histopathology-imaging-on-tcia/), [CPTAC download notes](https://github.com/GeorgeBatch/TCIA-CPTAC-lung-histology-download).
- BioImage Archive: [Zarr and OME-Zarr](https://www.ebi.ac.uk/bioimage-archive/help-zarr/); BioStudies search API probed.
- HuBMAP: [APIs](https://docs.hubmapconsortium.org/apis).
- CAMELYON: `s3://camelyon-dataset` README, license.txt and listing.
- PANDA: [data page](https://panda.grand-challenge.org/data).
- TIGER: [data page](https://tiger.grand-challenge.org/Data/), [AWS registry](https://registry.opendata.aws/tiger/).
- AWS computational pathology datasets: [registry tag](https://registry.opendata.aws/tag/computational-pathology/).
- ACROBAT: [SND catalogue entry](https://researchdata.se/en/catalogue/dataset/2022-190-1).
- ANHIR: [data page](https://anhir.grand-challenge.org/Data/).
- Orion CRC: [Zenodo 7637988](https://zenodo.org/records/7637988); `s3://lin-2023-orion-crc` listing.
- MCMICRO: `s3://mcmicro/exemplars` listing; [datasets page](https://mcmicro.org/datasets/).
- HEST-1k: [Hugging Face dataset card](https://huggingface.co/datasets/MahmoodLab/hest).
- Knowledge base: [spatial-immuno-oncology data catalog](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/data/datasets/catalog.md).
