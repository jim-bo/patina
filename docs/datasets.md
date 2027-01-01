<!-- Generated from catalog/*.toml by crates/patina-catalog/tests/datasets_page.rs. Do not edit by hand: run
     PATINA_UPDATE_DOCS=1 cargo test -p patina-catalog --test datasets_page -->

# Datasets in the catalog

Patina's Data catalog lists 294 public datasets: 121,619 pathology slides and 176,904 CT, MRI and PET series, 148.6 TB in all. By default, slides stream from the bucket their publisher keeps, and a scan is fetched when you open it. You can also [keep a local copy](reference/catalog.md#keep-a-local-copy) of a whole study on your own disk or server.

To use one, open **File > Data catalog…** in the desktop app and search by name, body site, stain or image type, or use its id on the command line:

```sh
patina catalog search breast has:region-annotations
patina catalog show camelyon16      # description, citation, licence and file rules
```

[Public dataset catalog](reference/catalog.md) explains searching, adding slides to a project, downloading, and how to add a dataset.

A scan is one DICOM series. Sizes are the whole dataset's. A few slides are in more than one dataset.

- [Slides and scans](#slides-and-scans)
- [Slides](#slides)
- [Xenium runs](#xenium-runs)
- [Visium HD runs](#visium-hd-runs)
- [Scans](#scans)
- [Annotations that come with the slides](#annotations-that-come-with-the-slides)
- [Licences](#licences)
- [By body site](#by-body-site)

## Slides and scans

36 datasets hold both pathology slides and radiology scans. Not every patient has both; `patina catalog show` says how many do.

| Dataset | Id | Body site | Stain | Slides | Scan series | Scan types | Size | Licence |
| --- | --- | --- | --- | ---: | ---: | --- | ---: | --- |
| [CMB-AML: acute myeloid leukaemia](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cmb_aml) | `cmb-aml` | blood, bone marrow | Giemsa, H&E | 54 | 29 | CT, MRI | 217 GB | CC-BY-4.0 |
| [CMB-BRCA: breast cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cmb_brca) | `cmb-brca` | breast | H&E | 98 | 937 | CT, MRI, PET | 152 GB | CC-BY-4.0 |
| [CMB-CRC: colorectal cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cmb_crc) | `cmb-crc` | colon, rectum, peritoneum | H&E | 166 | 2,174 | CT, MRI, PET | 298 GB | CC-BY-4.0 |
| [CMB-GEC: gastro-oesophageal cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cmb_gec) | `cmb-gec` | esophagus, stomach | H&E | 20 | 216 | CT, MRI, PET | 34 GB | CC-BY-4.0 |
| [CMB-LCA: lung cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cmb_lca) | `cmb-lca` | lung, colon | H&E | 234 | 2,255 | CT, MRI, PET | 331 GB | CC-BY-4.0 |
| [CMB-MEL: melanoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cmb_mel) | `cmb-mel` | skin, lung | H&E | 116 | 580 | CT, PET, MRI | 170 GB | CC-BY-4.0 |
| [CMB-MML: multiple myeloma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cmb_mml) | `cmb-mml` | bone marrow, blood, bone | Giemsa, H&E | 529 | 857 | MRI, CT, PET | 2.8 TB | CC-BY-4.0 |
| [CMB-OV: ovarian cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cmb_ov) | `cmb-ov` | ovary, peritoneum, soft tissue, fallopian tube | H&E | 53 | 468 | CT, MRI | 119 GB | CC-BY-4.0 |
| [CMB-PCA: prostate cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cmb_pca) | `cmb-pca` | prostate, lung | H&E | 66 | 295 | CT, MRI, PET | 64 GB | CC-BY-4.0 |
| [CPTAC-AML: acute myeloid leukaemia](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_aml) | `cptac-aml` | bone marrow | H&E | 122 | 39 | CT | 425 GB | CC-BY-4.0 |
| [CPTAC-CCRCC: clear cell renal cell carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_ccrcc) | `cptac-ccrcc` | kidney | H&E | 782 | 787 | CT, MRI | 277 GB | CC-BY-4.0 |
| [CPTAC-CM: cutaneous melanoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_cm) | `cptac-cm` | skin | H&E | 411 | 230 | CT, MRI, PET | 167 GB | CC-BY-4.0 |
| [CPTAC-LSCC: lung squamous cell carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_lscc) | `cptac-lscc` | lung | H&E | 1,081 | 204 | CT, PET | 510 GB | CC-BY-4.0 |
| [CPTAC-LUAD: lung adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_luad) | `cptac-luad` | lung | H&E | 1,137 | 374 | CT, PET, MRI | 521 GB | CC-BY-4.0 |
| [CPTAC-PDA: pancreatic ductal adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_pda) | `cptac-pda` | pancreas | H&E | 557 | 1,003 | CT, MRI, PET | 170 GB | CC-BY-4.0 |
| [CPTAC-SAR: sarcomas](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_sar) | `cptac-sar` | soft tissue | H&E | 305 | 239 | MRI, CT, PET | 99 GB | CC-BY-4.0 |
| [CPTAC-UCEC: endometrial carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_ucec) | `cptac-ucec` | uterus | H&E | 883 | 1,806 | MRI, CT, PET | 253 GB | CC-BY-4.0 |
| [ICDC-Glioma: canine brain tumours](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=icdc_glioma) | `icdc-glioma` | brain | H&E | 84 | 637 | MRI | 194 GB | CC-BY-4.0 |
| [TCGA-BLCA: bladder urothelial carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_blca) | `tcga-blca` | bladder | H&E | 926 | 801 | CT, MRI, PET | 931 GB | CC-BY-3.0 |
| [TCGA-BRCA: invasive breast carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_brca) | `tcga-brca` | breast | H&E | 3,111 | 1,731 | MRI | 1.8 TB | CC-BY-3.0 |
| [TCGA-CESC: cervical squamous cell carcinoma and adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_cesc) | `tcga-cesc` | cervix | H&E | 604 | 488 | MRI | 339 GB | CC-BY-3.0 |
| [TCGA-COAD: colon adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_coad) | `tcga-coad` | colon | H&E | 1,442 | 59 | CT | 462 GB | CC-BY-3.0 |
| [TCGA-ESCA: oesophageal carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_esca) | `tcga-esca` | esophagus | H&E | 396 | 107 | CT | 253 GB | CC-BY-3.0 |
| [TCGA-KICH: chromophobe renal cell carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_kich) | `tcga-kich` | kidney | H&E | 326 | 94 | CT, MRI | 319 GB | CC-BY-3.0 |
| [TCGA-KIRC: clear cell renal cell carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_kirc) | `tcga-kirc` | kidney | H&E | 2,173 | 2,213 | CT, MRI | 922 GB | CC-BY-3.0 |
| [TCGA-KIRP: papillary renal cell carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_kirp) | `tcga-kirp` | kidney | H&E | 773 | 338 | MRI, CT, PET | 432 GB | CC-BY-3.0 |
| [TCGA-LIHC: hepatocellular carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_lihc) | `tcga-lihc` | liver | H&E | 870 | 1,484 | MRI, CT, PET | 698 GB | CC-BY-3.0 |
| [TCGA-LUAD: lung adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_luad) | `tcga-luad` | lung | H&E | 1,608 | 413 | CT, PET | 665 GB | CC-BY-3.0 |
| [TCGA-LUSC: lung squamous cell carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_lusc) | `tcga-lusc` | lung | H&E | 1,612 | 206 | CT, PET | 640 GB | CC-BY-3.0 |
| [TCGA-OV: ovarian serous cystadenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_ov) | `tcga-ov` | ovary | H&E | 1,481 | 649 | CT, MRI | 516 GB | CC-BY-3.0 |
| [TCGA-PRAD: prostate adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_prad) | `tcga-prad` | prostate | H&E | 1,172 | 193 | MRI, CT, PET | 614 GB | CC-BY-3.0 |
| [TCGA-READ: rectal adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_read) | `tcga-read` | rectum | H&E | 530 | 30 | MRI, CT | 143 GB | CC-BY-3.0 |
| [TCGA-SARC: sarcomas](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_sarc) | `tcga-sarc` | soft tissue | H&E | 890 | 28 | MRI, CT | 1.2 TB | CC-BY-3.0 |
| [TCGA-STAD: stomach adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_stad) | `tcga-stad` | stomach | H&E | 1,197 | 257 | CT | 710 GB | CC-BY-3.0 |
| [TCGA-THCA: thyroid carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_thca) | `tcga-thca` | thyroid | H&E | 1,158 | 24 | CT, PET | 766 GB | CC-BY-3.0 |
| [TCGA-UCEC: endometrial carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_ucec) | `tcga-ucec` | uterus | H&E | 1,371 | 676 | CT, MRI, PET | 1.1 TB | CC-BY-3.0 |

## Slides

106 datasets.

| Dataset | Id | Body site | Stain | Slides | Size | Licence |
| --- | --- | --- | --- | ---: | ---: | --- |
| [ACROBAT: breast cancer in H&E and IHC, for registration](https://researchdata.se/en/catalogue/dataset/2022-190-1) | `acrobat` | breast | H&E, IHC | 4,212 | 517 GB | CC-BY-4.0 |
| [ALCHEMIST: resected lung cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=alchemist_alch) | `alchemist-alch` | lung | H&E | 1,349 | 2.1 TB | CC-BY-4.0 |
| [AURORA US: primary breast cancers and their metastases](https://www.cancerimagingarchive.net/collection/aurora-metastatic-breast-multiomics/) | `aurora-metastatic-breast` | breast | H&E | 225 | 98 GB | CC-BY-4.0 |
| [Bladder cancer tissue microarray cores: 25-channel PhenoCycler](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD4471) | `bladder-phenocycler` | bladder | Multiplex IF | 198 | 9 GB | CC-BY-4.0 |
| [Bone marrow smears in childhood leukaemia](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=bonemarrowwsi_pediatricleukemia) | `bonemarrowwsi-pediatricleukemia` | bone marrow | Giemsa | 246 | 2.4 TB | CC-BY-4.0 |
| [Brain metastases of lung cancer: slides](https://www.cancerimagingarchive.net/collection/brain-mets-lung-mri-path-segs/) | `brain-mets-lung-slides` | brain, lung | H&E | 111 | 20 GB | CC-BY-4.0 |
| [Breast cancer: ALDH1A3, FOXA1 and T cells in multiplex immunofluorescence](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD3055) | `breast-aldh1a3-foxa1` | breast | Multiplex IF | 106 | 467 GB | CC0-1.0 |
| [CAMELYON16: lymph node metastases in breast cancer](https://camelyon16.grand-challenge.org) | `camelyon16` | lymph node, breast | H&E | 399 | 762 GB | CC0-1.0 |
| [CAMELYON17: lymph node metastases, five hospitals](https://camelyon17.grand-challenge.org) | `camelyon17` | lymph node, breast | H&E | 1,000 | 3.0 TB | CC0-1.0 |
| [CATCH: canine skin tumours](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=catch) | `catch` | skin | H&E | 350 | 571 GB | CC-BY-4.0 |
| [CCDI-MCI: childhood cancers](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ccdi_mci) | `ccdi-mci` | 51 body sites | H&E | 4,576 | 4.7 TB | CC-BY-4.0 |
| [CCG-CUPP: cancers of unknown primary](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ccg_cupp) | `ccg-cupp` | 12 body sites | H&E | 291 | 433 GB | CC-BY-4.0 |
| [CGCI-BLGSP: Burkitt lymphoma with IHC](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cgci_blgsp) | `cgci-blgsp` | 24 body sites | IHC, H&E, Giemsa, ISH | 1,933 | 1.6 TB | CC-BY-4.0 |
| [CHIMERA: prostate and bladder cancer outcomes](https://chimera.grand-challenge.org/) | `chimera` | prostate, bladder | H&E | 548 | 1.2 TB | CC-BY-NC-SA-4.0 |
| [COBRA: basal cell carcinoma and other skin biopsies](https://daangeijs.github.io/cobra/) | `cobra-bcc` | skin | H&E | 5,147 | 211 GB | CC-BY-NC-SA-4.0 |
| [COBRA: basal cell carcinoma resections](https://daangeijs.github.io/cobra/) | `cobra-resections` | skin | H&E | 496 | 286 GB | CC-BY-NC-SA-4.0 |
| [COBRA: skin biopsies with rarer tumours](https://daangeijs.github.io/cobra/) | `cobra-ood` | skin | H&E | 1,248 | 95 GB | CC-BY-NC-SA-4.0 |
| [Colorectal cancer biopsies from a copanlisib and nivolumab trial: Orion and CyCIF](https://doi.org/10.1038/s41467-026-72985-6) | `cycif-pik3ca-colorectal` | colon, rectum | Multiplex IF | 102 | 917 GB | Not stated |
| [CPTAC-BRCA: breast cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_brca) | `cptac-brca` | breast | H&E | 653 | 123 GB | CC-BY-4.0 |
| [CPTAC-COAD: colon adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_coad) | `cptac-coad` | colon | H&E | 372 | 70 GB | CC-BY-4.0 |
| [CPTAC-GBM: glioblastoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_gbm) | `cptac-gbm` | brain | H&E | 462 | 101 GB | CC-BY-4.0 |
| [CPTAC-HNSCC: head and neck squamous cell carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_hnscc) | `cptac-hnscc` | head and neck | H&E | 390 | 111 GB | CC-BY-4.0 |
| [CPTAC-OV: ovarian serous cystadenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_ov) | `cptac-ov` | ovary | H&E | 222 | 58 GB | CC-BY-4.0 |
| [EAGLE: lung adenocarcinoma, frozen sections](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cddp_eagle_1) | `cddp-eagle-1` | lung | H&E | 49 | 23 GB | CC-BY-4.0 |
| [Ependymoma with HER2 expression: CyCIF](https://zenodo.org/records/20328494) | `cycif-ependymoma` | central nervous system | Multiplex IF | 3 | 40 GB | CC-BY-4.0 |
| [FHCC-PTRC-Melanoma: melanoma before immunotherapy](https://www.cancerimagingarchive.net/collection/fhcc-ptrc-melanoma/) | `fhcc-ptrc-melanoma` | skin, lung, lymph node | H&E | 179 | 97 GB | CC-BY-4.0 |
| [GRAPE: lymph nodes of breast cancer patients](https://registry.opendata.aws/guys-breast-cancer-lymph-nodes) | `grape-lns` | lymph node | H&E | 1,523 | 1.7 TB | CC-BY-NC-SA-4.0 |
| [GTEx: normal tissue from 40 body sites](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=gtex) | `gtex` | 30 body sites | H&E | 25,503 | 8.6 TB | CC-BY-4.0 |
| [HANCOCK: head and neck cancer, H&E and IHC](https://hancock.research.fau.eu/) | `hancock` | head and neck, lymph node | H&E, IHC | 1,446 | 4.7 TB | CC-BY-4.0 |
| [HCMI: tumours behind patient-derived models](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=hcmi_cmdc) | `hcmi-cmdc` | 29 body sites | H&E | 810 | 372 GB | CC-BY-4.0 |
| [HE-vs-MPM: ductal carcinoma in situ with microinvasion](https://www.cancerimagingarchive.net/collection/he-vs-mpm/) | `he-vs-mpm` | breast | H&E, IHC | 24 | 40 GB | CC-BY-4.0 |
| [HER2 tumor ROIs: breast cancer by HER2 status](https://www.cancerimagingarchive.net/collection/her2-tumor-rois/) | `her2-tumor-rois` | breast | H&E | 277 | 40 GB | CC-BY-4.0 |
| [HEST-1k: H&E slides paired with spatial transcriptomics](https://huggingface.co/datasets/MahmoodLab/hest) | `hest-1k` |  | H&E | 1,276 | 1.1 TB | CC-BY-NC-SA-4.0 |
| [HTAN Boston University: lung, H&E](https://humantumoratlas.org/explore) | `htan-bu-he` | lung | H&E | 1,015 | 560 GB | CC-BY-4.0 |
| [HTAN Boston University: lung, multiplex](https://humantumoratlas.org/explore) | `htan-bu-multiplex` | lung | Multiplex IF, Multiplex mass imaging | 46 | 228 GB | CC-BY-4.0 |
| [HTAN CHOP: childhood tumours, multiplex](https://humantumoratlas.org/explore) | `htan-chop-multiplex` | abdomen | Multiplex IF | 14 | 353 GB | CC-BY-4.0 |
| [HTAN DFCI: melanoma and breast cancer, multiplex](https://humantumoratlas.org/explore) | `htan-dfci-multiplex` | 6 body sites | Multiplex IF | 145 | 144 GB | CC-BY-4.0 |
| [HTAN Duke: breast sections, H&E](https://humantumoratlas.org/explore) | `htan-duke-he` | breast | H&E | 282 | 130 GB | CC-BY-4.0 |
| [HTAN Duke: breast tissue microarray cores, H&E](https://humantumoratlas.org/explore) | `htan-duke-cores` | breast | H&E | 662 | 146 GB | CC-BY-4.0 |
| [HTAN Duke: breast, multiplexed ion beam imaging](https://humantumoratlas.org/explore) | `htan-duke-multiplex` | breast | Multiplex mass imaging | 125 | 832 MB | CC-BY-4.0 |
| [HTAN Harvard: colorectal, fallopian tube and skin, H&E](https://humantumoratlas.org/explore) | `htan-hms-he` | 6 body sites | H&E | 129 | 495 GB | CC-BY-4.0 |
| [HTAN Harvard: colorectal, fallopian tube and skin, multiplex](https://humantumoratlas.org/explore) | `htan-hms-multiplex` | 6 body sites | Multiplex IF | 517 | 20.0 TB | CC-BY-4.0 |
| [HTAN HTAPP: breast cancer and neuroblastoma, multiplexed ion beam imaging](https://humantumoratlas.org/explore) | `htan-htapp-multiplex` | 6 body sites | Multiplex mass imaging | 117 | 12 GB | CC-BY-4.0 |
| [HTAN HTAPP: breast cancer, H&E](https://humantumoratlas.org/explore) | `htan-htapp-he` | breast | H&E | 10 | 2 GB | CC-BY-4.0 |
| [HTAN HTAPP: tissue images from Visium, lung cancer](https://humantumoratlas.org/explore) | `htan-visium-lung` | lung | H&E | 27 | 10 GB | Not stated |
| [HTAN HTAPP: tissue images from Visium, ovarian cancer](https://humantumoratlas.org/explore) | `htan-visium-ovary` | ovary | H&E | 33 | 14 GB | Not stated |
| [HTAN MSK: colorectal and lung tumours, multiplex](https://humantumoratlas.org/explore) | `htan-msk-multiplex` | colon, rectum, lung, small intestine | Multiplex IF, Multiplex mass imaging | 1,408 | 1.2 TB | CC-BY-4.0 |
| [HTAN OHSU: breast cancer, multiplex and IHC](https://humantumoratlas.org/explore) | `htan-ohsu-multiplex` | breast | Multiplex IHC, Multiplex IF, IHC | 555 | 1.9 TB | CC-BY-4.0 |
| [HTAN OHSU: electron microscopy overviews of breast cancer](https://humantumoratlas.org/explore) | `htan-em-overviews` | breast |  | 21 | 463 GB | Not stated |
| [HTAN OHSU: electron microscopy stacks of breast cancer](https://humantumoratlas.org/explore) | `htan-em-stacks` | breast |  | 22 | 638 MB | Not stated |
| [HTAN SARDANA: one colorectal cancer in many methods, multiplex](https://humantumoratlas.org/explore) | `htan-tnp-sardana-multiplex` | colon, head and neck | Multiplex IF, Multiplex IHC, IHC | 229 | 6.1 TB | CC-BY-4.0 |
| [HTAN SARDANA: one colorectal cancer, CyCIF and H&E](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=htan_tnp_sardana) | `htan-tnp-sardana` | colon | H&E, Multiplex IF | 2 | 44 GB | CC-BY-4.0 |
| [HTAN SARDANA: sections of one colorectal cancer, H&E](https://humantumoratlas.org/explore) | `htan-tnp-sardana-he` | colon | H&E | 22 | 253 GB | CC-BY-4.0 |
| [HTAN shared specimens (SRRS): colon, lung and skin, H&E](https://humantumoratlas.org/explore) | `htan-srrs-he` | colon, lung, limbs, skin | H&E | 143 | 290 GB | CC-BY-4.0 |
| [HTAN Stanford: colon, multiplex](https://humantumoratlas.org/explore) | `htan-stanford-multiplex` | colon | Multiplex IF | 29 | 25 GB | CC-BY-4.0 |
| [HTAN TNP: breast cancer tissue microarrays, multiplex](https://humantumoratlas.org/explore) | `htan-tnp-tma-multiplex` | breast, small intestine, head and neck | Multiplex IF, Multiplex IHC | 1,299 | 2.0 TB | CC-BY-4.0 |
| [HTAN Vanderbilt: colorectal, H&E](https://humantumoratlas.org/explore) | `htan-vanderbilt-he` | colon | H&E | 50 | 181 GB | CC-BY-4.0 |
| [HTAN Vanderbilt: colorectal, multiplex](https://humantumoratlas.org/explore) | `htan-vanderbilt-multiplex` | colon | Multiplex IF | 280 | 1.2 TB | CC-BY-4.0 |
| [HTAN Vanderbilt: tissue images from Visium, colorectal polyps and cancers](https://humantumoratlas.org/explore) | `htan-visium-vanderbilt` | colon | H&E | 41 | 139 GB | Not stated |
| [HTAN Washington University: pancreas, breast and colon, multiplex](https://humantumoratlas.org/explore) | `htan-wustl-multiplex` | pancreas, breast, colon, kidney | Multiplex mass imaging, Multiplex IF | 139 | 112 GB | CC-BY-4.0 |
| [HTAN Washington University: pancreatic cancer, H&E](https://humantumoratlas.org/explore) | `htan-wustl-he` | pancreas | H&E | 72 | 8 GB | CC-BY-4.0 |
| [HTAN WUSTL: tissue images from Visium, several cancers](https://humantumoratlas.org/explore) | `htan-visium-wustl` | 9 body sites | H&E | 132 | 155 GB | Not stated |
| [HTAN-HMS: colorectal cancer, cyclic immunofluorescence](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=htan_hms) | `htan-hms` | colon, rectum | Multiplex IF | 16 | 1.2 TB | CC-BY-4.0 |
| [HTAN-OHSU: one metastatic breast cancer, multiplex](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=htan_ohsu) | `htan-ohsu` | breast, bone, liver | Multiplex IHC, Multiplex IF | 61 | 332 GB | CC-BY-4.0 |
| [HTAN-Vanderbilt: colon polyps and precancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=htan_vanderbilt) | `htan-vanderbilt` | colon, rectum | H&E | 30 | 69 GB | CC-BY-4.0 |
| [HTAN-WUSTL: pancreatic cancer, multiplex and H&E](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=htan_wustl) | `htan-wustl` | pancreas | Multiplex mass imaging, H&E | 150 | 12 GB | CC-BY-4.0 |
| [HTMCP: HIV+ cervical cancer with IHC](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cgci_htmcp_cc) | `cgci-htmcp-cc` | cervix | IHC, H&E | 525 | 148 GB | CC-BY-4.0 |
| [HTMCP: HIV+ large B-cell lymphoma with IHC](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cgci_htmcp_dlbcl) | `cgci-htmcp-dlbcl` | 7 body sites | IHC, H&E, ISH | 496 | 545 GB | CC-BY-4.0 |
| [HTMCP: HIV+ lung cancer with IHC](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cgci_htmcp_lc) | `cgci-htmcp-lc` | lung, prostate | IHC, H&E | 84 | 88 GB | CC-BY-4.0 |
| [In-transit melanoma metastases: CyCIF](https://doi.org/10.1101/2025.10.01.679282) | `cycif-in-transit-melanoma` | skin | Multiplex IF | 39 | 10.9 TB | Not stated |
| [LEOPARD: prostate cancer recurrence](https://leopard.grand-challenge.org/) | `leopard` | prostate | H&E | 508 | 2.1 TB | CC-BY-NC-SA-4.0 |
| [MONKEY: inflammation in kidney transplant biopsies (PAS and IHC)](https://monkey.grand-challenge.org/) | `monkey` | kidney | PAS, IHC | 249 | 115 GB | CC-BY-NC-SA-4.0 |
| [Multi-Scanner SCC: canine skin tumours on five scanners](https://zenodo.org/records/7418555) | `multi-scanner-scc` | skin | H&E | 220 | 12 GB | CC-BY-4.0 |
| [NADT-Prostate: prostate cancer biopsies in H&E and IHC](https://www.cancerimagingarchive.net/collection/nadt-prostate/) | `nadt-prostate` | prostate | H&E, IHC | 1,404 | 1.5 TB | CC-BY-4.0 |
| [Neuroblastoma: CD8 IHC](https://zenodo.org/records/21842475) | `neuroblastoma-cd8` | site not stated | IHC | 58 | 35 GB | CC-BY-4.0 |
| [NLST: lung cancers found by CT screening](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=nlst) | `nlst` | lung | H&E | 1,259 | 868 GB | CC-BY-3.0 |
| [Oral cancer: 7-colour multiplex immunofluorescence](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD1352) | `oral-cancer-multiplex` | head and neck | Multiplex IF | 39 | 312 GB | CC-BY-4.0 |
| [Orion CRC: 19-plex immunofluorescence and H&E of the same section](https://www.tissue-atlas.org/atlas-datasets/lin-chen-campton-2023/) | `orion-crc` | colon, rectum | Multiplex IF, H&E | 82 | 4.6 TB | Not stated |
| [Ovarian Bevacizumab Response: ovarian cancer slides](https://www.cancerimagingarchive.net/collection/ovarian-bevacizumab-response/) | `ovarian-bevacizumab-response` | ovary | H&E | 286 | 270 GB | CC-BY-4.0 |
| [PDXNet: patient-derived xenografts](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=pdxnet) | `pdxnet` | 18 body sites | H&E | 919 | 126 GB | CC-BY-4.0 |
| [Post-NAT-BRCA: breast cancer after neoadjuvant therapy](https://www.cancerimagingarchive.net/collection/post-nat-brca/) | `post-nat-brca` | breast | H&E | 96 | 45 GB | CC-BY-3.0 |
| [Primary prostate cancer: CyCIF and H&E](https://doi.org/10.1101/2025.09.21.677465) | `cycif-prostate` | prostate | Multiplex IF, H&E | 58 | 2.6 TB | Not stated |
| [PTRC-HGSOC: high-grade serous ovarian carcinoma, platinum response](https://www.cancerimagingarchive.net/collection/ptrc-hgsoc/) | `ptrc-hgsoc` | ovary | H&E | 348 | 129 GB | CC-BY-4.0 |
| [REG2026: slides with pathology reports, seven organs](https://reg2026.grand-challenge.org/) | `reg-2026` |  | H&E | 11,570 | 2.5 TB | CC-BY-NC-SA-4.0 |
| [Rhabdomyosarcoma, for mutation prediction](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=rms_mutation_prediction) | `rms-mutation-prediction` | 29 body sites | H&E | 419 | 3.4 TB | CC-BY-4.0 |
| [Skin reactions to checkpoint inhibitors: CyCIF, IHC and H&E](https://doi.org/10.5281/zenodo.10667954) | `cycif-skin-toxicity` | skin | Multiplex IF, H&E, IHC | 19 | 84 GB | CC-BY-4.0 |
| [SLN-Breast: axillary lymph nodes from breast cancer patients](https://www.cancerimagingarchive.net/collection/sln-breast/) | `sln-breast` | lymph node, breast | H&E | 130 | 56 GB | CC-BY-3.0 |
| [SurGen: colorectal cancer with genetic markers](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD1285) | `surgen` | colon, rectum, liver, peritoneum | H&E | 1,020 | 4.3 TB | CC-BY-4.0 |
| [TCGA-ACC: adrenocortical carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_acc) | `tcga-acc` | adrenal gland | H&E | 323 | 431 GB | CC-BY-3.0 |
| [TCGA-CHOL: cholangiocarcinoma](https://portal.gdc.cancer.gov/projects/TCGA-CHOL) | `tcga-chol` | bile duct | H&E | 110 | 95 GB | Not stated |
| [TCGA-DLBC: diffuse large B-cell lymphoma](https://portal.gdc.cancer.gov/projects/TCGA-DLBC) | `tcga-dlbc` | lymph node | H&E | 103 | 54 GB | Not stated |
| [TCGA-GBM: glioblastoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_gbm) | `tcga-gbm` | brain | H&E | 2,053 | 655 GB | CC-BY-3.0 |
| [TCGA-HNSC: head and neck squamous cell carcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_hnsc) | `tcga-hnsc` | head and neck | H&E | 1,263 | 574 GB | CC-BY-3.0 |
| [TCGA-LGG: lower grade glioma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_lgg) | `tcga-lgg` | brain | H&E | 1,572 | 1.2 TB | CC-BY-3.0 |
| [TCGA-MESO: mesothelioma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_meso) | `tcga-meso` | pleura | H&E | 175 | 115 GB | CC-BY-3.0 |
| [TCGA-PAAD: pancreatic adenocarcinoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_paad) | `tcga-paad` | pancreas | H&E | 466 | 317 GB | CC-BY-3.0 |
| [TCGA-PCPG: phaeochromocytoma and paraganglioma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_pcpg) | `tcga-pcpg` | adrenal gland | H&E | 385 | 355 GB | CC-BY-3.0 |
| [TCGA-SKCM: melanoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_skcm) | `tcga-skcm` | skin | H&E | 950 | 739 GB | CC-BY-3.0 |
| [TCGA-TGCT: testicular germ cell tumours](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_tgct) | `tcga-tgct` | testis | H&E | 413 | 473 GB | CC-BY-3.0 |
| [TCGA-THYM: thymoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_thym) | `tcga-thym` | thymus | H&E | 318 | 327 GB | CC-BY-3.0 |
| [TCGA-UCS: uterine carcinosarcoma](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=tcga_ucs) | `tcga-ucs` | uterus | H&E | 154 | 168 GB | CC-BY-3.0 |
| [TCGA-UVM: uveal melanoma](https://portal.gdc.cancer.gov/projects/TCGA-UVM) | `tcga-uvm` | eye | H&E | 150 | 97 GB | Not stated |
| [TCGA: patients with radiology and pathology](https://portal.gdc.cancer.gov/) | `tcga-rad-path` | kidney, lung, prostate | H&E | 3 | 4 GB | Not stated |
| [Thyroid: nerves in PGP9.5 IHC](https://zenodo.org/records/4459863) | `thyroid-pgp95` | thyroid | IHC | 22 | 17 GB | CC-BY-4.0 |
| [TIGER: tumour-infiltrating lymphocytes in breast cancer](https://tiger.grand-challenge.org/Data/) | `tiger` | breast | H&E | 370 | 164 GB | CC-BY-NC-4.0 |
| [UPenn-GBM: glioblastoma slides](https://www.cancerimagingarchive.net/collection/upenn-gbm/) | `upenn-gbm-slides` | brain | H&E | 71 | 159 GB | CC-BY-4.0 |

## Xenium runs

80 datasets with 990 [Xenium runs](xenium.md): an image of the section with its cells and the transcripts of each gene in them. A run is downloaded when you open it. The size is what Patina fetches, which is less than the publisher's.

| Dataset | Id | Body site | Runs | Size | Licence |
| --- | --- | --- | ---: | ---: | --- |
| [10x Genomics: example Xenium runs of human cancers](https://www.10xgenomics.com/datasets) | `xenium-10x` | 13 body sites | 35 | 127 GB | CC-BY-4.0 |
| [Xenium: acute myeloid leukaemia: bone marrow tissue microarrays](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE359586) | `xenium-aml-marrow-tma` | bone marrow | 3 | 52 GB | Not stated |
| [Xenium: basal cell and squamous cell carcinoma of the skin](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE306130) | `xenium-skin-bcc-scc` | skin | 14 | 98 GB | Not stated |
| [Xenium: basal cell carcinoma before and after PD-1 blockade](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE291246) | `xenium-bcc-anti-pd1` | skin, lymph node | 17 | 46 GB | Not stated |
| [Xenium: bone marrow of myeloma patients after BCMA CAR T cell therapy](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE288340) | `xenium-myeloma-after-cart` | bone marrow | 19 | 55 GB | Not stated |
| [Xenium: brain beside glioblastoma after ultrasound](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE339006) | `xenium-gbm-peritumoral-ultrasound` | brain | 10 | 42 GB | Not stated |
| [Xenium: brain metastases of breast cancer](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE325935) | `xenium-breast-brain-mets` | brain | 4 | 53 GB | Not stated |
| [Xenium: brain organoids engineered to become glioblastoma](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE283497) | `xenium-gbm-engineered-organoids` | brain | 6 | 16 GB | Not stated |
| [Xenium: brain tissue with lymphoma, metastases, glioblastoma or inflammation](https://zenodo.org/records/14510199) | `xenium-brain-csf` | brain | 6 | 30 GB | CC-BY-4.0 |
| [Xenium: breast cancer, fresh frozen](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE319940) | `xenium-breast-xen-spat` | breast | 6 | 22 GB | Not stated |
| [Xenium: clear cell renal cell carcinoma: tumour core and edge](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD4387) | `xenium-ccrcc-5k` | kidney | 42 | 107 GB | CC0-1.0 |
| [Xenium: colorectal cancer resistant to KRAS G12C treatment](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE308699) | `xenium-crc-kras-g12c` | colon, lung, liver, soft tissue | 5 | 7 GB | Not stated |
| [Xenium: colorectal cancer: core, margin and adjacent tissue](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD2208) | `xenium-crc-neutrophils` | colon, rectum | 19 | 72 GB | CC-BY-4.0 |
| [Xenium: colorectal cancer: tumour core and border with uninvolved mucosa](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE352247) | `xenium-crc-interface` | colon, rectum | 2 | 44 GB | Not stated |
| [Xenium: cystic tumours of the pancreas that can become cancer (IPMN)](https://doi.org/10.6084/m9.figshare.30364441.v1) | `xenium-ipmn-tma` | pancreas | 4 | 20 GB | Not stated |
| [Xenium: ductal carcinoma in situ and breast tissue without cancer](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE348584) | `xenium-dcis-atlas` | breast | 15 | 124 GB | Not stated |
| [Xenium: EGFR-mutant lung adenocarcinoma before and after osimertinib](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE342824) | `xenium-luad-osimertinib` | lung, pleura, lymph node | 10 | 82 GB | Not stated |
| [Xenium: esophageal adenocarcinoma: brain metastases and primary tumours](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE346866) | `xenium-esophageal-brain-mets` | brain, esophagus | 74 | 397 GB | Not stated |
| [Xenium: GBM-Space: glioblastoma, and organoids with glioma stem cells](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD2898) | `xenium-gbm-space` | brain | 58 | 122 GB | CC-BY-4.0 |
| [Xenium: glioblastoma atlas of anatomical niches](https://zenodo.org/records/17622242) | `xenium-gbm-niches` | brain | 5 | 37 GB | CC-BY-4.0 |
| [Xenium: glioblastoma from core to edge, first cohort](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE316917) | `xenium-gbm-core-edge` | brain | 9 | 78 GB | Not stated |
| [Xenium: glioblastoma from core to edge, third cohort](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE335275) | `xenium-gbm-core-edge-2` | brain | 6 | 53 GB | Not stated |
| [Xenium: glioblastoma organoids grown in space](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE344569) | `xenium-gbm-organoids-space` | brain | 8 | 941 MB | Not stated |
| [Xenium: glioblastoma, and an organoid of glioblastoma on a brain slice](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE324268) | `xenium-gbm-cxcl12` | brain | 2 | 30 GB | Not stated |
| [Xenium: glioma with tertiary lymphoid structures](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE302502) | `xenium-glioma-tls` | brain | 12 | 90 GB | Not stated |
| [Xenium: gliomas and brain metastases, with tissue beside tumours](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE349917) | `xenium-glioma-brain-mets-bbb` | brain | 20 | 61 GB | Not stated |
| [Xenium: gliomas and ependymomas of children](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE271936) | `xenium-pediatric-glioma-immune` | brain | 4 | 15 GB | Not stated |
| [Xenium: gliomas and the matrix around their cells](https://www.ebi.ac.uk/biostudies/studies/S-BSST2273) | `xenium-glioma-matrisome` | brain | 4 | 92 GB | CC0-1.0 |
| [Xenium: head and neck cancer after bintrafusp alfa](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD4011) | `xenium-hnscc-bintrafusp` | head and neck | 1 | 6 GB | CC0-1.0 |
| [Xenium: head and neck cancer grown in 3D culture, and primary tumours](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE324934) | `xenium-hnscc-3d-culture` | head and neck | 9 | 12 GB | Not stated |
| [Xenium: head and neck squamous cell carcinoma, and one ameloblastoma](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE300147) | `xenium-hnscc-tcr` | head and neck | 18 | 54 GB | Not stated |
| [Xenium: hepatocellular carcinoma and its recurrence after transplant](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD2339) | `xenium-hcc-recurrence` | liver | 2 | 34 GB | CC0-1.0 |
| [Xenium: HPV-associated carcinoma of the oropharynx](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE290041) | `xenium-oropharynx-hpv` | head and neck | 11 | 5 GB | Not stated |
| [Xenium: IDH-mutant glioma and the brain around it](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE302642) | `xenium-idh-glioma-origin` | brain | 6 | 14 GB | Not stated |
| [Xenium: IDH-mutant low-grade glioma](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD1426) | `xenium-glioma-idh-smint` | brain | 2 | 3 GB | CC0-1.0 |
| [Xenium: large cell neuroendocrine carcinoma of the lung](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE347080) | `xenium-lcnec-lung` | lung | 5 | 66 GB | Not stated |
| [Xenium: larynx and hypopharynx: from mucosa to invasive carcinoma](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE343350) | `xenium-larynx-hypopharynx-arrays` | head and neck | 2 | 16 GB | Not stated |
| [Xenium: limited-stage small cell lung cancer](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE343063) | `xenium-sclc-limited-stage` | lung | 6 | 48 GB | Not stated |
| [Xenium: liver metastases of colorectal cancer](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE335552) | `xenium-crc-liver-mets-imc` | liver | 4 | 26 GB | Not stated |
| [Xenium: lung adenocarcinoma: core, invasive front and adjacent lung](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE319755) | `xenium-luad-nk-cells` | lung | 3 | 13 GB | Not stated |
| [Xenium: lung and breast cancer with four gene panels](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE311609) | `xenium-lung-breast-chuv` | lung, breast | 41 | 36 GB | Not stated |
| [Xenium: lung infiltrated by acute myeloid leukaemia](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE319763) | `xenium-aml-lung` | lung | 3 | 11 GB | Not stated |
| [Xenium: malignant glioma before and after oncolytic virotherapy (Delta-24-RGD)](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE330731) | `xenium-glioma-virotherapy` | brain | 15 | 146 GB | Not stated |
| [Xenium: marjolin ulcer: skin cancer in a burn scar](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE251937) | `xenium-marjolin-ulcer` | skin | 1 | 36 GB | Not stated |
| [Xenium: medulloblastoma with extensive nodularity](https://www.ebi.ac.uk/biostudies/bioimages/studies/S-BIAD1093) | `xenium-medulloblastoma-nodular` | brain | 4 | 6 GB | CC-BY-4.0 |
| [Xenium: melanoma with and without NF1 mutation](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE316387) | `xenium-melanoma-nf1` | skin | 15 | 47 GB | Not stated |
| [Xenium: merkel cell carcinoma treated with engineered T cells](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE326660) | `xenium-merkel-tcr-t` | skin, lymph node | 6 | 18 GB | Not stated |
| [Xenium: multiple myeloma from smouldering to relapse, with controls](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE345302) | `xenium-myeloma-evolution` | bone marrow | 8 | 140 GB | Not stated |
| [Xenium: multiple myeloma treated with belantamab mafodotin](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE307661) | `xenium-myeloma-belantamab` | bone marrow | 3 | 6 GB | Not stated |
| [Xenium: multiple myeloma, its precursors and controls: bone marrow trephines](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE299193) | `xenium-myeloma-trephines` | bone marrow | 22 | 75 GB | Not stated |
| [Xenium: muscle-invasive bladder cancer](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE326226) | `xenium-bladder-mibc-atlas` | bladder | 5 | 8 GB | Not stated |
| [Xenium: muscle-invasive bladder cancer before chemotherapy](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE305629) | `xenium-bladder-neoadjuvant` | bladder | 2 | 32 GB | Not stated |
| [Xenium: muscle-invasive bladder cancer in the DUTRENEO trial](https://zenodo.org/records/19693316) | `xenium-bladder-dutreneo` | bladder | 20 | 29 GB | CC-BY-4.0 |
| [Xenium: myelodysplastic syndromes and controls: bone marrow core biopsies](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE326970) | `xenium-mds-marrow` | bone marrow | 82 | 483 GB | Not stated |
| [Xenium: neuroblastoma](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE331531) | `xenium-neuroblastoma` | adrenal gland, soft tissue | 7 | 152 GB | Not stated |
| [Xenium: non-small cell lung cancer and high-grade serous ovarian cancer](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE320142) | `xenium-nkg2a-lung-ovary` | lung, ovary | 4 | 34 GB | Not stated |
| [Xenium: oral epithelial dysplasia that did or did not progress to cancer](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE351967) | `xenium-oral-dysplasia` | head and neck | 16 | 258 GB | Not stated |
| [Xenium: pancreatic cancer after FOLFIRINOX and nivolumab](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE313662) | `xenium-pdac-folfirinox-nivolumab` | pancreas | 6 | 54 GB | Not stated |
| [Xenium: pancreatic ductal adenocarcinoma before chemotherapy](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE310433) | `xenium-pdac-cell-states` | pancreas | 8 | 29 GB | Not stated |
| [Xenium: pancreatic ductal adenocarcinoma, untreated](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE293800) | `xenium-pdac-upar` | pancreas | 1 | 642 MB | Not stated |
| [Xenium: pancreatic intraepithelial neoplasia (PanIN)](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE267680) | `xenium-panin-pancreas` | pancreas | 5 | 29 GB | Not stated |
| [Xenium: peritoneal metastases of colorectal cancer](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE274623) | `xenium-crc-peritoneal-mets` | peritoneum | 8 | 66 GB | Not stated |
| [Xenium: pleural mesothelioma](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE327347) | `xenium-pleural-mesothelioma` | pleura | 7 | 22 GB | Not stated |
| [Xenium: posterior fossa A ependymoma at diagnosis and recurrence](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE327615) | `xenium-ependymoma-pfa` | brain | 14 | 52 GB | Not stated |
| [Xenium: primary and metastatic prostate cancer biopsies](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE345178) | `xenium-prostate-biopsies` | prostate | 4 | 4 GB | Not stated |
| [Xenium: primary breast cancer rich in tertiary lymphoid structures](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE350571) | `xenium-breast-hev-atlas` | breast | 6 | 63 GB | Not stated |
| [Xenium: recurrent glioblastoma before and after an oncolytic virus (CAN-3110)](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE296577) | `xenium-gbm-can3110` | brain | 20 | 199 GB | Not stated |
| [Xenium: recurrent ovarian cancer in a trial of olaparib and tremelimumab](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE344584) | `xenium-ovarian-olaparib-tremelimumab` | ovary, fallopian tube | 8 | 162 GB | Not stated |
| [Xenium: regional lymph nodes of esophageal squamous cell carcinoma](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE320436) | `xenium-escc-lymph-nodes` | lymph node | 15 | 84 GB | Not stated |
| [Xenium: sentinel and axillary lymph nodes in triple-negative breast cancer](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE328422) | `xenium-tnbc-lymph-nodes` | lymph node | 6 | 30 GB | Not stated |
| [Xenium: six cancer types on three versions of Xenium](https://zenodo.org/records/18000256) | `xenium-six-cancers` | 7 body sites | 16 | 61 GB | CC-BY-4.0 |
| [Xenium: skin metastases of melanoma, before and after electrochemotherapy](https://zenodo.org/records/23335611) | `xenium-melanoma-electrochemotherapy` | skin | 1 | 13 GB | CC-BY-4.0 |
| [Xenium: squamous cell carcinoma of the larynx and a lymph node metastasis](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE263498) | `xenium-open-st-hnscc` | head and neck, lymph node | 2 | 16 GB | Not stated |
| [Xenium: supratentorial ependymoma, ZFTA-RELA fused](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE300146) | `xenium-ependymoma-supratentorial` | brain | 56 | 215 GB | Not stated |
| [Xenium: tissue microarrays of many cancers, from a comparison of platforms](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE308148) | `xenium-ffpe-tma-benchmark` | breast, lung | 7 | 98 GB | Not stated |
| [Xenium: triple-negative breast cancer before chemotherapy](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE348499) | `xenium-tnbc-ecotypes` | breast | 44 | 129 GB | Not stated |
| [Xenium: triple-negative breast cancer xenograft](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE293199) | `xenium-tnbc-xenograft` | breast | 1 | 15 GB | Not stated |
| [Xenium: triple-negative breast cancer: stroma and T cells](https://www.ebi.ac.uk/biostudies/studies/S-BSST3074) | `xenium-tnbc-stroma` | breast | 3 | 28 GB | CC0-1.0 |
| [Xenium: two hepatocellular carcinomas](https://doi.org/10.6084/m9.figshare.30415409.v1) | `xenium-hcc-m293-m316` | liver | 2 | 6 GB | Not stated |
| [Xenium: vestibular schwannoma, sporadic and NF2-related](https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE345691) | `xenium-vestibular-schwannoma` | nerve | 8 | 42 GB | Not stated |

## Visium HD runs

1 dataset with 13 [Visium HD runs](visium-hd.md) (Space Ranger 4+): the full-size H&E image with Space Ranger's segmented cells and whole-transcriptome gene counts. A run is downloaded when you open it; Patina keeps only the H&E image, cell outlines, gene counts and scale factors on disk (skipping the Loupe file and secondary analyses).

| Dataset | Id | Body site | Runs | Size | Licence |
| --- | --- | --- | ---: | ---: | --- |
| [10x Genomics: example Visium HD runs of human cancers](https://www.10xgenomics.com/datasets) | `visium-hd-10x` | 7 body sites | 13 | 202 GB | CC-BY-4.0 |

## Scans

71 datasets.

| Dataset | Id | Body site | Scan series | Scan types | Size | Licence |
| --- | --- | --- | ---: | --- | ---: | --- |
| [4D-Lung: respiratory-correlated (4D) CT during radiotherapy](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=4d_lung) | `4d-lung` | lung | 5,880 | CT | 183 GB | CC-BY-3.0 |
| [ACRIN 6667: MRI of the contralateral breast](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=acrin_contralateral_breast_mr) | `acrin-contralateral-breast-mr` | breast | 9,375 | MRI | 199 GB | CC-BY-4.0 |
| [ACRIN 6668: lung cancer FDG-PET](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=acrin_nsclc_fdg_pet) | `acrin-nsclc-fdg-pet` | lung | 2,668 | CT, PET, MRI | 142 GB | CC-BY-3.0 |
| [ACRIN 6688: FLT-PET/CT of breast cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=acrin_flt_breast) | `acrin-flt-breast` | breast | 1,315 | PET, CT | 69 GB | CC-BY-3.0 |
| [ACRIN 6698: breast diffusion MRI (I-SPY 2)](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=acrin_6698) | `acrin-6698` | breast | 15,996 | MRI | 833 GB | CC-BY-4.0 |
| [Adrenocortical carcinoma CT with Ki-67](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=adrenal_acc_ki67_seg) | `adrenal-acc-ki67-seg` | adrenal gland | 124 | CT | 10 GB | CC-BY-4.0 |
| [Advanced breast MRI of lesions](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=advanced_mri_breast_lesions) | `advanced-mri-breast-lesions` | breast | 6,089 | MRI | 626 GB | CC-BY-4.0 |
| [Anti-PD-1 immunotherapy: lung CT and PET/CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=anti_pd_1_lung) | `anti-pd-1-lung` | lung | 557 | CT, PET | 58 GB | CC-BY-3.0 |
| [Breast MRI during neoadjuvant chemotherapy (pilot)](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=breast_mri_nact_pilot) | `breast-mri-nact-pilot` | breast | 1,838 | MRI | 18 GB | CC-BY-3.0 |
| [BREAST-DIAGNOSIS: breast MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=breast_diagnosis) | `breast-diagnosis` | breast | 371 | MRI, CT, PET | 60 GB | CC-BY-3.0 |
| [Cervical cancer PET/CT and MRI during radiotherapy](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cc_tumor_heterogeneity) | `cc-tumor-heterogeneity` | cervix | 656 | MRI, PET, CT | 28 GB | CC-BY-4.0 |
| [Colorectal liver metastases CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=colorectal_liver_metastases) | `colorectal-liver-metastases` | liver | 197 | CT | 9 GB | CC-BY-4.0 |
| [COVID-19 chest imaging (Arkansas)](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=covid_19_ar) | `covid-19-ar` | lung | 149 | CT | 15 GB | CC-BY-4.0 |
| [CPTAC-STAD: stomach adenocarcinoma CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=cptac_stad) | `cptac-stad` | stomach | 93 | CT | 21 GB | CC-BY-4.0 |
| [CT colonography screening (ACRIN 6664)](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ct_colonography) | `ct-colonography` | colon | 1,748 | CT | 494 GB | CC-BY-3.0 |
| [CT of lymph nodes, chest and abdomen](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ct_lymph_nodes) | `ct-lymph-nodes` | lymph node | 176 | CT | 58 GB | CC-BY-3.0 |
| [Duke breast cancer MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=duke_breast_cancer_mri) | `duke-breast-cancer-mri` | breast | 5,034 | MRI | 368 GB | CC-BY-NC-4.0 |
| [EA1141: abbreviated breast MRI screening](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ea1141) | `ea1141` | breast | 5,159 | MRI, CT | 369 GB | CC-BY-4.0 |
| [ExACT: anal cancer staging](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=exact) | `exact` | anus | 178 | MRI | 2 GB | CC-BY-4.0 |
| [Hepatocellular carcinoma CT before and after TACE](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=hcc_tace_seg) | `hcc-tace-seg` | liver | 572 | CT | 27 GB | CC-BY-4.0 |
| [I-SPY 1: breast MRI during neoadjuvant chemotherapy](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ispy1) | `ispy1` | breast | 6,224 | MRI | 70 GB | CC-BY-3.0 |
| [I-SPY 2: breast MRI during neoadjuvant chemotherapy](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ispy2) | `ispy2` | breast | 29,621 | MRI | 1.7 TB | CC-BY-4.0 |
| [KiTS19: kidney tumour CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=c4kc_kits) | `c4kc-kits` | kidney | 411 | CT | 38 GB | CC-BY-3.0 |
| [LIDC-IDRI: lung nodule CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=lidc_idri) | `lidc-idri` | lung | 1,018 | CT | 128 GB | CC-BY-3.0 |
| [Low-dose CT of head, chest and abdomen](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ldct_and_projection_data) | `ldct-and-projection-data` | lung, liver, brain | 698 | CT | 863 GB | CC-BY-4.0 |
| [Lung cancer CT and PET/CT with diagnosis](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=lung_pet_ct_dx) | `lung-pet-ct-dx` | lung | 989 | CT, PET | 82 GB | CC-BY-4.0 |
| [Lung CT fused with pathology](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=lung_fused_ct_pathology) | `lung-fused-ct-pathology` | lung | 16 | CT | 2 GB | CC-BY-3.0 |
| [Lung CT segmentation challenge 2017](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=lctsc) | `lctsc` | lung | 60 | CT | 5 GB | CC-BY-3.0 |
| [Lung ventilation, CT against PET](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ct_vs_pet_ventilation_imaging) | `ct-vs-pet-ventilation-imaging` | lung | 99 | CT, PET | 15 GB | CC-BY-4.0 |
| [LungCT-Diagnosis: lung adenocarcinoma CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=lungct_diagnosis) | `lungct-diagnosis` | lung | 61 | CT | 2 GB | CC-BY-3.0 |
| [Mediastinal lymph node CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=mediastinal_lymph_node_seg) | `mediastinal-lymph-node-seg` | lymph node | 513 | CT | 35 GB | CC-BY-4.0 |
| [Multiple myeloma of the spine, dual-energy CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=spinal_multiple_myeloma_seg) | `spinal-multiple-myeloma-seg` | bone, bone marrow | 576 | CT | 298 GB | CC-BY-4.0 |
| [NaF-PET/CT of prostate cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=naf_prostate) | `naf-prostate` | prostate, bone | 214 | PET, CT | 13 GB | CC-BY-3.0 |
| [NCI-MATCH (EAY131): scans of many tumour types](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=eay131) | `eay131` | whole body | 14,434 | CT, MRI, PET | 796 GB | CC-BY-4.0 |
| [NSCLC Radiogenomics: lung CT and PET/CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=nsclc_radiogenomics) | `nsclc-radiogenomics` | lung | 1,107 | CT, PET | 97 GB | CC-BY-3.0 |
| [NSCLC-Radiomics (Lung1): lung cancer CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=nsclc_radiomics) | `nsclc-radiomics` | lung | 422 | CT | 27 GB | CC-BY-NC-3.0 |
| [NSCLC-Radiomics-Genomics (Lung3): lung CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=nsclc_radiomics_genomics) | `nsclc-radiomics-genomics` | lung | 89 | CT | 7 GB | CC-BY-NC-3.0 |
| [NSCLC-Radiomics: CT outlined by several readers](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=nsclc_radiomics_interobserver1) | `nsclc-radiomics-interobserver1` | lung | 22 | CT | 2 GB | CC-BY-NC-3.0 |
| [Paediatric CT of chest, abdomen and pelvis](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=pediatric_ct_seg) | `pediatric-ct-seg` | whole body | 359 | CT | 58 GB | CC-BY-4.0 |
| [Pancreas-CT: healthy pancreas](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=pancreas_ct) | `pancreas-ct` | pancreas | 80 | CT | 10 GB | CC-BY-3.0 |
| [Pancreatic cancer CT and cone-beam CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=pancreatic_ct_cbct_seg) | `pancreatic-ct-cbct-seg` | pancreas | 200 | CT | 13 GB | CC-BY-4.0 |
| [Pancreatic neuroendocrine tumour CT before sunitinib](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=ctpred_sunitinib_pannet) | `ctpred-sunitinib-pannet` | pancreas | 76 | CT | 12 GB | CC-BY-4.0 |
| [Pelvic CT pairs for registration](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=pelvic_reference_data) | `pelvic-reference-data` | prostate, anus | 116 | CT | 7 GB | CC-BY-3.0 |
| [Prostate CT with unusual anatomy](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=prostate_anatomical_edge_cases) | `prostate-anatomical-edge-cases` | prostate | 131 | CT | 17 GB | CC-BY-4.0 |
| [Prostate MRI fused with pathology](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=prostate_fused_mri_pathology) | `prostate-fused-mri-pathology` | prostate | 321 | MRI | 5 GB | CC-BY-3.0 |
| [Prostate MRI with biopsy (UCLA)](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=prostate_mri_us_biopsy) | `prostate-mri-us-biopsy` | prostate | 3,057 | MRI | 12 GB | CC-BY-4.0 |
| [Prostate-3T: prostate MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=prostate_3t) | `prostate-3t` | prostate | 64 | MRI | 298 MB | CC-BY-3.0 |
| [PROSTATE-DIAGNOSIS: prostate MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=prostate_diagnosis) | `prostate-diagnosis` | prostate | 368 | MRI | 6 GB | CC-BY-3.0 |
| [PROSTATE-MRI: prostate MRI before surgery](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=prostate_mri) | `prostate-mri` | prostate | 182 | MRI | 3 GB | CC-BY-3.0 |
| [PROSTATEx: prostate MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=prostatex) | `prostatex` | prostate | 18,201 | MRI | 16 GB | CC-BY-3.0 |
| [PSMA PET/CT of prostate cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=psma_pet_ct_lesions) | `psma-pet-ct-lesions` | prostate, whole body | 1,194 | CT, PET | 117 GB | CC-BY-4.0 |
| [QIN Breast DCE-MRI: dynamic contrast-enhanced MRI during treatment](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=qin_breast_dce_mri) | `qin-breast-dce-mri` | breast | 632 | MRI | 16 GB | CC-BY-3.0 |
| [QIN Breast: PET/CT and MRI during treatment](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=qin_breast) | `qin-breast` | breast | 536 | MRI, CT, PET | 11 GB | CC-BY-3.0 |
| [QIN Lung CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=qin_lung_ct) | `qin-lung-ct` | lung | 47 | CT | 2 GB | CC-BY-3.0 |
| [QIN Prostate: repeat MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=qin_prostate_repeatability) | `qin-prostate-repeatability` | prostate | 150 | MRI | 15 GB | CC-BY-4.0 |
| [QIN-BREAST-02: breast MRI during treatment](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=qin_breast_02) | `qin-breast-02` | breast | 235 | MRI | 4 GB | CC-BY-4.0 |
| [QIN-SARCOMA: soft tissue sarcoma MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=qin_sarcoma) | `qin-sarcoma` | soft tissue | 2,168 | MRI | 10 GB | CC-BY-4.0 |
| [ReMIND: brain tumour surgery MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=remind) | `remind` | brain | 670 | MRI | 20 GB | CC-BY-4.0 |
| [RIDER breast MRI: repeat scans](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=rider_breast_mri) | `rider-breast-mri` | breast | 40 | MRI | 402 MB | CC-BY-3.0 |
| [RIDER lung CT: repeat scans](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=rider_lung_ct) | `rider-lung-ct` | lung | 499 | CT | 43 GB | CC-BY-4.0 |
| [RIDER lung PET/CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=rider_lung_pet_ct) | `rider-lung-pet-ct` | lung | 1,190 | CT, PET | 83 GB | CC-BY-3.0 |
| [RIDER pilot: lung cancer CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=rider_pilot) | `rider-pilot` | lung | 133 | CT | 11 GB | CC-BY-4.0 |
| [Soft tissue sarcoma PET/CT and MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=soft_tissue_sarcoma) | `soft-tissue-sarcoma` | soft tissue | 306 | MRI, CT, PET | 10 GB | CC-BY-3.0 |
| [SPIE-AAPM lung nodule challenge CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=spie_aapm_lung_ct_challenge) | `spie-aapm-lung-ct-challenge` | lung | 70 | CT | 12 GB | CC-BY-3.0 |
| [Spine metastases CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=spine_mets_ct_seg) | `spine-mets-ct-seg` | bone | 55 | CT | 19 GB | CC-BY-4.0 |
| [Stage II colorectal cancer CT](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=stageii_colorectal_ct) | `stageii-colorectal-ct` | colon, rectum | 230 | CT | 7 GB | CC-BY-4.0 |
| [UPenn-GBM: glioblastoma MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=upenn_gbm) | `upenn-gbm` | brain | 3,671 | MRI | 139 GB | CC-BY-4.0 |
| [VA APOLLO: scans of veterans with cancer](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=varepop_apollo) | `varepop-apollo` | lung, esophagus, pancreas, rectum, head and neck | 1,254 | CT, MRI, PET | 106 GB | CC-BY-4.0 |
| [Vestibular schwannoma MRI](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=vestibular_schwannoma_seg) | `vestibular-schwannoma-seg` | brain | 484 | MRI | 23 GB | CC-BY-4.0 |
| [Vestibular schwannoma MRI, several centres](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=vestibular_schwannoma_mc_rc) | `vestibular-schwannoma-mc-rc` | brain | 487 | MRI | 14 GB | CC-BY-4.0 |
| [Whole-body FDG-PET/CT with lesions (Tübingen)](https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id=fdg_pet_ct_lesions) | `fdg-pet-ct-lesions` | whole body | 2,028 | CT, PET | 412 GB | CC-BY-4.0 |

## Annotations that come with the slides

Patina can add these to a project along with the slides.

| Dataset | Annotations | Made by |
| --- | --- | --- |
| `bonemarrowwsi-pediatricleukemia` | Cell types agreed by experts | Höfener et al. 2025 (Fraunhofer MEVIS and University Hospital Erlangen), converted to DICOM by the Imaging Data Commons |
| `bonemarrowwsi-pediatricleukemia` | Cells without a type | Höfener et al. 2025 (Fraunhofer MEVIS and University Hospital Erlangen), converted to DICOM by the Imaging Data Commons |
| `bonemarrowwsi-pediatricleukemia` | Regions chosen for labelling | Höfener et al. 2025 (Fraunhofer MEVIS and University Hospital Erlangen), converted to DICOM by the Imaging Data Commons |
| `camelyon16` | Tumour contours | The CAMELYON16 team at Radboud UMC and UMC Utrecht, checked by breast pathologists |
| `camelyon17` | Tumour contours | The CAMELYON17 team at Radboud UMC |
| `cobra-resections` | Tumour outlines | The COBRA team at Radboud UMC |
| `cobra-resections` | Epidermis outlines | The COBRA team at Radboud UMC |
| `monkey` | Monocytes and lymphocytes | The MONKEY challenge team |
| `orion-crc` | Cells (MCMICRO single-cell table) | Lin, Chen, Campton et al. 2023 (Laboratory of Systems Pharmacology, Harvard Medical School) |
| `tcga-blca` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-blca` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-blca` | Tertiary lymphoid structures | van Rijthoven et al. 2024 (Radboud UMC and University of Zurich) |
| `tcga-brca` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-brca` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-cesc` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-cesc` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-coad` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-coad` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-esca` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-gbm` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-gbm` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-hnsc` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-kirc` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-kirc` | Tertiary lymphoid structures | van Rijthoven et al. 2024 (Radboud UMC and University of Zurich) |
| `tcga-kirp` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-lgg` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-lihc` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-luad` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-luad` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-lusc` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-lusc` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-lusc` | Tertiary lymphoid structures | van Rijthoven et al. 2024 (Radboud UMC and University of Zurich) |
| `tcga-ov` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-paad` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-paad` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-pcpg` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-prad` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-prad` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-read` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-read` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-sarc` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-skcm` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-skcm` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-stad` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-stad` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-thca` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-thym` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-ucec` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tcga-ucec` | Tumour areas | Loeffler and Kather 2021 |
| `tcga-uvm` | Nuclei (Pan-Cancer segmentation) | Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons |
| `tiger` | Tissue regions and lymphocytes | The TIGER challenge team |

## Licences

The licence is the publisher's, and most ask you to cite the dataset; `patina catalog show` gives the citation. 201 datasets have an open licence (CC0 or CC BY). The others have conditions, or no stated licence:

| Licence | Datasets | Note |
| --- | --- | --- |
| CC-BY-NC-3.0 | `nsclc-radiomics`, `nsclc-radiomics-genomics`, `nsclc-radiomics-interobserver1` | Non-commercial use only. Attribution: cite the dataset and the Imaging Data Commons. |
| CC-BY-NC-4.0 | `duke-breast-cancer-mri` | Non-commercial use only. Attribution: cite the dataset and the Imaging Data Commons. |
| CC-BY-NC-4.0 | `tiger` | Non-commercial use only. The TCGA slides keep TCGA's own terms. |
| CC-BY-NC-SA-4.0 | `hest-1k` |  |
| CC-BY-NC-SA-4.0 | `cobra-bcc`, `cobra-resections`, `cobra-ood`, `grape-lns`, `leopard`, `monkey`, `reg-2026` | Non-commercial use only; share changes under the same licence. |
| CC-BY-NC-SA-4.0 | `chimera` | Non-commercial use only; share changes under the same licence. The organisers ask for a publication embargo: see the homepage. |
| Not stated | `xenium-ipmn-tma`, `xenium-hcc-m293-m316` | Figshare states no licence for these files. Ask the authors before you publish or share them. |
| Not stated | `tcga-chol`, `tcga-dlbc`, `tcga-uvm`, `tcga-rad-path` | GDC open-access data, available without restriction under the NIH Genomic Data Sharing policy; follow the TCGA publication guidelines and acknowledge the TCGA Research Network. IDC distributes the same slides as DICOM under CC BY 3.0. |
| Not stated | `xenium-aml-marrow-tma`, `xenium-skin-bcc-scc`, `xenium-bcc-anti-pd1`, `xenium-myeloma-after-cart`, `xenium-gbm-peritumoral-ultrasound`, `xenium-breast-brain-mets`, `xenium-gbm-engineered-organoids`, `xenium-breast-xen-spat`, `xenium-crc-kras-g12c`, `xenium-crc-interface`, `xenium-dcis-atlas`, `xenium-luad-osimertinib`, `xenium-esophageal-brain-mets`, `xenium-gbm-core-edge`, `xenium-gbm-core-edge-2`, `xenium-gbm-organoids-space`, `xenium-gbm-cxcl12`, `xenium-glioma-tls`, `xenium-glioma-brain-mets-bbb`, `xenium-pediatric-glioma-immune`, `xenium-hnscc-3d-culture`, `xenium-hnscc-tcr`, `xenium-oropharynx-hpv`, `xenium-idh-glioma-origin`, `xenium-lcnec-lung`, `xenium-larynx-hypopharynx-arrays`, `xenium-sclc-limited-stage`, `xenium-crc-liver-mets-imc`, `xenium-luad-nk-cells`, `xenium-lung-breast-chuv`, `xenium-aml-lung`, `xenium-glioma-virotherapy`, `xenium-marjolin-ulcer`, `xenium-melanoma-nf1`, `xenium-merkel-tcr-t`, `xenium-myeloma-evolution`, `xenium-myeloma-belantamab`, `xenium-myeloma-trephines`, `xenium-bladder-mibc-atlas`, `xenium-bladder-neoadjuvant`, `xenium-mds-marrow`, `xenium-neuroblastoma`, `xenium-nkg2a-lung-ovary`, `xenium-oral-dysplasia`, `xenium-pdac-folfirinox-nivolumab`, `xenium-pdac-cell-states`, `xenium-pdac-upar`, `xenium-panin-pancreas`, `xenium-crc-peritoneal-mets`, `xenium-pleural-mesothelioma`, `xenium-ependymoma-pfa`, `xenium-prostate-biopsies`, `xenium-breast-hev-atlas`, `xenium-gbm-can3110`, `xenium-ovarian-olaparib-tremelimumab`, `xenium-escc-lymph-nodes`, `xenium-tnbc-lymph-nodes`, `xenium-open-st-hnscc`, `xenium-ependymoma-supratentorial`, `xenium-ffpe-tma-benchmark`, `xenium-tnbc-ecotypes`, `xenium-tnbc-xenograft`, `xenium-vestibular-schwannoma` | GEO states no licence for these files. Ask the authors before you publish or share them. |
| Not stated | `htan-visium-lung`, `htan-visium-ovary`, `htan-em-overviews`, `htan-em-stacks`, `htan-visium-vanderbilt`, `htan-visium-wustl` | HTAN lists these files as open access on Synapse and names no licence for them. Its images at the Imaging Data Commons are CC BY 4.0. |
| Not stated | `cycif-pik3ca-colorectal` | No licence is stated with the images. Cite the paper. |
| Not stated | `cycif-in-transit-melanoma`, `cycif-prostate` | No licence is stated with the images. Cite the preprint. |
| Not stated | `orion-crc` | The data release states no licence; the code repository is MIT. Cite Lin, Chen, Campton et al., Nature Cancer 2023. |

## By body site

| Body site | With slides | With scans |
| --- | --- | --- |
| abdomen | `ccdi-mci`, `cgci-blgsp`, `hcmi-cmdc`, `htan-chop-multiplex`, `htan-visium-wustl`, `rms-mutation-prediction` |  |
| adrenal gland | `ccdi-mci`, `gtex`, `htan-htapp-multiplex`, `pdxnet`, `tcga-acc`, `tcga-pcpg`, `xenium-neuroblastoma` | `adrenal-acc-ki67-seg` |
| anus | `ccdi-mci`, `htan-dfci-multiplex`, `rms-mutation-prediction` | `exact`, `pelvic-reference-data` |
| bile duct | `ccdi-mci`, `hcmi-cmdc`, `rms-mutation-prediction`, `tcga-chol` |  |
| bladder | `bladder-phenocycler`, `ccdi-mci`, `chimera`, `gtex`, `hcmi-cmdc`, `pdxnet`, `rms-mutation-prediction`, `tcga-blca`, `xenium-bladder-mibc-atlas`, `xenium-bladder-neoadjuvant`, `xenium-bladder-dutreneo`, `xenium-six-cancers` | `tcga-blca` |
| blood | `ccdi-mci`, `cmb-aml`, `cmb-mml` | `cmb-aml`, `cmb-mml` |
| blood vessel | `gtex` |  |
| bone | `ccdi-mci`, `ccg-cupp`, `cgci-blgsp`, `cmb-mml`, `hcmi-cmdc`, `htan-ohsu`, `cgci-htmcp-dlbcl`, `pdxnet`, `rms-mutation-prediction` | `cmb-mml`, `spinal-multiple-myeloma-seg`, `naf-prostate`, `spine-mets-ct-seg` |
| bone marrow | `xenium-10x`, `bonemarrowwsi-pediatricleukemia`, `ccdi-mci`, `cgci-blgsp`, `cmb-aml`, `cmb-mml`, `cptac-aml`, `htan-htapp-multiplex`, `rms-mutation-prediction`, `xenium-aml-marrow-tma`, `xenium-myeloma-after-cart`, `xenium-myeloma-evolution`, `xenium-myeloma-belantamab`, `xenium-myeloma-trephines`, `xenium-mds-marrow` | `cmb-aml`, `cmb-mml`, `cptac-aml`, `spinal-multiple-myeloma-seg` |
| brain | `visium-hd-10x`, `xenium-10x`, `brain-mets-lung-slides`, `ccdi-mci`, `ccg-cupp`, `cptac-gbm`, `gtex`, `hcmi-cmdc`, `cgci-htmcp-dlbcl`, `icdc-glioma`, `rms-mutation-prediction`, `tcga-gbm`, `tcga-lgg`, `upenn-gbm-slides`, `xenium-gbm-peritumoral-ultrasound`, `xenium-breast-brain-mets`, `xenium-gbm-engineered-organoids`, `xenium-brain-csf`, `xenium-esophageal-brain-mets`, `xenium-gbm-space`, `xenium-gbm-niches`, `xenium-gbm-core-edge`, `xenium-gbm-core-edge-2`, `xenium-gbm-organoids-space`, `xenium-gbm-cxcl12`, `xenium-glioma-tls`, `xenium-glioma-brain-mets-bbb`, `xenium-pediatric-glioma-immune`, `xenium-glioma-matrisome`, `xenium-idh-glioma-origin`, `xenium-glioma-idh-smint`, `xenium-glioma-virotherapy`, `xenium-medulloblastoma-nodular`, `xenium-ependymoma-pfa`, `xenium-gbm-can3110`, `xenium-ependymoma-supratentorial` | `icdc-glioma`, `ldct-and-projection-data`, `remind`, `upenn-gbm`, `vestibular-schwannoma-seg`, `vestibular-schwannoma-mc-rc` |
| breast | `visium-hd-10x`, `xenium-10x`, `acrobat`, `aurora-metastatic-breast`, `breast-aldh1a3-foxa1`, `camelyon16`, `camelyon17`, `ccdi-mci`, `cmb-brca`, `cptac-brca`, `gtex`, `hcmi-cmdc`, `he-vs-mpm`, `her2-tumor-rois`, `htan-dfci-multiplex`, `htan-duke-he`, `htan-duke-cores`, `htan-duke-multiplex`, `htan-htapp-multiplex`, `htan-htapp-he`, `htan-ohsu-multiplex`, `htan-em-overviews`, `htan-em-stacks`, `htan-tnp-tma-multiplex`, `htan-wustl-multiplex`, `htan-visium-wustl`, `htan-ohsu`, `post-nat-brca`, `rms-mutation-prediction`, `sln-breast`, `tcga-brca`, `tiger`, `xenium-breast-xen-spat`, `xenium-dcis-atlas`, `xenium-lung-breast-chuv`, `xenium-breast-hev-atlas`, `xenium-six-cancers`, `xenium-ffpe-tma-benchmark`, `xenium-tnbc-ecotypes`, `xenium-tnbc-xenograft`, `xenium-tnbc-stroma` | `acrin-contralateral-breast-mr`, `acrin-flt-breast`, `acrin-6698`, `advanced-mri-breast-lesions`, `breast-mri-nact-pilot`, `breast-diagnosis`, `cmb-brca`, `duke-breast-cancer-mri`, `ea1141`, `ispy1`, `ispy2`, `qin-breast-dce-mri`, `qin-breast`, `qin-breast-02`, `rider-breast-mri`, `tcga-brca` |
| central nervous system | `ccdi-mci`, `cycif-ependymoma` |  |
| cervix | `xenium-10x`, `ccdi-mci`, `gtex`, `cgci-htmcp-cc`, `pdxnet`, `rms-mutation-prediction`, `tcga-cesc` | `cc-tumor-heterogeneity`, `tcga-cesc` |
| chest | `ccdi-mci`, `rms-mutation-prediction` |  |
| colon | `visium-hd-10x`, `xenium-10x`, `ccdi-mci`, `cgci-blgsp`, `cmb-crc`, `cmb-lca`, `cycif-pik3ca-colorectal`, `cptac-coad`, `gtex`, `hcmi-cmdc`, `htan-hms-he`, `htan-hms-multiplex`, `htan-msk-multiplex`, `htan-tnp-sardana-multiplex`, `htan-tnp-sardana`, `htan-tnp-sardana-he`, `htan-srrs-he`, `htan-stanford-multiplex`, `htan-vanderbilt-he`, `htan-vanderbilt-multiplex`, `htan-visium-vanderbilt`, `htan-wustl-multiplex`, `htan-visium-wustl`, `htan-hms`, `htan-vanderbilt`, `orion-crc`, `pdxnet`, `surgen`, `tcga-coad`, `xenium-crc-kras-g12c`, `xenium-crc-neutrophils`, `xenium-crc-interface`, `xenium-six-cancers` | `cmb-crc`, `cmb-lca`, `ct-colonography`, `stageii-colorectal-ct`, `tcga-coad` |
| esophagus | `ccdi-mci`, `cmb-gec`, `gtex`, `hcmi-cmdc`, `tcga-esca`, `xenium-esophageal-brain-mets` | `cmb-gec`, `tcga-esca`, `varepop-apollo` |
| eye | `ccdi-mci`, `cgci-blgsp`, `rms-mutation-prediction`, `tcga-uvm` |  |
| fallopian tube | `ccdi-mci`, `ccg-cupp`, `cmb-ov`, `gtex`, `hcmi-cmdc`, `htan-hms-he`, `htan-hms-multiplex`, `htan-visium-wustl`, `xenium-ovarian-olaparib-tremelimumab` | `cmb-ov` |
| gallbladder | `ccdi-mci`, `hcmi-cmdc` |  |
| head and neck | `ccdi-mci`, `ccg-cupp`, `cgci-blgsp`, `cptac-hnscc`, `gtex`, `hancock`, `hcmi-cmdc`, `htan-dfci-multiplex`, `htan-hms-he`, `htan-hms-multiplex`, `htan-htapp-multiplex`, `htan-tnp-sardana-multiplex`, `htan-tnp-tma-multiplex`, `oral-cancer-multiplex`, `pdxnet`, `rms-mutation-prediction`, `tcga-hnsc`, `xenium-hnscc-bintrafusp`, `xenium-hnscc-3d-culture`, `xenium-hnscc-tcr`, `xenium-oropharynx-hpv`, `xenium-larynx-hypopharynx-arrays`, `xenium-oral-dysplasia`, `xenium-open-st-hnscc` | `varepop-apollo` |
| heart | `ccdi-mci`, `gtex`, `hcmi-cmdc` |  |
| hematopoietic system | `cgci-blgsp`, `cgci-htmcp-dlbcl` |  |
| kidney | `xenium-10x`, `ccdi-mci`, `cgci-blgsp`, `cptac-ccrcc`, `gtex`, `hcmi-cmdc`, `htan-wustl-multiplex`, `htan-visium-wustl`, `cgci-htmcp-dlbcl`, `monkey`, `tcga-kich`, `tcga-kirc`, `tcga-kirp`, `tcga-rad-path`, `xenium-ccrcc-5k` | `cptac-ccrcc`, `c4kc-kits`, `tcga-kich`, `tcga-kirc`, `tcga-kirp` |
| limbs | `ccdi-mci`, `cgci-blgsp`, `gtex`, `hcmi-cmdc`, `htan-dfci-multiplex`, `htan-hms-he`, `htan-hms-multiplex`, `htan-srrs-he`, `rms-mutation-prediction` |  |
| liver | `xenium-10x`, `ccdi-mci`, `ccg-cupp`, `cgci-blgsp`, `gtex`, `hcmi-cmdc`, `htan-visium-wustl`, `htan-ohsu`, `cgci-htmcp-dlbcl`, `rms-mutation-prediction`, `surgen`, `tcga-lihc`, `xenium-crc-kras-g12c`, `xenium-hcc-recurrence`, `xenium-crc-liver-mets-imc`, `xenium-hcc-m293-m316` | `colorectal-liver-metastases`, `hcc-tace-seg`, `ldct-and-projection-data`, `tcga-lihc` |
| lung | `visium-hd-10x`, `xenium-10x`, `alchemist-alch`, `brain-mets-lung-slides`, `ccdi-mci`, `ccg-cupp`, `cmb-lca`, `cmb-mel`, `cmb-pca`, `cptac-lscc`, `cptac-luad`, `cddp-eagle-1`, `fhcc-ptrc-melanoma`, `gtex`, `hcmi-cmdc`, `htan-bu-he`, `htan-bu-multiplex`, `htan-visium-lung`, `htan-msk-multiplex`, `htan-srrs-he`, `cgci-htmcp-lc`, `nlst`, `pdxnet`, `rms-mutation-prediction`, `tcga-luad`, `tcga-lusc`, `tcga-rad-path`, `xenium-crc-kras-g12c`, `xenium-luad-osimertinib`, `xenium-lcnec-lung`, `xenium-sclc-limited-stage`, `xenium-luad-nk-cells`, `xenium-lung-breast-chuv`, `xenium-aml-lung`, `xenium-nkg2a-lung-ovary`, `xenium-six-cancers`, `xenium-ffpe-tma-benchmark` | `4d-lung`, `acrin-nsclc-fdg-pet`, `anti-pd-1-lung`, `cmb-lca`, `cmb-mel`, `cmb-pca`, `covid-19-ar`, `cptac-lscc`, `cptac-luad`, `lidc-idri`, `ldct-and-projection-data`, `lung-pet-ct-dx`, `lung-fused-ct-pathology`, `lctsc`, `ct-vs-pet-ventilation-imaging`, `lungct-diagnosis`, `nsclc-radiogenomics`, `nsclc-radiomics`, `nsclc-radiomics-genomics`, `nsclc-radiomics-interobserver1`, `qin-lung-ct`, `rider-lung-ct`, `rider-lung-pet-ct`, `rider-pilot`, `spie-aapm-lung-ct-challenge`, `tcga-luad`, `tcga-lusc`, `varepop-apollo` |
| lymph node | `camelyon16`, `camelyon17`, `ccdi-mci`, `ccg-cupp`, `cgci-blgsp`, `fhcc-ptrc-melanoma`, `grape-lns`, `hancock`, `hcmi-cmdc`, `htan-dfci-multiplex`, `cgci-htmcp-dlbcl`, `rms-mutation-prediction`, `sln-breast`, `tcga-dlbc`, `xenium-bcc-anti-pd1`, `xenium-luad-osimertinib`, `xenium-merkel-tcr-t`, `xenium-escc-lymph-nodes`, `xenium-tnbc-lymph-nodes`, `xenium-six-cancers`, `xenium-open-st-hnscc` | `ct-lymph-nodes`, `mediastinal-lymph-node-seg` |
| male genital organs | `ccdi-mci`, `rms-mutation-prediction` |  |
| mediastinum | `ccdi-mci`, `htan-htapp-multiplex`, `rms-mutation-prediction` |  |
| meninges | `ccdi-mci` |  |
| nerve | `ccdi-mci`, `gtex`, `pdxnet`, `xenium-vestibular-schwannoma` |  |
| ovary | `visium-hd-10x`, `xenium-10x`, `ccdi-mci`, `ccg-cupp`, `cgci-blgsp`, `cmb-ov`, `cptac-ov`, `gtex`, `hcmi-cmdc`, `htan-visium-ovary`, `ovarian-bevacizumab-response`, `pdxnet`, `ptrc-hgsoc`, `tcga-ov`, `xenium-nkg2a-lung-ovary`, `xenium-ovarian-olaparib-tremelimumab`, `xenium-six-cancers` | `cmb-ov`, `tcga-ov` |
| pancreas | `visium-hd-10x`, `xenium-10x`, `ccdi-mci`, `cptac-pda`, `gtex`, `hcmi-cmdc`, `htan-wustl-multiplex`, `htan-wustl-he`, `htan-visium-wustl`, `htan-wustl`, `pdxnet`, `tcga-paad`, `xenium-ipmn-tma`, `xenium-pdac-folfirinox-nivolumab`, `xenium-pdac-cell-states`, `xenium-pdac-upar`, `xenium-panin-pancreas` | `cptac-pda`, `pancreas-ct`, `pancreatic-ct-cbct-seg`, `ctpred-sunitinib-pannet`, `varepop-apollo` |
| pelvis | `ccdi-mci`, `cgci-blgsp`, `hcmi-cmdc`, `rms-mutation-prediction` |  |
| peritoneum | `ccdi-mci`, `ccg-cupp`, `cgci-blgsp`, `cmb-crc`, `cmb-ov`, `gtex`, `hcmi-cmdc`, `rms-mutation-prediction`, `surgen`, `xenium-crc-peritoneal-mets` | `cmb-crc`, `cmb-ov` |
| pituitary gland | `ccdi-mci`, `gtex` |  |
| pleura | `ccdi-mci`, `ccg-cupp`, `cgci-blgsp`, `hcmi-cmdc`, `cgci-htmcp-dlbcl`, `tcga-meso`, `xenium-luad-osimertinib`, `xenium-pleural-mesothelioma` |  |
| prostate | `visium-hd-10x`, `xenium-10x`, `ccdi-mci`, `cgci-blgsp`, `chimera`, `cmb-pca`, `gtex`, `cgci-htmcp-lc`, `leopard`, `nadt-prostate`, `pdxnet`, `cycif-prostate`, `rms-mutation-prediction`, `tcga-prad`, `tcga-rad-path`, `xenium-prostate-biopsies` | `cmb-pca`, `naf-prostate`, `pelvic-reference-data`, `prostate-anatomical-edge-cases`, `prostate-fused-mri-pathology`, `prostate-mri-us-biopsy`, `prostate-3t`, `prostate-diagnosis`, `prostate-mri`, `prostatex`, `psma-pet-ct-lesions`, `qin-prostate-repeatability`, `tcga-prad` |
| rectum | `xenium-10x`, `ccdi-mci`, `cmb-crc`, `cycif-pik3ca-colorectal`, `hcmi-cmdc`, `htan-hms-he`, `htan-hms-multiplex`, `htan-msk-multiplex`, `htan-visium-wustl`, `htan-hms`, `htan-vanderbilt`, `orion-crc`, `pdxnet`, `surgen`, `tcga-read`, `xenium-crc-neutrophils`, `xenium-crc-interface`, `xenium-six-cancers` | `cmb-crc`, `stageii-colorectal-ct`, `tcga-read`, `varepop-apollo` |
| retroperitoneum | `ccdi-mci`, `ccg-cupp`, `cgci-blgsp`, `rms-mutation-prediction` |  |
| site not stated | `neuroblastoma-cd8` |  |
| skin | `xenium-10x`, `catch`, `ccdi-mci`, `cgci-blgsp`, `cmb-mel`, `cobra-bcc`, `cobra-resections`, `cobra-ood`, `cptac-cm`, `fhcc-ptrc-melanoma`, `gtex`, `hcmi-cmdc`, `htan-dfci-multiplex`, `htan-hms-he`, `htan-hms-multiplex`, `htan-srrs-he`, `cycif-in-transit-melanoma`, `multi-scanner-scc`, `pdxnet`, `rms-mutation-prediction`, `cycif-skin-toxicity`, `tcga-skcm`, `xenium-skin-bcc-scc`, `xenium-bcc-anti-pd1`, `xenium-marjolin-ulcer`, `xenium-melanoma-nf1`, `xenium-merkel-tcr-t`, `xenium-melanoma-electrochemotherapy` | `cmb-mel`, `cptac-cm` |
| small intestine | `ccdi-mci`, `ccg-cupp`, `cgci-blgsp`, `gtex`, `hcmi-cmdc`, `htan-msk-multiplex`, `htan-tnp-tma-multiplex`, `pdxnet` |  |
| soft tissue | `ccdi-mci`, `cgci-blgsp`, `cmb-ov`, `cptac-sar`, `gtex`, `hcmi-cmdc`, `htan-htapp-multiplex`, `pdxnet`, `rms-mutation-prediction`, `tcga-sarc`, `xenium-crc-kras-g12c`, `xenium-neuroblastoma` | `cmb-ov`, `cptac-sar`, `qin-sarcoma`, `soft-tissue-sarcoma`, `tcga-sarc` |
| spinal cord | `ccdi-mci` |  |
| spine | `ccdi-mci`, `rms-mutation-prediction` |  |
| spleen | `cgci-blgsp`, `gtex` |  |
| stomach | `ccdi-mci`, `cgci-blgsp`, `cmb-gec`, `gtex`, `hcmi-cmdc`, `tcga-stad` | `cmb-gec`, `cptac-stad`, `tcga-stad` |
| testis | `ccdi-mci`, `cgci-blgsp`, `gtex`, `rms-mutation-prediction`, `tcga-tgct` |  |
| thymus | `ccdi-mci`, `tcga-thym` |  |
| thyroid | `ccdi-mci`, `gtex`, `pdxnet`, `tcga-thca`, `thyroid-pgp95` | `tcga-thca` |
| trachea | `ccdi-mci` |  |
| ureter | `hcmi-cmdc` |  |
| uterus | `ccdi-mci`, `cgci-blgsp`, `cptac-ucec`, `gtex`, `hcmi-cmdc`, `htan-visium-wustl`, `pdxnet`, `rms-mutation-prediction`, `tcga-ucec`, `tcga-ucs` | `cptac-ucec`, `tcga-ucec` |
| vagina | `ccdi-mci`, `gtex`, `pdxnet`, `rms-mutation-prediction` |  |
| vulva | `ccdi-mci`, `rms-mutation-prediction` |  |
| whole body |  | `eay131`, `pediatric-ct-seg`, `psma-pet-ct-lesions`, `fdg-pet-ct-lesions` |
