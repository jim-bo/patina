---
name: patina-pathology-language
description: Wording rules for pathology text about slides, stains, cells, specimens and tumours. Use when writing or reviewing Patina notes, findings, slide or dataset descriptions, workflow steps, figure legends, docs or interface text that describes tissue.
---

# Pathology language

> **Not checked by a specialist.** An agent wrote this guide from published sources on 2026-12-25. No pathologist has
> reviewed it, and it hasn't been tested on agents. If a pathologist says otherwise, they are right and this guide is wrong.

For agents that write or review text about tissue. You already know the vocabulary. This page covers the
places where correct-sounding words say the wrong thing. For scans, use [the radiology guide](../patina-radiology-language/SKILL.md).

Numbers in brackets point to [Sources](#sources). A dagger (†) marks common usage that was not checked against
a source, so a pathologist's word overrides it.

**Contents:** [Rules](#six-rules) · [Words to keep apart](#words-to-keep-apart) · [Say this instead](#say-this-instead) ·
[How sure](#how-sure-you-are) · [Examples](#examples) · [Words with two meanings](#words-that-mean-something-else-elsewhere) ·
[Reviewing](#reviewing-text) · [Sources](#sources)

## Six rules

1. **Describe, then interpret, and keep the two apart.** Say what is on the slide (architecture, cells, stain),
   then what it may mean. An agent's finding is a proposal, never a diagnosis.
2. **Never supply a fact you were not given.** Specimen type, site, clone, grade, stage and clinical history come
   from the record or from the person. If one is missing, write "not stated".
3. **"Not seen" is not "absent".** Say what you looked at: "No mitoses seen in the 2 mm² viewed." "Not assessed"
   is a third thing.
4. **Every number has a unit, a denominator and an area.** "30%" of what, counted where?
5. **Keep published labels exactly as published.** Quote them, then explain. The same label means different things
   in different datasets.
6. **Match the reader.** A note to a pathologist uses the precise term. Interface text and docs use a plain word
   when it is equally exact, and explain a term once when it is not.

## Words to keep apart

| Do not swap | Difference |
| --- | --- |
| case, specimen, block, section, slide, slide image | A case can have several specimens, a specimen several blocks, a block many sections. The slide holds the section; the file is an image of the slide. † |
| biopsy, excision, resection | A biopsy samples. A resection removes. "Excisional biopsy" removes the lesion, and CAP reports it with the breast resection protocol [1]. |
| section, smear | A smear or aspirate is loose cells. It has no tissue architecture to describe. † |
| lesion, tumour, neoplasm, cancer, carcinoma | From general to specific. A tumour can be benign. Carcinoma is epithelial, so sarcoma, lymphoma and melanoma are not carcinomas. † |
| in situ, invasive | Separate diagnoses. Never write "carcinoma" alone when the source says in situ. † |
| grade, stage | Grade is how abnormal the tumour looks. Stage is how far it has spread. † |
| atypia, dysplasia, malignancy | Atypia is an appearance and can be reactive. Dysplasia is a diagnosis. † |
| resection margin, tumour border | The margin is the cut edge of the specimen. The edge of the tumour is its border or invasive front. † |
| macrometastasis, micrometastasis, isolated tumour cells | By size, for breast sentinel nodes: 2 mm or more; over 0.2 mm and under 2 mm; 0.2 mm or less, or under 200 cells [2]. Handling of exactly 2 mm varies by source. |
| stain, antibody, marker, target | Ki-67 is the marker, MIB-1 an antibody clone to it, DAB the brown colour. † |
| intensity, percent positive | How strongly cells stain and how many stain are two results. Report both or say which. † |
| lymphocytes, tumour-infiltrating lymphocytes (TILs), an inflamed area | Cells, cells in a stated compartment, and a region. An outline round an inflamed area is not a cell count. |

## Say this instead

| Instead of | Write | Why |
| --- | --- | --- |
| 5 mitoses per 10 HPF (your own count) | 5 mitoses in 2.0 mm² (2.5 per mm²), hotspot | A high-power field has no fixed size. WHO's fifth edition reports per mm² [3], and an on-screen "×40" field changes with the monitor and viewer [4]. In a source, keep the HPF figure: it cannot be converted unless the field size is given [3]. |
| viewed at 40x | viewed at 0.25 µm per pixel | Pixel size is comparable across scanners. Add "about 40x" if it helps the reader. † |
| follicular variant (of a tumour) | follicular subtype | WHO now keeps "variant" for genetic change [5, 6]. Keep the old word inside a quoted name. |
| 30% TILs | stromal TILs 30% (share of the stroma they cover) | The score is an area of stroma, not a share of cells [7]. |
| PD-L1 positive | PD-L1 TPS 60%, clone 22C3 | Give score, value and clone. Do not invent the clone. |
| CPS 20% | CPS 20 | CPS is PD-L1-positive tumour cells, lymphocytes and macrophages per 100 viable tumour cells [8], not a percentage. |
| pT2 (read from a slide) | "pT2" only when quoting the report | Pathological stage combines clinical, surgical and pathology findings [9]. |
| pM0 | cM0, or leave it out | pM0 is not a valid category [9]. |
| removed prostates | radical prostatectomy specimens | Name the procedure if the source does. Plain version: "whole prostates removed at surgery". |
| the slide is positive | tumour is present on the slide; or: the tumour cells are HER2 positive | "Positive" needs a subject and a test. |
| normal tissue | no tumour seen; or: tissue from a donor without cancer | Tissue beside a tumour is "adjacent non-tumour tissue", not normal. † |
| CD8 cells: 412 | CD8+ cells: 412 per mm² of tumour ROI | Counts mean nothing without the area. |

Gene symbols are italic for the gene and upright for the protein: *ERBB2* amplification, HER2 staining. †

## How sure you are

Readers do not agree on what hedging phrases mean. Mean certainty that readers gave each phrase, in two small surveys:

| Phrase | Pathologists and clinicians, 0 to 100% [10] | Pathologists; clinicians, 1 to 10 [11] |
| --- | --- | --- |
| diagnostic of | 95 to 98 | not asked |
| consistent with | 71 to 84 | 8.8; 9.4 |
| compatible with | 48 to 70 | 7.8; 9.1 |
| favour | 60 to 68 | not given in the text |
| suggestive of | 45 to 63 | not given in the text |
| suspicious for | 45 to 54 | 5.2; 5.6 |
| cannot rule out | 28 to 44 | 5.2; 4.5 |

A third survey found the weakest agreement on "suspicious for" and "compatible with" [12]. In the second, both groups would start
treatment on "consistent with" and "compatible with", and about half the clinicians would on "suspicious for" [11].

So, in Patina (our rule, not a published standard):

- Put certainty in the note's `confidence` field (low, medium, high), and the reason in the text.
- Use one of three forms: **"Favour A over B, because ..."**, **"A or B; cannot tell them apart here, because ..."**, or a
  plain description with no diagnosis.
- Do not write "diagnostic of", "consistent with" or "compatible with" in your own voice. They read as a diagnosis.
- Do not write "cannot rule out X" alone. Say what would settle it: a deeper section, an immunostain, a higher-resolution look.
- Never strengthen or weaken a phrase when you summarise someone's report. Quote it.

## Examples

**Finding on a lymph node slide**
- Before: "Metastatic carcinoma consistent with micrometastasis."
- After: "Cluster of cohesive atypical epithelioid cells in the subcapsular sinus, 0.6 mm across. Favour metastasis over
  histiocytes, because the cells are cohesive with enlarged nuclei. A keratin stain would help."
- Why: description first, a size, a reason, and a way to settle it. The size class (micrometastasis) comes only after someone agrees it is tumour.

**Slide-level summary**
- Before: "Slide is negative for tumor."
- After: "No tumour seen. Viewed the whole section at 2 µm per pixel and 12 regions at 0.5 µm per pixel. Isolated tumour cells
  could be missed at this sampling."

**Biomarker**
- Before: "High CD8 infiltration, 18%."
- After: "CD8+ cells are 18% of all cells in the three tumour ROIs (4.1 mm²), 520 per mm². The threshold was set by hand and
  has not been reviewed."
- Why: "high" needs a stated cut-off.

**Dataset description, for general readers**
- Before: "1,000 normal and cancer lymph nodes."
- After: "1,000 sections of lymph nodes from 200 breast cancer patients. Some contain metastases."
- Why: a section is not a node, and a node without metastasis from a cancer patient is not a normal control.

**Quality note**
- Before: "Bad tissue."
- After: "About a third of the section is out of focus and there is a fold at the lower edge. The gland architecture can be read,
  the nuclear detail cannot."

## Words that mean something else elsewhere

| Word | In pathology | Elsewhere |
| --- | --- | --- |
| infiltrate | Fine: "lymphocytic infiltrate" | Obsolete on chest imaging. Say "opacity". |
| density | Cells per mm² | On CT, say "attenuation". |
| level | A deeper cut into the block | In a slide file, a pyramid level. On a scan, the window level. |
| margin | The cut edge of a specimen | On a scan, the outline of a lesion. |
| artefact | Folds, bubbles, blur, crush | In software, a build output. |
| case | A patient's specimen or accession | In Patina, the grouping of a patient's slides. |

**Patina's own words**

- Prose is British ("tumour", "colour", "artefact"). Class names stay as they are: the class is `Tumor`.
- "Finding" and "observation" are kinds of note. Do not use them loosely in the interface.
- Lining up two slides is "register".
- Published labels map to `catalog/lists/labels.toml`. A label there says whether a shape marks a region, a cell or a spot.
- Patina's PD-L1 scores are computed from thresholds inside ROIs, and its CPS counts every PD-L1+ cell there, whatever its type.
  Call them "Patina's estimate", not the clinical score.

## Reviewing text

Work down this list and stop at the first tier that fails. Quote the words, give the replacement, and say why in one clause.

1. **Could it mislead about a patient or a result?** A diagnosis nobody made; "absent" for "not seen"; in situ and invasive, grade and
   stage, or biopsy and resection swapped; certainty raised or lowered against the source.
2. **Can the number be used?** Unit, denominator, area, method, who set the threshold.
3. **Is it the current term?** Subtype, per mm², grade system named.
4. **Is it one word per idea,** the same as the rest of Patina?
5. **Can this reader follow it?**

Leave correct text alone. Do not swap a plain word for jargon, correct a quotation, or edit a signed report. If you are unsure
about a term, flag it as a question for a pathologist instead of changing it.

**Look it up, do not recall it:** tumour names in the WHO Classification of Tumours; report items in the CAP cancer protocol for that
organ; scoring rules in the assay's own guide; codes in SNOMED CT or the NCI Thesaurus. In a CAP synoptic report each required item is
its own "element: response" pair, not a sentence [13].

## Sources

1. [CAP cancer protocols, invasive breast carcinoma](https://www.cap.org/protocols-and-guidelines/cancer-protocols/current-cancer-protocols/), resection v4.11.0.0 and biopsy v1.3.0.0, Procedure element
2. Ehteshami Bejnordi 2017, [CAMELYON16](https://doi.org/10.1001/jama.2017.14585)
3. [Counting mitoses: SI(ze) matters!](https://pmc.ncbi.nlm.nih.gov/articles/PMC8376633/)
4. [(Re) Defining the High-Power Field for Digital Pathology](https://pmc.ncbi.nlm.nih.gov/articles/PMC7737490)
5. [Prostate pathology in the 2022 WHO classification](https://pmc.ncbi.nlm.nih.gov/articles/PMC10342214)
6. [What's new in thyroid pathology 2024](https://pmc.ncbi.nlm.nih.gov/articles/PMC10948252)
7. van Rijthoven 2026, [TIGER challenge](https://doi.org/10.1038/s41467-026-72956-x), citing the TILs Working Group
8. Jiang 2023, [definition of CPS in its methods](https://doi.org/10.1038/s41467-023-40890-x)
9. [AJCC staging rules, 8th edition slides](https://ww2.facs.org/media/2zvlrdmi/ajcc_staging_rules_8th_ed.pdf)
10. Bracamonte 2016, [48 staff and residents, one centre](https://pmc.ncbi.nlm.nih.gov/articles/PMC5497900). The range is the lowest and highest of four group means.
11. Jaber 2024, [7 pathologists and 29 clinicians, one centre](https://pmc.ncbi.nlm.nih.gov/articles/PMC10907152/)
12. [Survey at three US centres](https://www.pubmed.gov/34669920/), 133 respondents (abstract only)
13. [CAP, definition of synoptic reporting](https://documents.cap.org/documents/synoptic_reporting_definition_examples_v4.0.pdf)
