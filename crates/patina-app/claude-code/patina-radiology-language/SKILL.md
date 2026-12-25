---
name: patina-radiology-language
description: Wording rules for radiology text about CT, MR, PET, X-ray and ultrasound images, lesions, measurements and reports. Use when writing or reviewing Patina findings, scan or dataset descriptions, viewer docs, figure legends or interface text that describes scans.
---

# Radiology language

> **Not checked by a specialist.** An agent wrote this guide from published sources on 2026-12-25. No radiologist has
> reviewed it, and it hasn't been tested on agents. If a radiologist says otherwise, they are right and this guide is wrong.

For agents that write or review text about scans. You already know the vocabulary. This page covers the places
where correct-sounding words say the wrong thing. For slides, use [the pathology guide](../patina-pathology-language/SKILL.md).

Numbers in brackets point to [Sources](#sources). A dagger (†) marks common usage that was not checked against
a source, so a radiologist's word overrides it.

**Contents:** [Rules](#six-rules) · [The right word for the modality](#the-right-word-for-the-modality) ·
[Words to keep apart](#words-to-keep-apart) · [Say this instead](#say-this-instead) · [Scores](#scores-and-response-terms) ·
[How sure](#how-sure-you-are) · [Examples](#examples) · [Words with two meanings](#words-that-mean-something-else-elsewhere) ·
[Reviewing](#reviewing-text) · [Sources](#sources)

## Six rules

1. **Findings are what you see; the impression is what it means.** Keep interpretation out of the findings, and do not just repeat
   the findings in the impression [1]. An agent's finding is a proposal, never a diagnosis.
2. **Never supply a fact you were not given.** Contrast, phase, sequence, indication, prior scans and dose come from the header or the
   person. No prior means no "new", "stable", "enlarged" or "progressed".
3. **"Not seen" is not "absent".** Say what limits the view: slice thickness, no contrast, part of the organ outside the scan.
4. **Say where, exactly.** Side, organ, lobe or segment, then series and slice. Check the side twice: in a test on reports, GPT-4 found
   78% of planted left-right errors and the best radiologist found all of them [2].
5. **Every measurement has a unit, an axis and a plane.** Use whole millimetres for a lesion measured by hand [3], and the same unit on both
   sides of a comparison.
6. **Match the reader.** A note to a radiologist uses the precise term. Interface text and docs use a plain word when it is equally exact.

## The right word for the modality

| Modality | Brightness is | Describe a lesion as | Avoid |
| --- | --- | --- | --- |
| CT | attenuation, in Hounsfield units (HU) | hypo-, iso- or hyperattenuating to a named tissue | "density" for attenuation [4]; "signal"; "intensity" |
| MR | signal intensity, on a named sequence | T2 hyperintense, T1 isointense † | "attenuation"; "density"; HU |
| X-ray | opacity or lucency | an opacity | "ground-glass", which is for CT only [5]; "shadowing" [6] |
| Ultrasound | echogenicity | hypoechoic, anechoic † | "density" |
| PET | uptake, as SUV with the tracer named | FDG-avid; SUVmax 8.2 † | "bright"; "enhancement" |

**Enhancement** means a change after contrast. You need images before and after, or a known phase, to claim it. † A bright lesion on one
contrast CT is "hyperattenuating on the portal venous phase".

## Words to keep apart

| Do not swap | Difference |
| --- | --- |
| study, series, slice | A study is one set of series made in a common context; a series has one modality and holds the images [7]. In Patina, a "scan" is one series, so "1,315 scans" is not 1,315 examinations. |
| nodule, mass (lung) | Up to 30 mm is a nodule, over 30 mm a mass. A micronodule is under 6 mm [5]. |
| opacity, consolidation, ground-glass (CT) | Opacity is the general word and names no cause. Consolidation hides the underlying vessels on unenhanced CT; ground-glass does not hide them completely [5]. |
| nodule, lesion, tumour, cancer | Imaging shows a nodule or lesion. "Cancer" needs pathology or a stated source. † |
| lymph node enlargement, metastasis | Size is a measurement, metastasis an interpretation. Prefer "lymph node enlargement" to "lymphadenopathy" in chest imaging [5]. |
| calcification, enhancement, contrast material | All are bright on CT. Say which, and how you know. † |
| slice thickness, slice spacing | Thickness is how much tissue a slice covers; spacing is the distance between slices. † |
| outline, segmentation, measurement | An outline marks where. It does not prove what the structure is, or that its size was measured by criteria. |

## Say this instead

| Instead of | Write | Why |
| --- | --- | --- |
| infiltrate (chest) | opacity, consolidation or ground-glass opacity | Obsolete and not recommended [5]. In a survey of 151 physicians, 36% found it helpful for patient care [8]. |
| bronchiectasis (one scan, not known to be chronic) | bronchial dilatation | The word implies it is permanent [5]. |
| subpleural nodule (touching the pleura) | pleura-based nodule | "Subpleural" is for near but not touching [5]. |
| honeycombing (any small cysts) | clustered cystic airspaces, unless there are other signs of fibrosis | It implies substantial fibrosis [5]. |
| multiple nodules | four nodules; or: numerous (more than 20) | Give a count when you can [3]. |
| grossly normal; no obvious; no definite | normal; or: no nodule seen | They suggest a careless look [3]. |
| 7.6 mm | 8 mm | Finer than the measurement can support [3]. |
| from 8 mm to 1.2 cm | from 8 mm to 12 mm | One unit [3]. |
| clinical correlation recommended | the question and the test: "Correlate with recent biopsy" | Say what to check, or leave it out. † |
| a T2 MRI | axial T2-weighted MR series, 3T | Name plane, sequence and field strength when known. † |
| CAT scan, PET-CT | CT, PET/CT | RSNA style [9]. |

## Scores and response terms

**Use a score only inside the group it was made for, and give the version.** Never work one out from an outline.

- **Lung-RADS** is for lung cancer screening CT [10]. **Fleischner 2017** is for nodules found by chance; it does not cover screening, people
  aged 35 or under, known cancer, or immunosuppression [11].
- **LI-RADS** is for adults with cirrhosis, chronic hepatitis B, or current or past liver cancer [12].
- **BI-RADS** changed its words in v2025. "Non-circumscribed" replaces "not circumscribed", "lobulated" replaces "lobular", and MRI "focus" is gone [13].
  Use the version the source used.

**RECIST 1.1 words are defined** [14]. Do not use them loosely:

- **Measurable:** at least 10 mm in longest diameter on CT (slices 5 mm or thinner), or at least 15 mm in **short axis** for a lymph node.
- **Progressive disease:** the sum of diameters is at least 20% and at least 5 mm above its smallest value, or there is a new lesion.
- **Partial response:** the sum is at least 30% below baseline. **Stable disease** is neither.
- For one lesion on two scans, write "increased from 12 mm to 15 mm", not "progressed" [3].

## How sure you are

Radiologists do not use these phrases alike. Asked which phrase fits each level, 142 radiologists gave these as the most common choice, with
low agreement (Krippendorff's α 0.217) [15]:

| Certainty | Most-chosen phrase | Chosen by |
| --- | --- | --- |
| 100% | consistent with | 45% |
| very high | highly suggestive of | 47% |
| high | most likely | 31% |
| intermediate | may represent | 51% |
| low | unlikely | 47% |
| very low | very unlikely | 40% |

So, in Patina (our rule, not a published standard):

- Put certainty in the note's `confidence` field where there is one, and the reason in the text.
- For your own reading use only **"most likely"**, **"may represent"** and **"unlikely"**, each with the feature that supports it.
- Do not write "consistent with" in your own voice: many radiologists use it for certainty.
- Do not write "cannot exclude X" alone. Name the short list and what would settle it.
- Keep a differential short and ranked, with the evidence for and against each [6].
- Never strengthen or weaken a phrase when you summarise a report. Quote it.

## Examples

**Finding on a chest CT**
- Before: "Suspicious 1.23 cm density in the lung consistent with cancer."
- After: "Solid nodule, right upper lobe, 12 mm in longest axial diameter, with a spiculated margin (series 4, slice 87). Most likely a primary lung
  cancer, because of the spiculation and size. No prior scan to compare. Tissue would be needed to confirm."

**Liver CT, one phase**
- Before: "Enhancing liver lesion, LI-RADS 5."
- After: "Lesion in segment 7, 24 mm, hyperattenuating to liver on the arterial phase. No other phase is available, so washout can't be assessed. Whether
  the patient is in a LI-RADS group is not stated, so no category is given."

**Comparison**
- Before: "Stable disease."
- After: "The left lower lobe nodule measures 9 mm, unchanged from 9 mm on 3 March. Other lesions were not measured."

**Dataset description, for general readers**
- Before: "1,315 PET and CT scans from 83 patients."
- After: "1,315 PET and CT series from 83 patients (each examination has several series)."

**An outline**
- Before: "The AI found the tumour."
- After: "A model outlined this region as tumour. Nobody has checked it."

## Words that mean something else elsewhere

| Word | In radiology | Elsewhere |
| --- | --- | --- |
| window, level | The range and centre of the greys shown | In Patina, "window" is also the app's window. Write "window width and level". In a slide file, a level is a pyramid level. |
| opacity | A whiter area on the image | How see-through a layer is |
| margin | The outline of a lesion | In pathology, the cut edge of a specimen |
| density | Bone and breast density | In pathology, cells per mm² |
| infiltrate | Obsolete on chest imaging | Fine in pathology: "lymphocytic infiltrate" |
| positive | Say positive for what | In pathology, usually a stain |
| resolution | Pixel size and slice thickness | On a slide, µm per pixel |

**Patina's own words**

- The size of an outline on a scan is its **longest diameter** on that slice; a box shows width × height instead. For a lymph node neither is the short axis, so do not compare it with the 15 mm limit.
- A finding links outlines that a person says are the same thing. It does not mean the scan and the slide are registered.
- Published outlines belong to their publisher. Say who made them and how, and keep their names.
- Prose is British ("tumour", "grey"). Write "MRI". "MR" stays only where DICOM's modality code is meant, such as `modality:mr`.

## Reviewing text

Work down this list and stop at the first tier that fails. Quote the words, give the replacement, and say why in one clause.

1. **Could it mislead about a patient or a result?** Wrong side or organ; a diagnosis nobody made; change claimed without a prior; "absent" for "not
   seen"; findings and impression that disagree; certainty raised or lowered against the source.
2. **Can the number be used?** Unit, axis, plane, series and slice, scans or examinations.
3. **Is the word right for the modality?** Attenuation, signal, uptake, echogenicity.
4. **Is the score allowed here?** Right group, version given, RECIST words used as defined.
5. **Is it one word per idea, and can this reader follow it?**

Leave correct text alone. Do not swap a plain word for jargon, correct a quotation, or edit a signed report. If you are unsure about a term,
flag it as a question for a radiologist instead of changing it.

**Look it up, do not recall it:** chest terms in the [Fleischner glossary](https://pmc.ncbi.nlm.nih.gov/articles/pmid/38411514); breast, liver, prostate and
screening terms in the current ACR RADS document; other terms in RadLex.

## Sources

1. Hartung 2020, [How to Create a Great Radiology Report](https://pubs.rsna.org/doi/abs/10.1148/rg.2020200020) (abstract only)
2. Gertz 2024, [GPT-4 for detecting report errors](https://doi.org/10.1148/radiol.232714)
3. Cheng, [Elements of Radiological Style](https://pcheng.org/reference/style), one radiologist's teaching guide
4. Sachs 2022, [Use "attenuation" not "density" in the context of CT](https://doi.org/10.1016/j.clinimag.2022.08.020) (title only)
5. Bankier 2024, [Fleischner Society glossary for thoracic imaging](https://pmc.ncbi.nlm.nih.gov/articles/pmid/38411514)
6. European Society of Radiology 2011, [Good practice for radiological reporting](https://pmc.ncbi.nlm.nih.gov/articles/PMC3259387)
7. [FHIR ImagingStudy](https://hl7.org/fhir/imagingstudy.html), which follows DICOM
8. Patterson 2005, [Is "infiltrate" a useful term?](https://pubs.rsna.org/doi/abs/10.1148/radiol.2351020759)
9. [RSNA style guide](https://www.rsna.org/style-guide/medical-terms-and-acronyms)
10. [ATS statement on lung cancer screening](https://pmc.ncbi.nlm.nih.gov/articles/PMC11936151)
11. [Fleischner 2017 summary, Radiopaedia](https://radiopaedia.org/articles/13541) (secondary source)
12. [ACR LI-RADS manual, chapter 2](https://edge.sitecorecloud.io/americancoldf5f-acrorgf92a-productioncb02-3650/media/ACR/Files/RADS/LI-RADS/Chapter-2--Populations.pdf)
13. [ACR, What's new in BI-RADS v2025](https://edge.sitecorecloud.io/americancoldf5f-acrorgf92a-productioncb02-3650/media/ACR/Files/RADS/BI-RADS/BIRADS-v2025-Whats-New.pdf)
14. [RECIST 1.1](https://dctd.cancer.gov/research/ctep-trials/for-sites/recist-guidelines-v11.pdf)
15. Shinagare 2019, [phrases used to convey certainty](https://pubmed.ncbi.nlm.nih.gov/30584042) (abstract only)
