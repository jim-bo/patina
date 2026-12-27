#!/usr/bin/env python3
"""Write the catalog's Imaging Data Commons entries and their tables.

    pip install duckdb idc-index-data
    python3 scripts/make-idc-entries.py            # every collection below
    python3 scripts/make-idc-entries.py cptac_ov   # only these
    python3 scripts/make-idc-entries.py outlines   # catalog/tables/scan-outlines.tsv

For each collection in SLIDES and SCANS this writes catalog/<id>.toml and
catalog/tables/<id>.tsv (build.rs compiles in every file of the catalog
folder). One table row per DICOM series: a slide (IDC's SM series) or a
CT, MR or PET scan, with its folder in the bucket, the patient (case), its
exact size (the folder is listed, so the lock's size check holds) and what
IDC's index says about it. The table is the source of the entry's lock and of
the filters on its dataset page.

Everything stated in an entry comes from IDC's index of the pinned release
except the titles and the one-line notes below, which are ours. Do not edit
the written files by hand: change this script and run it again.

A collection with a table of nuclei outlines, catalog/tables/<id>-nuclei.tsv
(from make-idc-layer-table.py), gets them as a layer, and a mapping that names
its shapes (list a new one in crates/patina-core/src/mapping.rs). LAYERS below
holds the layers of collections that came with their own labels; their mappings
are written by hand.
"""

import concurrent.futures
import csv
import json
import re
import sys
import threading
import urllib.parse
import urllib.request
from pathlib import Path

import duckdb
import idc_index_data
import urllib3

VERSION = idc_index_data.__version__
RELEASE = "idc-v" + VERSION.split(".")[0]
ARTIFACTS = f"https://storage.googleapis.com/idc-index-data-artifacts/{VERSION}/release_artifacts"
ROOT = Path(__file__).resolve().parent.parent / "catalog"
CACHE = Path("/tmp/idc-tables")
COLUMNS = [
    "series", "case", "slide", "size", "modality", "dataset", "stain", "organ",
    "fixative", "embedding", "objective", "mpp", "width", "height", "images",
]
# A scan of fewer images than this is a scout or a single frame, not a stack.
MIN_IMAGES = 5
SCANS_SQL = {"CT": "CT", "MR": "MR", "PT": "PET"}

# collection: (title, organs or None to take them from the slides, note)
SLIDES = {
    "alchemist_alch": ("ALCHEMIST: resected lung cancer", ["lung"], ""),
    "bonemarrowwsi_pediatricleukemia": ("Bone marrow smears in childhood leukaemia", ["bone marrow"], "Aspirate smears, not tissue sections."),
    "catch": ("CATCH: canine skin tumours", ["skin"], "Dogs, not people: seven tumour types."),
    "ccdi_mci": ("CCDI-MCI: childhood cancers", None, "Many tumour types from the Childhood Cancer Data Initiative."),
    "ccg_cupp": ("CCG-CUPP: cancers of unknown primary", None, ""),
    "cddp_eagle_1": ("EAGLE: lung adenocarcinoma, frozen sections", ["lung"], ""),
    "cgci_blgsp": ("CGCI-BLGSP: Burkitt lymphoma with IHC", None, "H&E beside immunohistochemistry of the same patients: filter by stain."),
    "cgci_htmcp_cc": ("HTMCP: HIV+ cervical cancer with IHC", ["cervix"], "H&E beside immunohistochemistry of the same patients: filter by stain."),
    "cgci_htmcp_dlbcl": ("HTMCP: HIV+ large B-cell lymphoma with IHC", None, "H&E beside immunohistochemistry of the same patients: filter by stain."),
    "cgci_htmcp_lc": ("HTMCP: HIV+ lung cancer with IHC", ["lung"], "H&E beside immunohistochemistry of the same patients: filter by stain."),
    "cmb_aml": ("CMB-AML: acute myeloid leukaemia", ["blood", "bone marrow"], ""),
    "cmb_brca": ("CMB-BRCA: breast cancer", ["breast"], ""),
    "cmb_crc": ("CMB-CRC: colorectal cancer", ["colon", "rectum"], ""),
    "cmb_gec": ("CMB-GEC: gastro-oesophageal cancer", ["esophagus", "stomach"], ""),
    "cmb_lca": ("CMB-LCA: lung cancer", ["lung"], ""),
    "cmb_mel": ("CMB-MEL: melanoma", ["skin"], ""),
    "cmb_mml": ("CMB-MML: multiple myeloma", ["bone marrow", "blood"], ""),
    "cmb_ov": ("CMB-OV: ovarian cancer", ["ovary"], ""),
    "cmb_pca": ("CMB-PCA: prostate cancer", ["prostate", "lung"], ""),
    "cptac_aml": ("CPTAC-AML: acute myeloid leukaemia", ["bone marrow"], ""),
    "cptac_brca": ("CPTAC-BRCA: breast cancer", ["breast"], ""),
    "cptac_ccrcc": ("CPTAC-CCRCC: clear cell renal cell carcinoma", ["kidney"], "Kidney cancer."),
    "cptac_cm": ("CPTAC-CM: cutaneous melanoma", ["skin"], ""),
    "cptac_coad": ("CPTAC-COAD: colon adenocarcinoma", ["colon"], ""),
    "cptac_gbm": ("CPTAC-GBM: glioblastoma", ["brain"], ""),
    "cptac_hnscc": ("CPTAC-HNSCC: head and neck squamous cell carcinoma", ["head and neck"], "Head and neck cancer."),
    "cptac_lscc": ("CPTAC-LSCC: lung squamous cell carcinoma", ["lung"], ""),
    "cptac_luad": ("CPTAC-LUAD: lung adenocarcinoma", ["lung"], ""),
    "cptac_ov": ("CPTAC-OV: ovarian serous cystadenocarcinoma", ["ovary"], ""),
    "cptac_pda": ("CPTAC-PDA: pancreatic ductal adenocarcinoma", ["pancreas"], ""),
    "cptac_sar": ("CPTAC-SAR: sarcomas", ["soft tissue"], ""),
    "cptac_ucec": ("CPTAC-UCEC: endometrial carcinoma", ["uterus"], ""),
    "gtex": ("GTEx: normal tissue from 40 body sites", None, "Not cancer: tissue from deceased donors, a reference for what normal looks like."),
    "hcmi_cmdc": ("HCMI: tumours behind patient-derived models", None, ""),
    "htan_hms": ("HTAN-HMS: colorectal cancer, cyclic immunofluorescence", ["colon", "rectum"], ""),
    "htan_ohsu": ("HTAN-OHSU: one metastatic breast cancer, multiplex", ["breast", "bone", "liver"], ""),
    "htan_tnp_sardana": ("HTAN SARDANA: one colorectal cancer, CyCIF and H&E", ["colon"], ""),
    "htan_vanderbilt": ("HTAN-Vanderbilt: colon polyps and precancer", ["colon", "rectum"], ""),
    "htan_wustl": ("HTAN-WUSTL: pancreatic cancer, multiplex and H&E", ["pancreas"], ""),
    "icdc_glioma": ("ICDC-Glioma: canine brain tumours", ["brain"], "Dogs, not people."),
    "nlst": ("NLST: lung cancers found by CT screening", ["lung"], "The trial's CT scans (over 200,000 series) are not listed here."),
    "pdxnet": ("PDXNet: patient-derived xenografts", None, "Human tumours grown in mice."),
    "rms_mutation_prediction": ("Rhabdomyosarcoma, for mutation prediction", ["soft tissue"], ""),
    "tcga_acc": ("TCGA-ACC: adrenocortical carcinoma", ["adrenal gland"], ""),
    "tcga_blca": ("TCGA-BLCA: bladder urothelial carcinoma", ["bladder"], "Bladder cancer."),
    "tcga_brca": ("TCGA-BRCA: invasive breast carcinoma", ["breast"], "Breast cancer."),
    "tcga_cesc": ("TCGA-CESC: cervical squamous cell carcinoma and adenocarcinoma", ["cervix"], "Cervical cancer."),
    "tcga_coad": ("TCGA-COAD: colon adenocarcinoma", ["colon"], ""),
    "tcga_esca": ("TCGA-ESCA: oesophageal carcinoma", ["esophagus"], "Oesophageal cancer."),
    "tcga_gbm": ("TCGA-GBM: glioblastoma", ["brain"], ""),
    "tcga_hnsc": ("TCGA-HNSC: head and neck squamous cell carcinoma", ["head and neck"], "Head and neck cancer."),
    "tcga_kich": ("TCGA-KICH: chromophobe renal cell carcinoma", ["kidney"], "Kidney cancer."),
    "tcga_kirc": ("TCGA-KIRC: clear cell renal cell carcinoma", ["kidney"], "Kidney cancer."),
    "tcga_kirp": ("TCGA-KIRP: papillary renal cell carcinoma", ["kidney"], "Kidney cancer."),
    "tcga_lgg": ("TCGA-LGG: lower grade glioma", ["brain"], ""),
    "tcga_lihc": ("TCGA-LIHC: hepatocellular carcinoma", ["liver"], "Liver cancer."),
    "tcga_luad": ("TCGA-LUAD: lung adenocarcinoma", ["lung"], ""),
    "tcga_lusc": ("TCGA-LUSC: lung squamous cell carcinoma", ["lung"], ""),
    "tcga_meso": ("TCGA-MESO: mesothelioma", ["pleura"], ""),
    "tcga_ov": ("TCGA-OV: ovarian serous cystadenocarcinoma", ["ovary"], "Ovarian cancer."),
    "tcga_paad": ("TCGA-PAAD: pancreatic adenocarcinoma", ["pancreas"], "Pancreatic cancer."),
    "tcga_pcpg": ("TCGA-PCPG: phaeochromocytoma and paraganglioma", ["adrenal gland"], ""),
    "tcga_prad": ("TCGA-PRAD: prostate adenocarcinoma", ["prostate"], "Prostate cancer."),
    "tcga_read": ("TCGA-READ: rectal adenocarcinoma", ["rectum"], "Rectal cancer."),
    "tcga_sarc": ("TCGA-SARC: sarcomas", ["soft tissue"], ""),
    "tcga_skcm": ("TCGA-SKCM: melanoma", ["skin"], ""),
    "tcga_stad": ("TCGA-STAD: stomach adenocarcinoma", ["stomach"], "Stomach cancer."),
    "tcga_tgct": ("TCGA-TGCT: testicular germ cell tumours", ["testis"], ""),
    "tcga_thca": ("TCGA-THCA: thyroid carcinoma", ["thyroid"], "Thyroid cancer."),
    "tcga_thym": ("TCGA-THYM: thymoma", ["thymus"], ""),
    "tcga_ucec": ("TCGA-UCEC: endometrial carcinoma", ["uterus"], ""),
    "tcga_ucs": ("TCGA-UCS: uterine carcinosarcoma", ["uterus"], ""),
}
# Collections with scans only.
SCANS = {
    "acrin_nsclc_fdg_pet": ("ACRIN 6668: lung cancer FDG-PET", ["lung"], ""),
    "adrenal_acc_ki67_seg": ("Adrenocortical carcinoma CT with Ki-67", ["adrenal gland"], ""),
    "advanced_mri_breast_lesions": ("Advanced breast MRI of lesions", ["breast"], ""),
    "breast_mri_nact_pilot": ("Breast MRI during neoadjuvant chemotherapy (pilot)", ["breast"], ""),
    "c4kc_kits": ("KiTS19: kidney tumour CT", ["kidney"], ""),
    "colorectal_liver_metastases": ("Colorectal liver metastases CT", ["liver"], ""),
    "covid_19_ar": ("COVID-19 chest imaging (Arkansas)", ["lung"], ""),
    "cptac_stad": ("CPTAC-STAD: stomach adenocarcinoma CT", ["stomach"], ""),
    "ct_colonography": ("CT colonography screening (ACRIN 6664)", ["colon"], ""),
    "ct_lymph_nodes": ("CT of lymph nodes, chest and abdomen", ["lymph node"], ""),
    "fdg_pet_ct_lesions": ("Whole-body FDG-PET/CT with lesions (Tübingen)", ["whole body"], ""),
    "hcc_tace_seg": ("Hepatocellular carcinoma CT before and after TACE", ["liver"], "Liver cancer."),
    "ispy1": ("I-SPY 1: breast MRI during neoadjuvant chemotherapy", ["breast"], ""),
    "lidc_idri": ("LIDC-IDRI: lung nodule CT", ["lung"], ""),
    "lung_pet_ct_dx": ("Lung cancer CT and PET/CT with diagnosis", ["lung"], ""),
    "mediastinal_lymph_node_seg": ("Mediastinal lymph node CT", ["lymph node"], ""),
    "nsclc_radiogenomics": ("NSCLC Radiogenomics: lung CT and PET/CT", ["lung"], ""),
    "nsclc_radiomics": ("NSCLC-Radiomics (Lung1): lung cancer CT", ["lung"], ""),
    "pancreas_ct": ("Pancreas-CT: healthy pancreas", ["pancreas"], ""),
    "pediatric_ct_seg": ("Paediatric CT of chest, abdomen and pelvis", ["whole body"], ""),
    "prostate_mri_us_biopsy": ("Prostate MRI with biopsy (UCLA)", ["prostate"], "The ultrasound volumes are not listed: the slice viewer does not show them."),
    "prostatex": ("PROSTATEx: prostate MRI", ["prostate"], ""),
    "psma_pet_ct_lesions": ("PSMA PET/CT of prostate cancer", ["prostate", "whole body"], ""),
    "qin_breast": ("QIN Breast: PET/CT and MRI during treatment", ["breast"], ""),
    "remind": ("ReMIND: brain tumour surgery MRI", ["brain"], "The intraoperative ultrasound is not listed: the slice viewer does not show it."),
    "soft_tissue_sarcoma": ("Soft tissue sarcoma PET/CT and MRI", ["soft tissue"], ""),
    "spine_mets_ct_seg": ("Spine metastases CT", ["bone"], ""),
    "stageii_colorectal_ct": ("Stage II colorectal cancer CT", ["colon", "rectum"], ""),
    "upenn_gbm": ("UPenn-GBM: glioblastoma MRI", ["brain"], ""),
    "4d_lung": ("4D-Lung: respiratory-correlated (4D) CT during radiotherapy", ["lung"], ""),
    "acrin_6698": ("ACRIN 6698: breast diffusion MRI (I-SPY 2)", ["breast"], "A sub-study of I-SPY 2: many patients are in both."),
    "acrin_contralateral_breast_mr": ("ACRIN 6667: MRI of the contralateral breast", ["breast"], ""),
    "acrin_flt_breast": ("ACRIN 6688: FLT-PET/CT of breast cancer", ["breast"], ""),
    "anti_pd_1_lung": ("Anti-PD-1 immunotherapy: lung CT and PET/CT", ["lung"], ""),
    "breast_diagnosis": ("BREAST-DIAGNOSIS: breast MRI", ["breast"], ""),
    "cc_tumor_heterogeneity": ("Cervical cancer PET/CT and MRI during radiotherapy", ["cervix"], ""),
    "ct_vs_pet_ventilation_imaging": ("Lung ventilation, CT against PET", ["lung"], ""),
    "ctpred_sunitinib_pannet": ("Pancreatic neuroendocrine tumour CT before sunitinib", ["pancreas"], ""),
    "duke_breast_cancer_mri": ("Duke breast cancer MRI", ["breast"], ""),
    "ea1141": ("EA1141: abbreviated breast MRI screening", ["breast"], "The mammography is not listed: the slice viewer does not show it."),
    "eay131": ("NCI-MATCH (EAY131): scans of many tumour types", ["whole body"], "Patients of a precision medicine trial with advanced cancers."),
    "exact": ("ExACT: anal cancer staging", ["anus"], ""),
    "ispy2": ("I-SPY 2: breast MRI during neoadjuvant chemotherapy", ["breast"], ""),
    "lctsc": ("Lung CT segmentation challenge 2017", ["lung"], ""),
    "ldct_and_projection_data": ("Low-dose CT of head, chest and abdomen", ["lung", "liver", "brain"], "The raw projection data are not listed."),
    "lung_fused_ct_pathology": ("Lung CT fused with pathology", ["lung"], "The slides are not in IDC."),
    "lungct_diagnosis": ("LungCT-Diagnosis: lung adenocarcinoma CT", ["lung"], ""),
    "naf_prostate": ("NaF-PET/CT of prostate cancer", ["prostate", "bone"], ""),
    "nsclc_radiomics_genomics": ("NSCLC-Radiomics-Genomics (Lung3): lung CT", ["lung"], ""),
    "nsclc_radiomics_interobserver1": ("NSCLC-Radiomics: CT outlined by several readers", ["lung"], ""),
    "pancreatic_ct_cbct_seg": ("Pancreatic cancer CT and cone-beam CT", ["pancreas"], ""),
    "pelvic_reference_data": ("Pelvic CT pairs for registration", ["prostate", "anus"], ""),
    "prostate_3t": ("Prostate-3T: prostate MRI", ["prostate"], ""),
    "prostate_anatomical_edge_cases": ("Prostate CT with unusual anatomy", ["prostate"], ""),
    "prostate_diagnosis": ("PROSTATE-DIAGNOSIS: prostate MRI", ["prostate"], ""),
    "prostate_fused_mri_pathology": ("Prostate MRI fused with pathology", ["prostate"], "The slides are not in IDC."),
    "prostate_mri": ("PROSTATE-MRI: prostate MRI before surgery", ["prostate"], ""),
    "qin_breast_02": ("QIN-BREAST-02: breast MRI during treatment", ["breast"], ""),
    "qin_breast_dce_mri": ("QIN Breast DCE-MRI: dynamic contrast-enhanced MRI during treatment", ["breast"], ""),
    "qin_lung_ct": ("QIN Lung CT", ["lung"], ""),
    "qin_prostate_repeatability": ("QIN Prostate: repeat MRI", ["prostate"], ""),
    "qin_sarcoma": ("QIN-SARCOMA: soft tissue sarcoma MRI", ["soft tissue"], ""),
    "rider_breast_mri": ("RIDER breast MRI: repeat scans", ["breast"], ""),
    "rider_lung_ct": ("RIDER lung CT: repeat scans", ["lung"], ""),
    "rider_lung_pet_ct": ("RIDER lung PET/CT", ["lung"], ""),
    "rider_pilot": ("RIDER pilot: lung cancer CT", ["lung"], ""),
    "spie_aapm_lung_ct_challenge": ("SPIE-AAPM lung nodule challenge CT", ["lung"], ""),
    "spinal_multiple_myeloma_seg": ("Multiple myeloma of the spine, dual-energy CT", ["bone", "bone marrow"], ""),
    "varepop_apollo": ("VA APOLLO: scans of veterans with cancer", ["lung", "esophagus", "pancreas", "rectum", "head and neck"], ""),
    "vestibular_schwannoma_mc_rc": ("Vestibular schwannoma MRI, several centres", ["brain"], ""),
    "vestibular_schwannoma_seg": ("Vestibular schwannoma MRI", ["brain"], ""),
}
# Anatomy in IDC's words -> the catalog's organ, first match wins.
ORGANS = [
    (r"lymph|spleen|tonsil", "lymph node"), (r"bone marrow|hematopoietic", "bone marrow"),
    (r"blood", "blood"), (r"cerebr|cerebell|brain|occipital|frontal|parietal|temporal lobe|ventricle|meninges|spinal|pituitary|cauda|mening", "brain"),
    (r"adrenal", "adrenal gland"), (r"mammary|breast", "breast"),
    (r"bronch|lung|lower respiratory", "lung"), (r"pleura", "pleura"),
    (r"esophag|gastroesoph", "esophagus"), (r"stomach", "stomach"),
    (r"small intestine|ileum|jejun|duoden", "small intestine"), (r"rect", "rectum"),
    (r"colon|cecum|appendix", "colon"), (r"liver|hepat", "liver"),
    (r"bile|gallbladder|vater", "bile duct"), (r"pancrea", "pancreas"),
    (r"kidney|renal", "kidney"), (r"bladder", "bladder"), (r"prostat", "prostate"),
    (r"testis|testic", "testis"), (r"cervix", "cervix"),
    (r"uter|endometr", "uterus"), (r"ovary|adnexa", "ovary"), (r"fallopian", "fallopian tube"),
    (r"vagina", "vagina"), (r"thyroid", "thyroid"), (r"thymus", "thymus"),
    (r"skin", "skin"), (r"eye|orbit|uvea", "eye"), (r"heart|atrial|atrium|ventric", "heart"),
    (r"artery|aorta|vein", "blood vessel"), (r"nerve", "nerve"),
    (r"salivary|parotid|head and neck|tongue|mouth|larynx|pharynx|gum|palate|oral", "head and neck"),
    (r"soft tissue|muscle|adipose|connective|sarcoma|peritone|omentum|musculoskel", "soft tissue"),
    (r"bone|femur|rib|vertebra|skull|mandible", "bone"),
]
SPDX = {"CC BY 3.0": "CC-BY-3.0", "CC BY 4.0": "CC-BY-4.0", "CC BY-NC 3.0": "CC-BY-NC-3.0", "CC BY-NC 4.0": "CC-BY-NC-4.0"}
CLEAR = ["Ag Immune stain", "Immune stain", "nuclear", "protein", "anti-"]
# Slides whose published files name a stain the image does not show, by series:
# each was opened, and shows H&E. One was labelled IHC, four unstained, and one
# had no stain stated.
SEEN = {
    "e51b8425-451c-44bb-9bab-1cfb89b13a55": "H&E",  # cmb_lca MSB-04347-03-03, IHC
    "48aaeb8a-cbc5-435d-bf1a-da7a64819f8c": "H&E",  # cmb_gec MSB-09006-01-03, unstained
    "8556968a-21ce-44ce-85f3-fe24d5a91031": "H&E",  # cmb_pca MSB-00030-01-02, unstained
    "e2bb960b-05b2-4768-8a34-1ad9694bf473": "H&E",  # cmb_mml MSB-00440-01-02, unstained
    "7699a43c-46f5-4eb8-92bf-ac9b409ecf8e": "H&E",  # cmb_mml MSB-07859-01-02, unstained
    "e9c7eab8-5a6f-43eb-b7e5-b597592d071f": "H&E",  # cmb_aml MSB-04591-13-02, not stated
}


# Outlines (DICOM SEG) people drew or corrected, on scans the entries hold:
# IDC's analysis result, or its collection where the scans came with them.
# Left out: masks no one corrected; ones stored as shades (fractional), which
# have no edge; IDC's other buckets, which Patina does not read; test runs of
# algorithms (QIN-LungCT-Seg); PROSTATEx, labelled manual but described as
# drawn by a network; and NSCLC Radiogenomics, whose tumours are named "Heart".
OUTLINES = [
    "adrenal_acc_ki67_seg", "advanced_mri_breast_lesions", "bamf_aimi_annotations", "c4kc_kits",
    "colorectal_liver_metastases", "ct_lymph_nodes", "dicom_lidc_idri_nodules", "fdg_pet_ct_lesions",
    "hcc_tace_seg", "mediastinal_lymph_node_seg", "pancreas_ct_seg",
    "prostate_mri_us_biopsy_dicom_annotations", "psma_pet_ct_lesions", "qin_prostate_repeatability",
    "rcc_aid", "rider_lung_ct", "rider_lungct_seg", "spine_mets_ct_seg",
]
# The same in radiotherapy's format (RTSTRUCT). RIDER-LungCT-Seg is left out:
# it publishes the same outlines as masks, above.
CONTOURS = [
    "4d_lung", "cc_tumor_heterogeneity", "cptac_ccrcc_tumor_annotations", "cptac_pda_tumor_annotations",
    "cptac_ucec_tumor_annotations", "eay131_tumor_annotations", "lctsc", "nsclc_radiomics",
    "nsclc_radiomics_interobserver1", "pancreatic_ct_cbct_seg", "pediatric_ct_seg",
    "prostate_anatomical_edge_cases", "soft_tissue_sarcoma", "vestibular_schwannoma_seg",
]


def index(name):
    p = CACHE / f"{VERSION}-{name}.parquet"
    if not p.exists():
        CACHE.mkdir(exist_ok=True)
        urllib.request.urlretrieve(f"{ARTIFACTS}/{name}.parquet", p)
    return p


def listed_size(pool, bucket, uuid, tries=4):
    """Exact bytes in a series folder."""
    total, token = 0, None
    while True:
        url = f"https://{bucket}.s3.amazonaws.com/?list-type=2&prefix={uuid}/"
        if token:
            url += "&continuation-token=" + urllib.parse.quote(token, safe="")
        r = pool.request("GET", url, timeout=60, retries=urllib3.Retry(tries, backoff_factor=0.5, status_forcelist=[500, 503]))
        if r.status != 200:
            raise RuntimeError(f"{url}: {r.status}")
        body = r.data.decode()
        total += sum(int(s) for s in re.findall(r"<Size>(\d+)</Size>", body))
        m = re.search(r"<NextContinuationToken>([^<]+)</NextContinuationToken>", body)
        if not m:
            return total
        token = m.group(1)


def sizes_of(series):
    """Folder sizes, kept in the cache folder: a series never changes."""
    path = CACHE / "sizes.json"
    known = json.loads(path.read_text()) if path.exists() else {}
    todo = [s for s in series if s[1] not in known]
    if todo:
        # A normal client's pace: S3 allows thousands of requests a second.
        pool = urllib3.PoolManager(maxsize=48, ca_certs=ca_file())
        lock = threading.Lock()

        def one(s):
            n = listed_size(pool, *s)
            with lock:
                known[s[1]] = n
                if len(known) % 5000 == 0:
                    print(f"  {len(known)} folders", flush=True)

        try:
            with concurrent.futures.ThreadPoolExecutor(48) as ex:
                list(ex.map(one, todo))
        finally:
            path.write_text(json.dumps(known))
    return known


def ca_file():
    import os
    return os.environ.get("SSL_CERT_FILE") or os.environ.get("REQUESTS_CA_BUNDLE")


def clean(v):
    if v is None:
        return ""
    if isinstance(v, list):
        v = ", ".join(x for x in v if x and x != "None used")
    return re.sub(r"\s+", " ", str(v)).strip()


def stain_of(words, light):
    """IDC's stain words as a short name: H&E, IHC: CD20, Giemsa, …"""
    words = [w for w in (words or []) if w]
    low = " ".join(words).lower()
    if not words:
        return "Multiplex (markers not stated)" if "fluor" in (light or "").lower() else ""
    if words == ["None used"]:
        return "Unstained"
    if len(words) <= 2 and "hematoxylin" in low and "eosin" in low:
        return "H&E"
    if "giemsa" in low:
        return "Giemsa"
    if "eber" in low:
        return "ISH: EBER"
    if len(words) >= 3 or "fluor" in (light or "").lower():
        n = len([w for w in words if w not in ("Hematoxylin", "DAPI")])
        kind = "Multiplex IHC" if "hematoxylin" in low else "Multiplex IF"
        return f"{kind}: {n} markers" if n != 1 else f"{kind}: 1 marker"
    if "immun" in low:
        name = words[0]
        for c in CLEAR:
            name = name.replace(c, "")
        name = re.sub(r"\s+", " ", name).strip()
        return f"IHC: {name}" if name and name != "Immunohistochemical stain" else "IHC"
    return words[0]


FAMILIES = ["H&E", "IHC", "ISH", "Giemsa", "Multiplex IF", "Multiplex IHC", "Unstained"]


def family(stain):
    """The entry-level stain: IHC: CD20 -> IHC. Names outside FAMILIES (one
    slide set coded as a dye by its source) stay on the slides only."""
    s = stain.split(":")[0]
    return s if s in FAMILIES else ""


def organs_of(counts):
    out = {}
    for name, n in counts.items():
        for pat, organ in ORGANS:
            if re.search(pat, name):
                out[organ] = out.get(organ, 0) + n
                break
    return [o for o, _ in sorted(out.items(), key=lambda x: (-x[1], x[0]))]


def label_of(collection, slide):
    if collection.startswith("tcga_"):
        return "Diagnostic" if re.search(r"-DX\w*$", slide) else "Frozen"
    return ""


def spacing(mm):
    """Micrometres per pixel. Above 20 the source wrote something else there
    (HTAN WUSTL has the image's width)."""
    return f"{mm * 1000:.4g}" if mm and mm <= 0.02 else ""


# Scanners write the body part as one word, or not usefully at all.
PARTS = {
    "wholebody": "whole body", "chestabdpelvis": "chest, abdomen and pelvis",
    "headneck": "head and neck", "abdomenpelvis": "abdomen and pelvis",
    "chestabdomen": "chest and abdomen", "neckchest": "neck and chest",
    "neckchestabdpelv": "neck to pelvis", "neckchestabdomen": "neck to abdomen",
    "cspine": "cervical spine", "tspine": "thoracic spine", "lspine": "lumbar spine",
    "tlspine": "thoracic and lumbar spine", "lsspine": "lumbar and sacral spine",
    "lowerlimb": "leg", "thorax": "chest", "adrenal": "adrenal gland",
    "unknown": "", "other": "", "outside fil": "", "wo inter": "",
}


def part_of(v):
    v = clean(v).lower()
    return PARTS.get(v, v)


def count(n, one, many=None):
    return f"{n:,} {one if n == 1 else many or one + 's'}"


def contours(scans):
    """The rows of `outlines` that are RTSTRUCT."""
    rows = duckdb.connect().execute(f"""
        select i.aws_bucket, i.crdc_series_uuid, i.PatientID, t.crdc_series_uuid,
               coalesce(nullif(lower(i.analysis_result_id), ''), i.collection_id) as src,
               s.ROIGenerationAlgorithms, i.source_DOI, i.license_short_name, s.ROINames
        from '{idc_index_data.IDC_INDEX_PARQUET_FILEPATH}' i
        join '{index('rtstruct_index')}' s using (SeriesInstanceUID)
        join '{idc_index_data.IDC_INDEX_PARQUET_FILEPATH}' t on t.SeriesInstanceUID = s.referenced_SeriesInstanceUID
        where i.Modality = 'RTSTRUCT' and i.instanceCount = 1
        order by src, i.PatientID, t.crdc_series_uuid, i.SeriesDescription, i.crdc_series_uuid""").fetchall()

    def flat(v):
        return [x for y in v or [] for x in (y if isinstance(y, list) else [y])]

    def lesion(r):
        return r[3], r[4], re.sub(r"[ -]*SEED POINT", "", " ".join(flat(r[8])).upper())

    def is_seed(r):
        return any("SEED POINT" in n for n in flat(r[8]))

    rows = [r for r in rows if r[4] in CONTOURS and r[3] in scans]
    # A point a program put inside an outline says nothing the outline does
    # not; one with no outline is all there is of that lesion.
    outlined = {lesion(r) for r in rows if not is_seed(r)}
    kept = []
    for r in rows:
        if is_seed(r) and lesion(r) in outlined:
            continue
        made = {m for m in flat(r[5]) if m}
        if made == {"AUTOMATIC"}:
            continue
        kept.append((*r[:5], made.pop() if len(made) == 1 else "MIXED" if made else "UNSTATED", *r[6:8]))
        # Patina finds the bucket by the licence.
        assert (r[0] == "idc-open-data-cr") == r[7].startswith("CC BY-NC"), r
    return kept


def outlines():
    """catalog/tables/scan-outlines.tsv: which masks belong to which scan."""
    scans = set()
    for p in (ROOT / "tables").glob("*.tsv"):
        lines = [x.split("\t") for x in p.read_text().splitlines() if not x.startswith("#")]
        if "modality" in lines[0]:
            series, kind = lines[0].index("series"), lines[0].index("modality")
            scans |= {r[series] for r in lines[1:] if r[kind] in SCANS_SQL.values()}
    rows = duckdb.connect().execute(f"""
        select i.aws_bucket, i.crdc_series_uuid, i.PatientID, t.crdc_series_uuid,
               coalesce(nullif(lower(i.analysis_result_id), ''), i.collection_id) as src,
               s.AlgorithmType, i.source_DOI, i.license_short_name
        from '{idc_index_data.IDC_INDEX_PARQUET_FILEPATH}' i
        join '{index('seg_index')}' s using (SeriesInstanceUID)
        join '{idc_index_data.IDC_INDEX_PARQUET_FILEPATH}' t on t.SeriesInstanceUID = s.segmented_SeriesInstanceUID
        where i.Modality = 'SEG' and i.instanceCount = 1 and i.aws_bucket = 'idc-open-data'
          and s.SegmentationType != 'FRACTIONAL' and s.AlgorithmType != 'AUTOMATIC'
        order by src, i.PatientID, t.crdc_series_uuid, i.SeriesDescription, i.crdc_series_uuid""").fetchall()
    rows = [r for r in rows if r[4] in OUTLINES and r[3] in scans and (r[4] != "bamf_aimi_annotations" or r[5] == "SEMIAUTOMATIC")]
    rows += contours(scans)
    sizes = sizes_of([(r[0], r[1]) for r in rows])
    with (ROOT / "tables" / "scan-outlines.tsv").open("w") as f:
        f.write(f"# Published outlines on the catalog's scans, idc-index-data {VERSION}: `series` holds the outlines, `scan` is what they are on\n")
        f.write("series\tcase\tslide\tsize\tscan\tset\tmade\tdoi\tlicence\n")
        for r in rows:
            f.write("\t".join([r[1], r[2], "", str(sizes[r[1]]), r[3], r[4], r[5].lower(), r[6], r[7]]) + "\n")
    print(f"{len(rows)} files on {len({r[3] for r in rows})} scans")


def main():
    if sys.argv[1:] == ["outlines"]:
        return outlines()
    want = sys.argv[1:] or [*SLIDES, *SCANS]
    con = duckdb.connect()
    idx = idc_index_data.IDC_INDEX_PARQUET_FILEPATH
    names = {c: n for c, n in con.sql(
        f"select collection_id, collection_name from '{index('collections_index')}'").fetchall()}
    data = {}
    for c in want:
        slides = con.execute(f"""
            select i.aws_bucket, i.crdc_series_uuid, i.PatientID, s.ContainerIdentifier,
                   s.staining_usingSubstance_CodeMeaning, s.illuminationType_CodeMeaning,
                   s.primaryAnatomicStructure_CodeMeaning, s.tissueFixative_CodeMeaning,
                   s.embeddingMedium_CodeMeaning, s.ObjectiveLensPower, s.min_PixelSpacing_2sf,
                   s.max_TotalPixelMatrixColumns, s.max_TotalPixelMatrixRows,
                   i.license_short_name, i.source_DOI
            from '{idx}' i join '{index('sm_index')}' s using (SeriesInstanceUID)
            where i.collection_id = ? and i.Modality = 'SM'
            order by i.PatientID, s.ContainerIdentifier, i.crdc_series_uuid""", [c]).fetchall()
        scans = [] if c == "nlst" else con.execute(f"""
            select aws_bucket, crdc_series_uuid, PatientID, Modality, SeriesDescription,
                   BodyPartExamined, instanceCount, license_short_name, source_DOI
            from '{idx}'
            where collection_id = ? and Modality in ('CT', 'MR', 'PT') and instanceCount >= {MIN_IMAGES}
              and analysis_result_id is null
              and PhotometricInterpretation like 'MONOCHROME%' and sop_class_name not ilike '%secondary capture%'
            order by PatientID, StudyDate, StudyInstanceUID, Modality, try_cast(SeriesNumber as int), crdc_series_uuid
            """, [c]).fetchall()
        data[c] = (slides, scans)
    sizes = sizes_of([(r[0], r[1]) for sl, sc in data.values() for r in [*sl, *sc]])
    (ROOT / "tables").mkdir(exist_ok=True)
    for c, (slides, scans) in data.items():
        write(c, names.get(c, c), slides, scans, sizes)


def nuclei_layer(eid):
    """The [[layers]] block of the collection's nuclei outlines, or ""."""
    path = ROOT / "tables" / f"{eid}-nuclei.tsv"
    if not path.exists():
        return ""
    with path.open() as f:
        rows = list(csv.DictReader((l for l in f if l[0] != "#"), delimiter="\t"))
    found = sorted(int(r["annotations"]) for r in rows)
    failed = sum(r["check"] == "failed" for r in rows)
    if any(r["check"] == "unchecked" for r in rows):
        check = ("The makers did not check this cancer's slides one by one, and say its outlines "
                 "are not as good as those of the ten cancers they checked.")
    else:
        check = (f"The makers sampled every slide and marked {failed} of these {len(rows):,} as not "
                 "acceptable; the layer's details say which each slide is.")
    # As Layer::too_many (crates/patina-catalog/src/layers.rs) works it out.
    over = sum(int(r["size"]) + int(r["annotations"]) * (20 + len(f"{eid}/nuclei")) > 999_000_000
               for r in rows)
    if over:
        check += f" {count(over, 'slide has', 'slides have')} more nuclei than a server can give out, so only a project on your own computer can have theirs."
    text = (f"Nuclei across the whole slide, each outlined by a deep-learning segmentation model, with its area; "
            f"half the slides have more than {found[len(found) // 2]:,}. {check} They become detections, which "
            "the slide's measurements, classifiers and Explore plots use like Patina's own. "
            "Data: doi:10.7937/TCIA.2019.4A4DKP9U; DICOM: doi:10.5281/zenodo.11099004.")
    (ROOT / "mappings" / f"{eid}.toml").write_text(f"""# Written by scripts/make-idc-entries.py: change the script, not this file.
# The nuclei layer has no classes: every shape is a nucleus, which the DICOM
# files say with a SNOMED CT code. The format is described in
# docs/reference/mappings.md.
schema = 1
dataset = "{eid}@{RELEASE}"

[evidence.dicom]
text = "The annotation files' own property code (Imaging Data Commons)"
url = "https://doi.org/10.5281/zenodo.11099004"

[evidence.paper]
text = "Hou et al., Scientific Data 2020"
url = "https://doi.org/10.1038/s41597-020-0528-1"

[[labels]]
layer = "nuclei"
source = "*"
label = "nucleus"
fit = "exact"
meaning = "One outline per nucleus, drawn by a segmentation model; its cell type is not stated"
evidence = ["dicom", "paper"]
""")
    return f"""
# The files are large, so they come only when asked for.
[[layers]]
id = "nuclei"
title = "Nuclei (Pan-Cancer segmentation)"
maker = "Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons"
role = "nuclei"
table = "{eid}-nuclei.tsv"
format = "dicom-ann"
becomes = "detections"
on_request = true
# "generated and stored in 4,000 by 4,000 pixel tiles"; narrow tiles at the
# slide's edge were left out (Hou et al. 2020, Usage Notes).
searched_tiles = 4000
licence = "CC-BY-4.0"
description = {json.dumps(text)}
method = "Deep-learning nucleus segmentation run by Stony Brook University across TCGA, stored as DICOM bulk annotations by the Imaging Data Commons"
citation = "Hou et al., Scientific Data 2020, doi:10.1038/s41597-020-0528-1"
"""


def bone_marrow_layer(id, title, description, method):
    return f"""
[[layers]]
id = "{id}"
title = "{title}"
maker = "Höfener et al. 2025 (Fraunhofer MEVIS and University Hospital Erlangen), converted to DICOM by the Imaging Data Commons"
role = "annotation"
table = "bonemarrowwsi-pediatricleukemia-{id}.tsv"
format = "dicom-ann"
description = {json.dumps(description)}
method = {json.dumps(method)}
citation = "Höfener et al. 2025, arXiv:2509.15895; data doi:10.5281/zenodo.14933087"
"""


# collection: (words for `contents`, the [[layers]] blocks)
LAYERS = {
    "bonemarrowwsi_pediatricleukemia": (["cell-labels", "region-annotations"], "".join([
        bone_marrow_layer(
            "labelled-cells", "Cell types agreed by experts",
            "28,459 cells on 114 of the slides, each in a box with its type: 49 classes, from blasts to "
            "platelets, with artifacts and cells too damaged to name among them. Only cells inside the marked "
            "regions were boxed, and some rare ones elsewhere, so they are not a count of the smear.",
            "Boxes drawn by hand. Five haematology experts then named the cells one after another until at least "
            "two had seen a cell and at least half of its labels agreed; from the second look on they could "
            "check the earlier label instead of naming the cell afresh"),
        bone_marrow_layer(
            "unlabelled-cells", "Cells without a type",
            "16,346 cells on 97 other slides, each in a box; nobody named their types.",
            "Boxes drawn by hand around the cells in the marked regions"),
        bone_marrow_layer(
            "regions", "Regions chosen for labelling",
            "815 areas on all 246 slides where the cells lie side by side, mostly squares of 2,048 pixels (about a quarter of a millimetre).",
            "Drawn by hand where the smear is one cell thick"),
    ])),
}


def write(c, name, slides, scans, sizes):
    title, organs, note = SLIDES.get(c) or SCANS[c]
    eid = c.replace("_", "-")
    buckets = {r[0] for r in [*slides, *scans]}
    bucket = max(buckets, key=lambda b: sum(r[0] == b for r in [*slides, *scans]))
    licences = {r[13] for r in slides} | {r[7] for r in scans}
    if len(licences) != 1:
        raise SystemExit(f"{c}: licences {licences}: an entry has one licence")
    licence = SPDX[licences.pop()]
    rows, stains, anatomy = [], {}, {}
    for r in slides:
        stain = SEEN.get(r[1]) or stain_of(r[4], r[5])
        stains[stain] = stains.get(stain, 0) + 1
        where = clean(r[6]).lower()
        anatomy[where] = anatomy.get(where, 0) + 1
        slide = clean(r[3]) or r[1]
        rows.append([r[0], r[1], r[2], slide, sizes[r[1]], "Slide", label_of(c, slide), stain, where,
                     clean(r[7]), clean(r[8]), clean(r[9]), spacing(r[10]),
                     clean(r[11]), clean(r[12]), ""])
    if len(stains) > 1 and "" in stains:
        for r in rows:
            r[7] = r[7] or "Not stated"
        stains["Not stated"] = stains.pop("")
    for r in scans:
        kind = SCANS_SQL[r[3]]
        rows.append([r[0], r[1], r[2], clean(r[4]) or f"{kind} series", sizes[r[1]], kind, "", "",
                     part_of(r[5]), "", "", "", "", "", "", str(r[6])])
    cols = COLUMNS + (["bucket"] if len(buckets) > 1 else [])
    with (ROOT / "tables" / f"{eid}.tsv").open("w") as f:
        f.write(f"# IDC collection {c}, idc-index-data {VERSION}\n" + "\t".join(cols) + "\n")
        for r in sorted(rows, key=lambda r: (r[2], r[5] != "Slide")):
            f.write("\t".join(map(str, r[1:])) + (f"\t{r[0]}" if len(buckets) > 1 else "") + "\n")
    organs = organs or organs_of(anatomy)
    fams = {}
    for s, n in stains.items():
        if family(s):
            fams[family(s)] = fams.get(family(s), 0) + n
    fams = [s for s, _ in sorted(fams.items(), key=lambda x: -x[1])] or (["H&E"] if slides and not stains.get("Not stated") else [])
    kinds = {}
    for r in scans:
        kinds[SCANS_SQL[r[3]]] = kinds.get(SCANS_SQL[r[3]], 0) + 1
    kinds = sorted(kinds, key=lambda k: -kinds[k])
    fluor = any(s.startswith("Multiplex") for s in stains)
    modalities = ((["brightfield"] if any(not s.startswith("Multiplex") for s in stains) else [])
                  + (["multiplex"] if fluor else []) + kinds)
    patients = {r[2] for r in slides}
    scanned = {r[2] for r in scans}
    both = len(patients & scanned)
    parts = []
    if slides:
        parts.append(f"{count(len(slides), 'slide')} from {count(len(patients), 'subject' if c in ('catch', 'pdxnet', 'gtex') else 'patient')}.")
    if scans:
        # MR is DICOM's code; people read MRI everywhere in Patina.
        said = ["MRI" if k == "MR" else k for k in kinds]
        kinds_text = said[0] if len(said) == 1 else ", ".join(said[:-1]) + " and " + said[-1]
        parts.append(f"{count(len(scans), kinds_text + ' series', kinds_text + ' series')} from {count(len(scanned), 'patient')}.")
    if both:
        parts.append(f"{count(both, 'patient has', 'patients have')} both slides and scans.")
    if note:
        parts.append(note)
    parts.append(f"IDC collection {name}.")
    dois = sorted({r[14] for r in slides if r[14]} | {r[8] for r in scans if r[8]})
    q = json.dumps
    nuclei = nuclei_layer(eid)
    own, layers = LAYERS.get(c, ([], ""))
    toml = f"""# Written by scripts/make-idc-entries.py from idc-index-data {VERSION}: change
# the script, not this file.
schema = 1
id = {q(eid)}
version = {q(RELEASE)}
title = {q(title, ensure_ascii=False)}
homepage = "https://portal.imaging.datacommons.cancer.gov/explore/filters/?collection_id={c}"
citation = {q("IDC collection " + name + ", " + ", ".join("doi:" + d for d in dois))}
licence = {q(licence)}
licence_note = "{'Non-commercial use only. ' if '-NC' in licence else ''}Attribution: cite the source{'s' if len(dois) > 1 else ''} above and the Imaging Data Commons."
terms = "none"
modalities = {q(modalities)}
stains = {q(fams)}
slides = {len(slides)}
scans = {len(scans)}
size_bytes = {sum(r[4] for r in rows)}
description = {q(' '.join(parts), ensure_ascii=False)}
organs = {q(organs)}
contents = {q((['slides'] if slides else []) + (['scans'] if scans else []) + (['cell-outlines'] if nuclei else []) + own)}
kb = {q('cptac' if c.startswith('cptac_') else '')}
state = "verified"

[source]
adapter = "idc"
bucket = {q(bucket)}
region = "us-east-1"
collection = {q(c)}
table = {q(eid + '.tsv')}
{nuclei}{layers}"""
    (ROOT / f"{eid}.toml").write_text(toml)
    print(f"{eid}: {len(slides)} slides, {len(scans)} scans, {fams}, {len(organs)} organs", flush=True)


if __name__ == "__main__":
    main()
