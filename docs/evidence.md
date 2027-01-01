# How well each method works

<!-- Made by evidence/build.py from the records in evidence/. Change those, not this page. -->

For every method in Patina: where it comes from, what its authors made it for, where it was tested and how it did. Use it to see what is known before you choose a method. **It is for research. It doesn't say which method to use for a patient, and good results on one cancer promise nothing for another.**

Unless a row says otherwise, Patina's own developers ran the tests, mostly an AI agent. No pathologist or radiologist has checked this page. The results that authors report for their own methods are not here yet.

These words say how strong the evidence is, not how good the method is:

| Word | Meaning |
| --- | --- |
| **Not tested** | We have not run it there with a known answer |
| **Matches original** | Patina finds the same as the original program there. Nobody has checked whether that is right |
| **Tried** | A few images, or faults, writing or changes we made ourselves |
| **Tested, seen before** | The answer comes from people or a laboratory test, but the method learned from these images, we chose settings on them, or we can't rule that out |
| **Tested, fresh** | The answer comes from people or a laboratory test, on images that neither the method nor our settings had seen |

"Arithmetic only" means that a method only works out numbers from what it is given, so there is nothing else to test.

**F1** joins two shares in one number: how much of what is there was found, and how much of what was found is right. 1 is perfect. **Dice** does the same for areas.

## All methods

"Same as the original" and "right" are two questions. A faithful copy of a method can still do badly on your slides. And a faithful copy can score differently from the original, because Patina may start with other settings.

| Method | What it does | Same as the original? | Best evidence that it is right |
| --- | --- | --- | --- |
| [Cellpose-SAM](#cellpose-sam) | Whole cells or nuclei, any stain | Cellpose 4.2 in Python: the same 100 and 103 cells, F1 1.000; Cellpose 4.3 in Python: the same nuclei on every set (F1 0.999 or more) | **Tested, fresh:** F1 0.91 (original 0.93). Melanoma |
| [KongNet](#kongnet) | Nuclei and their types on H&E | PyTorch and TIAToolbox 2: the same 239 nuclei, with the same types; TIAToolbox 2.2: not always the same nuclei (F1 0.783 to 0.993), because the network's answer depends on how an image is cut into pieces, in the original too | **Tested, fresh:** F1 0.87 (original 0.87). Melanoma |
| [Nuclei by threshold](#nuclei-by-threshold) | Nuclei on H&E, immunostains and fluorescence | No original | **Tested, fresh:** F1 0.27. Melanoma |
| [StarDist for H&E](#stardist-for-he) | Nuclei on H&E | StarDist in Python: every nucleus matches (F1 1.000); StarDist 0.9.2 in Python: nearly the same nuclei: F1 0.940 to 0.981, or 0.988 to 0.997 away from the edge of an image, where Patina left some out. That is fixed since, and this has not been measured again on all of them | **Tested, fresh:** F1 0.83 (original 0.78). Breast cancer |
| [Slide alignment](#slide-alignment) | Lining up two slides | **Never compared** | **Tried:** 1.3 µm median error. Several organs or cancers, not scored one by one |
| [Metastasis in lymph nodes](#metastasis-in-lymph-nodes) | Scoring patches of a lymph node section | It is the original | **Tried:** 7 of 11 tumour patches. Breast cancer |
| [Writing on slides](#writing-on-slides) | Finding possible patient details written on the glass | No original | **Tried:** 129 of 143 flagged. Several organs or cancers, not scored one by one |
| [Outcome from slides](#outcome-from-slides) | Predicting one outcome for a patient | PyTorch: the model and its training give the same numbers | **Tested, fresh:** AUROC 0.95, specificity 19%. Colorectal cancer |
| [Slide quality, H&E](#slide-quality-he) | Blur, folds, pen and tissue against glass | No original | **Tested, fresh:** 53% of blur, 16% of folds. Several organs or cancers, not scored one by one |
| [Tissue classes with DINOv2](#tissue-classes-with-dinov2) | Tumour, stroma, immune cells and necrosis on H&E | No original | **Tested, fresh:** Tumour Dice 0.78. Breast cancer |
| [Slide quality, multiplex](#slide-quality-multiplex) | Areas to leave out, marker by marker | No original | **Tried:** 31 of 40 areas of lost tissue, 3 of 40 folds. Several organs or cancers, not scored one by one |
| [StarDist for fluorescence](#stardist-for-fluorescence) | Nuclei on fluorescence | StarDist in Python: every nucleus matches (F1 1.000) | Not tested |
| [Anatomy on CT](#anatomy-on-ct) | Outlining 117 structures | nnU-Net: at most 0.004% of voxels differ | **Tested, fresh:** Dice 0.903. All ages together |
| [Features of an outline on CT](#features-of-an-outline-on-ct) | Size, shape and texture of an outline | IBSI's reference values: 360 values match | Arithmetic only |
| [Finding a lesion on the next CT](#finding-a-lesion-on-the-next-ct) | Where a lesion is on another CT of the patient | No original | **Tried:** 49 of 49 on the slice. All ages together |
| [Distances between cells](#distances-between-cells) | Nearest cells, bands and curves against chance | SciPy, squidpy, shapely and spatstat: distances within 0.001 µm; Ripley's K within 0.1% | Arithmetic only |
| [Slide embeddings](#slide-embeddings) | Describing tiles in numbers, for other models | PyTorch: numbers within 0.00005 | Arithmetic only |
| [Neighbourhoods of cells](#neighbourhoods-of-cells) | Grouping cells by what lies around them | scikit-learn and SciPy: the same groups, shares within 0.1 percentage points on the made-up cells | Arithmetic only |

## By cancer or tissue

### Nuclei and cells on H&E

The score is F1, and "original" is the authors' own program on the same images. [The benchmark in one page](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/README.md) says what these numbers can and can't tell you. Compare two methods only on a row where both say "Tested, fresh".

|  | [Cellpose-SAM](#cellpose-sam) | [KongNet](#kongnet) | [Nuclei by threshold](#nuclei-by-threshold) | [StarDist for H&E](#stardist-for-he) |
| --- | --- | --- | --- | --- |
| Breast cancer | **Tested, seen before:** F1 0.80 (original 0.79)<br>**Tested, seen before:** F1 0.84 (original 0.83) | **Tested, seen before:** F1 0.76 (original 0.76)<br>**Tested, seen before:** F1 0.81 (original 0.81) | **Tested, fresh:** F1 0.38<br>**Tested, fresh:** F1 0.51 | **Tested, fresh:** F1 0.83 (original 0.78)<br>**Tested, fresh:** F1 0.83 (original 0.72) |
| Colorectal cancer | **Tested, seen before:** F1 0.80 (original 0.80), colon<br>**Tested, seen before:** F1 0.84 (original 0.82), rectum | **Tested, seen before:** F1 0.73 (original 0.73), colon<br>**Tested, seen before:** F1 0.75 (original 0.75), rectum | **Tested, fresh:** F1 0.25, colon<br>**Tested, fresh:** F1 0.33, rectum | **Tested, fresh:** F1 0.75 (original 0.59), colon<br>**Tested, fresh:** F1 0.79 (original 0.63), rectum |
| Lung cancer | **Tested, seen before:** F1 0.82 (original 0.81), adenocarcinoma<br>**Tested, seen before:** F1 0.85 (original 0.85), squamous cell | **Tested, seen before:** F1 0.77 (original 0.77), adenocarcinoma<br>**Tested, seen before:** F1 0.80 (original 0.80), squamous cell | **Tested, fresh:** F1 0.46, adenocarcinoma<br>**Tested, fresh:** F1 0.43, squamous cell | **Tested, fresh:** F1 0.79 (original 0.69), adenocarcinoma<br>**Tested, fresh:** F1 0.82 (original 0.72), squamous cell |
| Prostate cancer | **Tested, seen before:** F1 0.82 (original 0.82)<br>**Tested, seen before:** F1 0.86 (original 0.84) | **Tested, seen before:** F1 0.81 (original 0.81)<br>**Tested, seen before:** F1 0.84 (original 0.84) | **Tested, fresh:** F1 0.43<br>**Tested, fresh:** F1 0.49 | **Tested, fresh:** F1 0.81 (original 0.79)<br>**Tested, fresh:** F1 0.85 (original 0.74) |
| Melanoma | **Tested, fresh:** F1 0.91 (original 0.93)<br>**Tested, seen before:** F1 0.83 (original 0.83), eye<br>**Tested, seen before:** F1 0.84 (original 0.84), skin | **Tested, fresh:** F1 0.87 (original 0.87)<br>**Tested, fresh:** 79% found, 69% right type<br>**Tested, seen before:** F1 0.76 (original 0.76), eye<br>**Tested, seen before:** F1 0.79 (original 0.80), skin | **Tested, fresh:** F1 0.27<br>**Tested, fresh:** F1 0.49, eye<br>**Tested, fresh:** F1 0.48, skin | **Tested, fresh:** F1 0.79 (original 0.69), eye<br>**Tested, fresh:** F1 0.80 (original 0.69), skin<br>**Tested, seen before:** F1 0.91 (original 0.88) |
| Kidney cancer | **Tested, seen before:** F1 0.87 (original 0.87), clear cell<br>**Tested, seen before:** F1 0.83 (original 0.83), chromophobe<br>**Tried:** F1 0.86 (original 0.87), papillary | **Tested, seen before:** F1 0.80 (original 0.79), clear cell<br>**Tested, seen before:** F1 0.85 (original 0.84), chromophobe<br>**Tried:** F1 0.84 (original 0.84), papillary | **Tested, fresh:** F1 0.59, clear cell<br>**Tested, fresh:** F1 0.68, chromophobe<br>**Tried:** F1 0.42, papillary | **Tested, fresh:** F1 0.83 (original 0.82), clear cell<br>**Tested, fresh:** F1 0.85 (original 0.85), chromophobe<br>**Tried:** F1 0.85 (original 0.84), papillary |
| Bladder cancer | **Tested, seen before:** F1 0.81 (original 0.80)<br>**Tested, seen before:** F1 0.85 (original 0.84) | **Tested, seen before:** F1 0.78 (original 0.77)<br>**Tested, seen before:** F1 0.83 (original 0.83) | **Tested, fresh:** F1 0.43<br>**Tested, fresh:** F1 0.59 | **Tested, fresh:** F1 0.76 (original 0.77)<br>**Tested, fresh:** F1 0.83 (original 0.72) |
| Endometrial cancer | **Tested, seen before:** F1 0.78 (original 0.78), endometrioid<br>**Tested, seen before:** F1 0.85 (original 0.84), endometrioid<br>**Tested, seen before:** F1 0.85 (original 0.85), serous<br>**Tried:** F1 0.77 (original 0.77), serous | **Tested, seen before:** F1 0.75 (original 0.74), endometrioid<br>**Tested, seen before:** F1 0.81 (original 0.81), endometrioid<br>**Tested, seen before:** F1 0.80 (original 0.80), serous<br>**Tried:** F1 0.75 (original 0.73), serous | **Tested, fresh:** F1 0.31, endometrioid<br>**Tested, fresh:** F1 0.42, endometrioid<br>**Tested, fresh:** F1 0.36, serous<br>**Tried:** F1 0.42, serous | **Tested, fresh:** F1 0.76 (original 0.71), endometrioid<br>**Tested, fresh:** F1 0.83 (original 0.70), endometrioid<br>**Tested, fresh:** F1 0.83 (original 0.70), serous<br>**Tried:** F1 0.74 (original 0.70), serous |
| Cervical cancer | **Tested, seen before:** F1 0.87 (original 0.86) | **Tested, seen before:** F1 0.81 (original 0.81) | **Tested, fresh:** F1 0.43 | **Tested, fresh:** F1 0.85 (original 0.74) |
| Stomach cancer | **Tested, seen before:** F1 0.82 (original 0.82)<br>**Tested, seen before:** F1 0.83 (original 0.83) | **Tested, seen before:** F1 0.80 (original 0.79)<br>**Tested, seen before:** F1 0.79 (original 0.79) | **Tested, fresh:** F1 0.59<br>**Tested, fresh:** F1 0.51 | **Tested, fresh:** F1 0.79 (original 0.78)<br>**Tested, fresh:** F1 0.83 (original 0.72) |
| Pancreatic cancer | **Tested, seen before:** F1 0.85 (original 0.84) | **Tested, seen before:** F1 0.81 (original 0.81) | **Tested, fresh:** F1 0.56 | **Tested, fresh:** F1 0.84 (original 0.76) |
| Head and neck cancer | **Tested, seen before:** F1 0.80 (original 0.80) | **Tested, seen before:** F1 0.76 (original 0.75) | **Tested, fresh:** F1 0.44 | **Tested, fresh:** F1 0.77 (original 0.73) |
| Brain tumours | **Tested, seen before:** F1 0.89 (original 0.87) | **Tested, seen before:** F1 0.79 (original 0.79) | **Tested, fresh:** F1 0.61 | **Tested, fresh:** F1 0.84 (original 0.75) |
| Several organs or cancers, not scored one by one | **Tested, seen before:** F1 0.82 (original 0.83) | **Tested, seen before:** F1 0.83 (original 0.83)<br>**Tested, seen before:** 78% found, 87% right type | **Tested, fresh:** F1 0.41 | **Tested, fresh:** F1 0.78 (original 0.73) |
| Organs, mostly without cancer | **Tested, seen before:** F1 0.84 (original 0.85) | **Tested, fresh:** F1 0.60 (original 0.60) | **Tested, fresh:** F1 0.00 | **Tested, fresh:** F1 0.64 (original 0.57) |

**None of these methods has a test of its own on:** ovarian cancer, liver and bile duct cancer, thyroid cancer, lymphoma.

### Tissue, quality and other results on H&E slides

|  | Tested | Not tested |
| --- | --- | --- |
| Breast cancer | [Metastasis in lymph nodes](#metastasis-in-lymph-nodes). **Tried:** 7 of 11 tumour patches<br>[Tissue classes with DINOv2](#tissue-classes-with-dinov2). **Tested, fresh:** Tumour Dice 0.78 | [Slide alignment](#slide-alignment), [Writing on slides](#writing-on-slides), [Outcome from slides](#outcome-from-slides), [Slide quality, H&E](#slide-quality-he) |
| Colorectal cancer | [Outcome from slides](#outcome-from-slides). **Tested, fresh:** AUROC 0.95, specificity 19% | [Slide alignment](#slide-alignment), [Metastasis in lymph nodes](#metastasis-in-lymph-nodes), [Writing on slides](#writing-on-slides), [Slide quality, H&E](#slide-quality-he), [Tissue classes with DINOv2](#tissue-classes-with-dinov2) |
| Several organs or cancers, not scored one by one | [Slide alignment](#slide-alignment). **Tried:** 1.3 µm median error<br>**Tried:** 40 of 40 mismatches refused<br>[Writing on slides](#writing-on-slides). **Tried:** 129 of 143 flagged<br>[Slide quality, H&E](#slide-quality-he). **Tested, fresh:** 53% of blur, 16% of folds<br>**Tried:** 63 of 64 drawn blurs | [Metastasis in lymph nodes](#metastasis-in-lymph-nodes), [Outcome from slides](#outcome-from-slides), [Tissue classes with DINOv2](#tissue-classes-with-dinov2) |

**None of these methods has a test of its own on:** lung cancer, prostate cancer, melanoma, kidney cancer, bladder cancer, ovarian cancer, endometrial cancer, cervical cancer, stomach cancer, pancreatic cancer, liver and bile duct cancer, head and neck cancer, thyroid cancer, brain tumours, lymphoma, organs, mostly without cancer.

### Fluorescence and multiplex slides

|  | Tested | Not tested |
| --- | --- | --- |
| Colorectal cancer | [Writing on slides](#writing-on-slides). **Tried:** 12 of 12 black, 0 of 12 red | [Cellpose-SAM](#cellpose-sam), [Nuclei by threshold](#nuclei-by-threshold), [Slide alignment](#slide-alignment), [Slide quality, multiplex](#slide-quality-multiplex), [StarDist for fluorescence](#stardist-for-fluorescence) |
| Several organs or cancers, not scored one by one | [Slide quality, multiplex](#slide-quality-multiplex). **Tried:** 31 of 40 areas of lost tissue, 3 of 40 folds | [Cellpose-SAM](#cellpose-sam), [Nuclei by threshold](#nuclei-by-threshold), [Slide alignment](#slide-alignment), [Writing on slides](#writing-on-slides), [StarDist for fluorescence](#stardist-for-fluorescence) |

**None of these methods has a test of its own on:** breast cancer, lung cancer, prostate cancer, melanoma, kidney cancer, bladder cancer, ovarian cancer, endometrial cancer, cervical cancer, stomach cancer, pancreatic cancer, liver and bile duct cancer, head and neck cancer, thyroid cancer, brain tumours, lymphoma, organs, mostly without cancer.

### CT

|  | [Anatomy on CT](#anatomy-on-ct) | [Features of an outline on CT](#features-of-an-outline-on-ct) | [Finding a lesion on the next CT](#finding-a-lesion-on-the-next-ct) |
| --- | --- | --- | --- |
| Adults | **Tested, fresh:** Dice 0.93 | Not tested | Not tested |
| Under 18 | **Tested, fresh:** Dice 0.82 | Not tested | Not tested |
| All ages together | **Tested, fresh:** Dice 0.903 | Not tested | **Tried:** 49 of 49 on the slice |

## Each method

### Cellpose-SAM

- **Where it comes from:** Rewritten in Patina from [Pachitariu, Rariden, Stringer. Cellpose-SAM: superhuman generalization for cellular segmentation. bioRxiv 2025](https://huggingface.co/mouseland/cellpose-sam).
- **Made for:** Cells and nuclei in any microscopy image, whatever the channel order or object size. The authors name no cancer or tissue ([source](https://github.com/MouseLand/cellpose)).
- **Learned from:** Cellpose-SAM training set (Cellpose, TissueNet, LIVECell and other public datasets); image encoder from Segment Anything ViT-L (Apache-2.0).
- **Licence:** BSD-3-Clause.
- **Against Cellpose 4.2 in Python:** The same 100 and 103 cells, F1 1.000 ([2026-12](analysis.md#does-it-match-stardist-in-python)). On: one image from the Cellpose gallery, read in two ways.
- **Against Cellpose 4.3 in Python:** The same nuclei on every set (F1 0.999 or more) ([2026-12](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md#does-patina-give-what-the-original-gives)). On: 3,175 images: nuclei people marked in seven sets, and fields from 29 TCGA studies.
- **How to use it:** [manual](analysis.md#models).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| [PUMA, 100 images](https://zenodo.org/records/15050523) | [F1 0.91, original program 0.93. 86% of the marked nuclei found, 97% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [NuCLS, 356 images of 122 patients](https://sites.google.com/view/nucls/single-rater) | [F1 0.80, original program 0.79. 85% of the marked nuclei found, 76% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, clear cell kidney cancer, 50 images of 19 patients](https://zenodo.org/records/8417503) | [F1 0.87, original program 0.87](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, chromophobe kidney cancer, 95 images of 41 patients](https://zenodo.org/records/8417503) | [F1 0.83, original program 0.83](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, papillary kidney cancer, 30 images of 12 patients](https://zenodo.org/records/8417503) | [F1 0.86, original program 0.87](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tried.** Fewer than the 15 patients we ask for. The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, endometrioid endometrial cancer, 89 images of 39 patients](https://zenodo.org/records/8417503) | [F1 0.78, original program 0.78](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, serous endometrial cancer, 32 images of 13 patients](https://zenodo.org/records/8417503) | [F1 0.77, original program 0.77](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tried.** Fewer than the 15 patients we ask for. The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 60 images of 26 patients](https://zenodo.org/records/8417503) | [F1 0.82, original program 0.82](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 64 images of 25 patients](https://zenodo.org/records/8417503) | [F1 0.81, original program 0.80](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 44 images of 20 patients](https://zenodo.org/records/8417503) | [F1 0.80, original program 0.80](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 40 images of 15 patients](https://zenodo.org/records/8417503) | [F1 0.82, original program 0.82](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, bladder urothelial carcinoma, 93 images of 73 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.85, original program 0.84. 77% of the marked nuclei found, 94% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, glioblastoma, 92 images of 75 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.89, original program 0.87. 84% of the marked nuclei found, 94% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, breast carcinoma, 98 images of 94 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.84, original program 0.83. 75% of the marked nuclei found, 97% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, cervix squamous cell carcinoma, 82 images of 70 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.87, original program 0.86. 81% of the marked nuclei found, 94% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, colon adenocarcinoma, 94 images of 83 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.80, original program 0.80. 71% of the marked nuclei found, 91% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, endometrium endometrioid carcinoma, 73 images of 65 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.85, original program 0.84. 79% of the marked nuclei found, 93% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, endometrium serous carcinoma, 25 images of 20 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.85, original program 0.85. 80% of the marked nuclei found, 91% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, melanoma of the eye, 89 images of 50 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.83, original program 0.83. 78% of the marked nuclei found, 90% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, lung adenocarcinoma, 93 images of 78 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.82, original program 0.81. 73% of the marked nuclei found, 94% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, lung squamous cell carcinoma, 100 images of 89 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.85, original program 0.85. 78% of the marked nuclei found, 93% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, pancreas adenocarcinoma, 92 images of 66 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.85, original program 0.84. 76% of the marked nuclei found, 96% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, prostate adenocarcinoma, 88 images of 76 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.86, original program 0.84. 78% of the marked nuclei found, 96% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, rectum adenocarcinoma, 90 images of 71 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.84, original program 0.82. 76% of the marked nuclei found, 92% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, melanoma of the skin, 97 images of 82 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.84, original program 0.84. 76% of the marked nuclei found, 95% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, stomach adenocarcinoma, 99 images of 86 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.83, original program 0.83. 75% of the marked nuclei found, 94% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Patients known to be in its other training sets are left out. Here people marked or checked the answer. | 2026-12 |
| [PanNuke fold 3, 380 images of 19 tissues](https://arxiv.org/abs/2003.10778) | [F1 0.82, original program 0.83. 78% of the marked nuclei found, 87% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** Confirmed overlap: the model learned from 6,053 of the 7,898 images of PanNuke, chosen at random. Here people marked or checked the answer. | 2026-12 |
| [NuInsSeg, 115 images from 23 human organs](https://zenodo.org/records/10518968) | [F1 0.84, original program 0.85. 76% of the marked nuclei found, 93% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from NuInsSeg. Here people marked or checked the answer. | 2026-12 |

### KongNet

- **Where it comes from:** Rewritten in Patina from [Lv et al. KongNet: a multi-headed deep learning model for detection and classification of nuclei in histopathology images. Medical Image Analysis 2026](https://huggingface.co/TIACentre/KongNet_pretrained_weights).
- **Made for:** Five types of nuclei on H&E at 0.25 µm per pixel, in the 19 tissues of PanNuke ([source](https://huggingface.co/TIACentre/KongNet_pretrained_weights)).
- **Learned from:** PanNuke: about 190,000 nuclei in 7,900 tiles of H&E from 19 tissues, mostly TCGA.
- **Licence:** CC-BY-NC-SA-4.0.
- **Against PyTorch and TIAToolbox 2:** The same 239 nuclei, with the same types ([2026-12](analysis.md#does-kongnet-match-the-original)). On: eight tiles.
- **Against TIAToolbox 2.2:** Not always the same nuclei (F1 0.783 to 0.993), because the network's answer depends on how an image is cut into pieces, in the original too ([2026-12](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md#does-patina-give-what-the-original-gives)). On: 3,175 images: nuclei people marked in seven sets, and fields from 29 TCGA studies.
- **Watch out for:** [Many nuclei are missed where they don't fit the five types; the network has a map of all nuclei that Patina doesn't use](analysis.md#how-the-methods-compare-on-he).
- **Watch out for:** [Whole tumour glands called Connective in a bile duct tumour; the authors' own network does the same](analysis.md#the-types-kongnet-gives).
- **Watch out for:** [Dead cells are mostly missed](analysis.md#the-types-kongnet-gives).
- **Watch out for:** [Normal epidermis is called Neoplastic more often than Epithelial](analysis.md#the-types-kongnet-gives).
- **How to use it:** [manual](analysis.md#the-types-kongnet-gives).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| [PUMA, 100 images](https://zenodo.org/records/15050523) | [F1 0.87, original program 0.87. 80% of the marked nuclei found, 96% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Its first outlines came from a network trained on PanNuke, which may favour this one. Here people marked or checked the answer. | 2026-12 |
| [NuCLS, 356 images of 122 patients](https://sites.google.com/view/nucls/single-rater) | [F1 0.76, original program 0.76. 80% of the marked nuclei found, 72% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, clear cell kidney cancer, 50 images of 19 patients](https://zenodo.org/records/8417503) | [F1 0.80, original program 0.79](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, chromophobe kidney cancer, 95 images of 41 patients](https://zenodo.org/records/8417503) | [F1 0.85, original program 0.84](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, papillary kidney cancer, 30 images of 12 patients](https://zenodo.org/records/8417503) | [F1 0.84, original program 0.84](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tried.** Fewer than the 15 patients we ask for. The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, endometrioid endometrial cancer, 89 images of 39 patients](https://zenodo.org/records/8417503) | [F1 0.75, original program 0.74](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, serous endometrial cancer, 32 images of 13 patients](https://zenodo.org/records/8417503) | [F1 0.75, original program 0.73](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tried.** Fewer than the 15 patients we ask for. The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 60 images of 26 patients](https://zenodo.org/records/8417503) | [F1 0.80, original program 0.79](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 64 images of 25 patients](https://zenodo.org/records/8417503) | [F1 0.78, original program 0.77](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 44 images of 20 patients](https://zenodo.org/records/8417503) | [F1 0.76, original program 0.75](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 40 images of 15 patients](https://zenodo.org/records/8417503) | [F1 0.81, original program 0.81](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, bladder urothelial carcinoma, 93 images of 73 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.83, original program 0.83. 75% of the marked nuclei found, 94% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, glioblastoma, 92 images of 75 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.79, original program 0.79. 67% of the marked nuclei found, 96% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, breast carcinoma, 98 images of 94 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.81, original program 0.81. 72% of the marked nuclei found, 94% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, cervix squamous cell carcinoma, 82 images of 70 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.81, original program 0.81. 71% of the marked nuclei found, 93% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, colon adenocarcinoma, 94 images of 83 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.73, original program 0.73. 61% of the marked nuclei found, 91% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, endometrium endometrioid carcinoma, 73 images of 65 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.81, original program 0.81. 72% of the marked nuclei found, 92% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, endometrium serous carcinoma, 25 images of 20 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.80, original program 0.80. 71% of the marked nuclei found, 91% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, melanoma of the eye, 89 images of 50 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.76, original program 0.76. 65% of the marked nuclei found, 89% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, lung adenocarcinoma, 93 images of 78 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.77, original program 0.77. 67% of the marked nuclei found, 90% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, lung squamous cell carcinoma, 100 images of 89 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.80, original program 0.80. 69% of the marked nuclei found, 94% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, pancreas adenocarcinoma, 92 images of 66 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.81, original program 0.81. 71% of the marked nuclei found, 94% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, prostate adenocarcinoma, 88 images of 76 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.84, original program 0.84. 76% of the marked nuclei found, 93% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, rectum adenocarcinoma, 90 images of 71 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.75, original program 0.75. 64% of the marked nuclei found, 91% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, melanoma of the skin, 97 images of 82 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.79, original program 0.80. 69% of the marked nuclei found, 93% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, stomach adenocarcinoma, 99 images of 86 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.79, original program 0.79. 69% of the marked nuclei found, 92% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The model learned from PanNuke, which has slides of TCGA too and doesn't say which patients. One patient whose image is in PanNuke is left out. Here people marked or checked the answer. | 2026-12 |
| [PanNuke fold 3, 380 images of 19 tissues](https://arxiv.org/abs/2003.10778) | [F1 0.83, original program 0.83. 78% of the marked nuclei found, 88% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** Confirmed overlap: the model learned from other images of the same fields. PanNuke was cut into images before it was split at random, and about 90% of fold 3 borders an image of folds 1 or 2. Here people marked or checked the answer. | 2026-12 |
| [NuInsSeg, 115 images from 23 human organs](https://zenodo.org/records/10518968) | [F1 0.60, original program 0.60. 45% of the marked nuclei found, 92% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [PanNuke fold 3, 2,722 images](https://arxiv.org/abs/2003.10778) | [78% of the labelled nuclei found; right type for 87% of those](analysis.md#the-types-kongnet-gives) | **Tested, seen before.** Confirmed overlap: the model learned from other images of the same fields. PanNuke was cut into images before it was split at random, and about 90% of fold 3 borders an image of folds 1 or 2. Here people marked or checked the answer. | 2026-12 |
| [PUMA, 205 images](https://zenodo.org/records/15050523) | [79% of the labelled nuclei found; right type for 69% of those](analysis.md#the-types-kongnet-gives) | **Tested, fresh.** From another laboratory, and no setting was chosen on it. Its first outlines came from a network trained on PanNuke, which may favour this one. Here people marked or checked the answer. | 2026-12 |

### Nuclei by threshold

- **Where it comes from:** Patina's own.
- **Made for:** A simple count where no model is installed. Touching nuclei are not split.
- **Licence:** Patina's own code, no model.
- **Watch out for:** [H&E: it misses most nuclei, and nearly all where the background is stained too](analysis.md#how-the-methods-compare-on-he).
- **Watch out for:** [Slides coarser than 0.6 µm per pixel](analysis.md#slides-these-methods-do-badly-on).
- **Watch out for:** [Many strongly brown nuclei on immunostains are missed](analysis.md#slides-these-methods-do-badly-on).
- **Watch out for:** [Dense clumps count as one nucleus](analysis.md#models).
- **How to use it:** [manual](analysis.md#models).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| [PUMA, 100 images](https://zenodo.org/records/15050523) | [F1 0.27. 17% of the marked nuclei found, 72% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [NuCLS, 356 images of 122 patients](https://sites.google.com/view/nucls/single-rater) | [F1 0.38. 28% of the marked nuclei found, 58% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, clear cell kidney cancer, 50 images of 19 patients](https://zenodo.org/records/8417503) | [F1 0.59](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, chromophobe kidney cancer, 95 images of 41 patients](https://zenodo.org/records/8417503) | [F1 0.68](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, papillary kidney cancer, 30 images of 12 patients](https://zenodo.org/records/8417503) | [F1 0.42](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tried.** Fewer than the 15 patients we ask for. Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, endometrioid endometrial cancer, 89 images of 39 patients](https://zenodo.org/records/8417503) | [F1 0.31](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, serous endometrial cancer, 32 images of 13 patients](https://zenodo.org/records/8417503) | [F1 0.42](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tried.** Fewer than the 15 patients we ask for. Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 60 images of 26 patients](https://zenodo.org/records/8417503) | [F1 0.59](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 64 images of 25 patients](https://zenodo.org/records/8417503) | [F1 0.43](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 44 images of 20 patients](https://zenodo.org/records/8417503) | [F1 0.44](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 40 images of 15 patients](https://zenodo.org/records/8417503) | [F1 0.43](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, bladder urothelial carcinoma, 93 images of 73 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.59. 46% of the marked nuclei found, 82% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, glioblastoma, 92 images of 75 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.61. 48% of the marked nuclei found, 85% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, breast carcinoma, 98 images of 94 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.51. 37% of the marked nuclei found, 84% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, cervix squamous cell carcinoma, 82 images of 70 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.43. 29% of the marked nuclei found, 85% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, colon adenocarcinoma, 94 images of 83 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.25. 15% of the marked nuclei found, 79% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, endometrium endometrioid carcinoma, 73 images of 65 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.42. 28% of the marked nuclei found, 82% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, endometrium serous carcinoma, 25 images of 20 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.36. 24% of the marked nuclei found, 78% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, melanoma of the eye, 89 images of 50 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.49. 36% of the marked nuclei found, 75% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, lung adenocarcinoma, 93 images of 78 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.46. 33% of the marked nuclei found, 77% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, lung squamous cell carcinoma, 100 images of 89 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.43. 30% of the marked nuclei found, 81% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, pancreas adenocarcinoma, 92 images of 66 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.56. 42% of the marked nuclei found, 83% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, prostate adenocarcinoma, 88 images of 76 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.49. 35% of the marked nuclei found, 79% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, rectum adenocarcinoma, 90 images of 71 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.33. 21% of the marked nuclei found, 76% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, melanoma of the skin, 97 images of 82 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.48. 34% of the marked nuclei found, 82% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, stomach adenocarcinoma, 99 images of 86 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.51. 37% of the marked nuclei found, 85% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [PanNuke fold 3, 380 images of 19 tissues](https://arxiv.org/abs/2003.10778) | [F1 0.41. 28% of the marked nuclei found, 75% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [NuInsSeg, 115 images from 23 human organs](https://zenodo.org/records/10518968) | [F1 0.00. under 1% of the marked nuclei found, 10% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Nothing to learn, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |

### StarDist for H&E

- **Where it comes from:** Rewritten in Patina from [Schmidt, Weigert, Broaddus, Myers. Cell Detection with Star-Convex Polygons. MICCAI 2018](https://zenodo.org/records/11127229).
- **Made for:** Nuclei in brightfield H&E images. The authors name no cancer or tissue ([source](https://github.com/stardist/stardist#pretrained-models-for-2d)).
- **Learned from:** MoNuSeg 2018 training data and TNBC (Naylor et al. 2018).
- **Licence:** BSD-3-Clause.
- **Against StarDist in Python:** Every nucleus matches (F1 1.000) ([2026-12](analysis.md#does-it-match-stardist-in-python)). On: the model's own test image.
- **Against StarDist 0.9.2 in Python:** Nearly the same nuclei: F1 0.940 to 0.981, or 0.988 to 0.997 away from the edge of an image, where Patina left some out. That is fixed since, and this has not been measured again on all of them ([2026-12](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md#does-patina-give-what-the-original-gives)). On: 3,175 images: nuclei people marked in seven sets, and fields from 29 TCGA studies.
- **Watch out for:** [Slides coarser than 1 µm per pixel](analysis.md#slides-these-methods-do-badly-on).
- **Watch out for:** [Immunostains: most nuclei are outlined on Ki-67, but not all, and nobody has measured what that does to a percentage](analysis.md#slides-these-methods-do-badly-on).
- **How to use it:** [manual](analysis.md#models).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| [PUMA, 100 images](https://zenodo.org/records/15050523) | [F1 0.91, original program 0.88. 89% of the marked nuclei found, 93% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, seen before.** The probability threshold was chosen on 10 images of this set, and nobody noted which. Here people marked or checked the answer. | 2026-12 |
| [NuCLS, 356 images of 122 patients](https://sites.google.com/view/nucls/single-rater) | [F1 0.83, original program 0.78. 88% of the marked nuclei found, 79% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, clear cell kidney cancer, 50 images of 19 patients](https://zenodo.org/records/8417503) | [F1 0.83, original program 0.82](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, chromophobe kidney cancer, 95 images of 41 patients](https://zenodo.org/records/8417503) | [F1 0.85, original program 0.85](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, papillary kidney cancer, 30 images of 12 patients](https://zenodo.org/records/8417503) | [F1 0.85, original program 0.84](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tried.** Fewer than the 15 patients we ask for. Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, endometrioid endometrial cancer, 89 images of 39 patients](https://zenodo.org/records/8417503) | [F1 0.76, original program 0.71](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, serous endometrial cancer, 32 images of 13 patients](https://zenodo.org/records/8417503) | [F1 0.74, original program 0.70](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tried.** Fewer than the 15 patients we ask for. Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 60 images of 26 patients](https://zenodo.org/records/8417503) | [F1 0.79, original program 0.78](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 64 images of 25 patients](https://zenodo.org/records/8417503) | [F1 0.76, original program 0.77](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 44 images of 20 patients](https://zenodo.org/records/8417503) | [F1 0.77, original program 0.73](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [OCELOT, 40 images of 15 patients](https://zenodo.org/records/8417503) | [F1 0.81, original program 0.79](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, bladder urothelial carcinoma, 93 images of 73 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.83, original program 0.72. 77% of the marked nuclei found, 90% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, glioblastoma, 92 images of 75 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.84, original program 0.75. 77% of the marked nuclei found, 92% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, breast carcinoma, 98 images of 94 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.83, original program 0.72. 76% of the marked nuclei found, 91% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, cervix squamous cell carcinoma, 82 images of 70 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.85, original program 0.74. 79% of the marked nuclei found, 92% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, colon adenocarcinoma, 94 images of 83 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.75, original program 0.59. 65% of the marked nuclei found, 89% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, endometrium endometrioid carcinoma, 73 images of 65 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.83, original program 0.70. 78% of the marked nuclei found, 88% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, endometrium serous carcinoma, 25 images of 20 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.83, original program 0.70. 79% of the marked nuclei found, 87% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, melanoma of the eye, 89 images of 50 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.79, original program 0.69. 75% of the marked nuclei found, 83% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, lung adenocarcinoma, 93 images of 78 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.79, original program 0.69. 73% of the marked nuclei found, 86% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, lung squamous cell carcinoma, 100 images of 89 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.82, original program 0.72. 75% of the marked nuclei found, 91% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, pancreas adenocarcinoma, 92 images of 66 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.84, original program 0.76. 77% of the marked nuclei found, 93% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, prostate adenocarcinoma, 88 images of 76 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.85, original program 0.74. 79% of the marked nuclei found, 93% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, rectum adenocarcinoma, 90 images of 71 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.79, original program 0.63. 70% of the marked nuclei found, 89% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, melanoma of the skin, 97 images of 82 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.80, original program 0.69. 73% of the marked nuclei found, 89% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [Pan-Cancer-Nuclei-Seg, stomach adenocarcinoma, 99 images of 86 patients](https://doi.org/10.7937/TCIA.2019.4A4DKP9U) | [F1 0.83, original program 0.72. 76% of the marked nuclei found, 91% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Patients that are also in MoNuSeg, which it learned from, are left out. Here people marked or checked the answer. | 2026-12 |
| [PanNuke fold 3, 380 images of 19 tissues](https://arxiv.org/abs/2003.10778) | [F1 0.78, original program 0.73. 70% of the marked nuclei found, 86% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |
| [NuInsSeg, 115 images from 23 human organs](https://zenodo.org/records/10518968) | [F1 0.64, original program 0.57. 55% of the marked nuclei found, 77% of the found ones marked](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md) | **Tested, fresh.** Not among the model's training images, and no setting was chosen on it. Here people marked or checked the answer. | 2026-12 |

### Slide alignment

- **Where it comes from:** Rewritten in Patina from [Gatenbee et al. 2023](https://www.nature.com/articles/s41467-023-40218-9). Follows the method of VALIS, with other features and its own check of the result.
- **Made for:** Rigid and non-rigid alignment of whole slide images from serial sections or repeated staining ([source](https://github.com/MathOnco/valis)).
- **Licence:** MIT.
- **Watch out for:** [Torn slides: one half can be up to 800 µm off after the rigid step](https://github.com/jim-bo/patina/blob/main/e2e/registration-benchmark/README.md#scores-2026-12-24).
- **How to use it:** [manual](compare.md).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| 40 slides against changed copies of themselves | [Median error 1.3 µm after the non-rigid step, 2.7 µm before it](https://github.com/jim-bo/patina/blob/main/e2e/registration-benchmark/README.md#scores-2026-12-24) | **Tried.** The rule that keeps or drops a bend was designed on some of these pairs. Here we made the images, so the answer is known. | 2026-12 |
| 40 pairs that don't match | [40 of 40 refused](https://github.com/jim-bo/patina/blob/main/e2e/registration-benchmark/README.md#scores-2026-12-24) | **Tried.** The same session wrote the check and the pairs, and there is no hidden set. Here we made the images, so the answer is known. | 2026-12 |

### Metastasis in lymph nodes

- **Where it comes from:** The original program, run as it is ([source](https://huggingface.co/1aurent/resnet18.tiatoolbox-pcam)). TIAToolbox's own model and code, run beside Patina as an outside method.
- **Made for:** Patches of the PatchCamelyon set: lymph node sections from breast cancer patients, H&E ([source](https://huggingface.co/1aurent/resnet18.tiatoolbox-pcam)).
- **Licence:** CC0-1.0.
- **Watch out for:** [It can't tell whether a slide has a metastasis](outside-methods.md#how-well-the-lymph-node-method-does).
- **How to use it:** [manual](outside-methods.md#how-well-the-lymph-node-method-does).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| Two slides of CAMELYON16 | [7 of the 11 patches in a metastasis scored high, with 41 others; the slide without one had 39 high scores](outside-methods.md#how-well-the-lymph-node-method-does) | **Tried.** PatchCamelyon was cut from CAMELYON16. We have not checked these two slides against its training part. Here people marked or checked the answer. | 2026-12 |

### Writing on slides

- **Where it comes from:** Patina's own.
- **Made for:** Pointing a reviewer at the right places. Only a person can sign a slide off as de-identified.
- **Licence:** Patina's own code.
- **Watch out for:** [Red marker on multiplex slides, and most writing on the back of one](phi-evidence.md#known-misses).
- **How to use it:** [manual](phi-evidence.md).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| 143 TCGA slides with made-up writing drawn on them | [129 of 143 called possible writing, 11 a pen mark, 3 missed](phi-evidence.md#made-up-writing-on-brightfield-slides) | **Tried.** The rules were frozen first. The writing shares its drawing code with the slides used for tuning. Here we made the images, so the answer is known. | 2026-12 |
| 12 ORION slides with made-up writing drawn on them | [Black writing flagged on 12 of 12, red on 0](phi-evidence.md#simulated-writing-on-multiplex-slides) | **Tried.** The check had never seen these slides. Here we made the images, so the answer is known. | 2026-12 |

### Outcome from slides

- **Where it comes from:** Patina's own. Attention pooling, a published design, on embeddings from an encoder you choose.
- **Made for:** Research on one yes-or-no outcome at a time, trained on your own patients.
- **Licence:** Patina's own code; the encoder has its own licence.
- **Against PyTorch:** The model and its training give the same numbers ([2026-12](slide-prediction.md#how-it-is-checked)). On: made-up slides, in Patina's tests.
- **Watch out for:** [The cut-off did not hold on patients from elsewhere](slide-prediction.md#a-study-on-real-slides).
- **How to use it:** [manual](slide-prediction.md).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| Microsatellite instability, trained on TCGA, tested on 105 CPTAC patients | [AUROC 0.95 (0.90 to 0.99). At the cut-off, sensitivity 100% and specificity 19%](slide-prediction.md#a-study-on-real-slides) | **Tested, fresh.** Opened once, with settings chosen before the run. Here a laboratory test gave the answer. | 2026-12 |

### Slide quality, H&E

- **Where it comes from:** Patina's own.
- **Made for:** Directing a person's eye to problem areas of brightfield H&E slides. A slide with nothing outlined is not a clean slide.
- **Licence:** Patina's own model; the tissue outline is CxTissueSeg (Apache-2.0).
- **Watch out for:** [Air bubbles, dust, tears and stain that is too pale or too dark are not looked for](slide-qc-evidence.md#what-is-not-looked-for).
- **Watch out for:** [Small patches of blur are mostly missed](slide-qc-evidence.md#real-problems-outlined-by-people).
- **How to use it:** [manual](slide-qc-evidence.md).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| GrandQC's test set, 281 cases | [53% of the out-of-focus area and 16% of the fold area found; 84% and 99% of what was outlined was right](slide-qc-evidence.md#real-problems-outlined-by-people) | **Tested, fresh.** From other laboratories; nothing was trained on it, and neither blur nor folds were tuned on it. Here people marked or checked the answer. | 2026-12 |
| 20 good public slides with damage drawn on them | [63 of 64 drawn blurs, all 24 folds and all 32 pen marks outlined](slide-qc-evidence.md#damage-drawn-on-good-slides) | **Tried.** The slides were not used before, but the same author drew the damage for training. Here we made the images, so the answer is known. | 2026-12 |

### Tissue classes with DINOv2

- **Where it comes from:** Patina's own ([source](https://huggingface.co/facebook/dinov2-small)). Patina's own classifier on a published image model that never saw pathology.
- **Made for:** Any classes you draw. The starter was taught on breast cancer H&E.
- **Learned from:** LVD-142M, 142 million photographs; no pathology images.
- **Licence:** Apache-2.0.
- **Watch out for:** [Over half of what it calls necrosis is something else](pixel-classifier.md#scores).
- **How to use it:** [manual](pixel-classifier.md).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| [BCSS, 45 slides from six hospitals](https://doi.org/10.1093/bioinformatics/btz083) | [Dice 0.78 (0.74 to 0.81) for tumour, 0.76 for stroma, 0.57 for immune cells, 0.47 for necrosis](pixel-classifier.md#scores) | **Tested, fresh.** None of the six hospitals gave a teaching slide. Here people marked or checked the answer. | 2026-12 |

### Slide quality, multiplex

- **Where it comes from:** Patina's own.
- **Made for:** A starting point for multiplex immunofluorescence slides, which each laboratory tests on its own slides.
- **Licence:** Patina's own code, no model.
- **Watch out for:** [Folds, dim patches, antibody specks and a failed stain are mostly missed](multiplex-qc.md#how-well-it-works).
- **Watch out for:** [A fault over the whole slide is never found](multiplex-qc.md#how-well-it-works).
- **How to use it:** [manual](multiplex-qc.md).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| [Five public whole slides with faults drawn on them](https://zenodo.org/records/12699335) | [Of 40 areas with each fault: 40 with a fibre, 31 with lost tissue, 22 partly out of focus and 3 with a fold were flagged; so were 11 of 200 ordinary areas](multiplex-qc.md#how-well-it-works) | **Tried.** The settings were chosen on five other slides of the same project. Here we made the images, so the answer is known. | 2026-12 |

### StarDist for fluorescence

- **Where it comes from:** Rewritten in Patina from [Schmidt, Weigert, Broaddus, Myers. Cell Detection with Star-Convex Polygons. MICCAI 2018](https://zenodo.org/records/6348085).
- **Made for:** Nuclei in fluorescence images of a nuclear marker. The authors name no cancer or tissue ([source](https://github.com/stardist/stardist#pretrained-models-for-2d)).
- **Learned from:** Subset of the DSB 2018 nuclei segmentation challenge (BBBC038).
- **Licence:** BSD-3-Clause.
- **Against StarDist in Python:** Every nucleus matches (F1 1.000) ([2026-12](analysis.md#does-it-match-stardist-in-python)). On: the model's own test image, away from its edges.
- **How to use it:** [manual](analysis.md#models).

**We have not measured how often it is right.**

### Anatomy on CT

- **Where it comes from:** Rewritten in Patina from [Wasserthal et al. 2023](https://doi.org/10.1148/ryai.230024).
- **Made for:** Most major structures in any CT image. The authors say it is not a medical device and not intended for clinical use ([source](https://github.com/wasserth/TotalSegmentator)).
- **Licence:** CC BY 4.0 for the default network, Apache-2.0 for the coarse one.
- **Against nnU-Net:** At most 0.004% of voxels differ ([2026-12-27](anatomy.md#how-close-it-is-to-the-original)). On: ten public CT series.
- **Watch out for:** [Kidney cysts are missed, or drawn where there are none](anatomy.md#how-close-it-is-to-outlines-people-checked).
- **Watch out for:** [Structures cut off by the edge of the scan](anatomy.md#how-close-it-is-to-outlines-people-checked).
- **How to use it:** [manual](anatomy.md).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| [TotalSegmentator's test scans, 109](https://doi.org/10.5281/zenodo.22688904) | [Mean Dice 0.903 over 117 structures; the authors report 0.9035](anatomy.md#how-close-it-is-to-outlines-people-checked) | **Tested, fresh.** The authors keep these scans apart from training. Here people marked or checked the answer. | 2026-12-27 |
| The 89 of them who are adults | [Mean Dice 0.93](anatomy.md#how-close-it-is-to-outlines-people-checked) | **Tested, fresh.** As above. Here people marked or checked the answer. | 2026-12-27 |
| The 20 of them who are under 18 | [Mean Dice 0.82](anatomy.md#how-close-it-is-to-outlines-people-checked) | **Tested, fresh.** As above. Here people marked or checked the answer. | 2026-12-27 |

### Features of an outline on CT

- **Where it comes from:** Written in Patina from a published standard: [Zwanenburg et al. 2020](https://doi.org/10.1148/radiol.2020191145). Written from the published definitions of the Image Biomarker Standardisation Initiative (IBSI).
- **Made for:** Features that any program calculates in the same way. The standard says nothing about what they mean for a disease ([source](https://doi.org/10.1148/radiol.2020191145)).
- **Licence:** Patina's own code.
- **Against IBSI's reference values:** 360 values match ([2026-12](features.md#how-it-is-checked)). On: the values Patina's tests check.
- **How to use it:** [manual](features.md).

Only the arithmetic is checked. Nothing here says what the numbers mean for a patient.

### Finding a lesion on the next CT

- **Where it comes from:** Patina's own ([source](https://github.com/jim-bo/patina/blob/main/crates/patina-anatomy/src/follow.rs)).
- **Made for:** CTs of the chest or abdomen of one patient on different dates, for research. It marks where to look, and a person checks it.
- **Licence:** Patina's own.
- **Watch out for:** [Given another person's scan of the same region, it still marked a place for 11 of 49 lesions](follow-up.md#how-well-it-works).
- **Watch out for:** [Not tested on lesions that vanished, or that are new](follow-up.md#how-well-it-works).
- **How to use it:** [manual](follow-up.md).

| Tested on | Result | How much that says | Date |
| --- | --- | --- | --- |
| [Rojas-Pizarro 2026, 49 pairs of a lesion on two consecutive CTs, 12 patients](https://doi.org/10.5281/zenodo.17788162) | [The lesion is on the slice proposed in 49 of 49; the place is a median of 5 mm from its middle, 19 mm at most](follow-up.md#how-well-it-works) | **Tried.** The limit for refusing a pair was chosen on these scans. Nothing else was adjusted to them. Here people marked or checked the answer. | 2027-01-01 |

### Distances between cells

- **Where it comes from:** Patina's own. Standard statistics, checked against other programs.
- **Made for:** Describing how classes of cells lie in one section. No pathologist has checked what a distance means.
- **Licence:** Patina's own code.
- **Against SciPy, squidpy, shapely and spatstat:** Distances within 0.001 µm; Ripley's K within 0.1% ([2026-12](spatial.md#checked-against-other-programs)). On: 1,260 made-up cells and a public slide of 150,174.
- **How to use it:** [manual](spatial.md).

Only the arithmetic is checked. Nothing here says what the numbers mean for a patient.

### Slide embeddings

- **Where it comes from:** Rewritten in Patina from [the authors' code](https://huggingface.co/MahmoodLab/UNI2-h).
- **Made for:** UNI2-h: many kinds of evaluation on histopathology images, for non-commercial academic research ([source](https://huggingface.co/MahmoodLab/UNI2-h)).
- **Licence:** DINOv2 small: Apache-2.0. UNI2-h and CONCH v1.5: CC BY-NC-ND 4.0.
- **Against PyTorch:** Numbers within 0.00005 ([2026-12](compute.md#pathology-encoders)). On: the same tiles, UNI2-h and CONCH v1.5.
- **Watch out for:** [Another program's way of shrinking the image changes the numbers by 0.1 to 3%, so use one reader for a whole study](compute.md#pathology-encoders).
- **How to use it:** [manual](compute.md#embedding-slides).

Only the arithmetic is checked. Nothing here says what the numbers mean for a patient.

### Neighbourhoods of cells

- **Where it comes from:** Patina's own. A common method, checked against other programs.
- **Made for:** Comparing how cells are arranged across slides. No pathologist has checked what a group means.
- **Licence:** Patina's own code.
- **Against scikit-learn and SciPy:** The same groups, shares within 0.1 percentage points on the made-up cells ([2026-12](neighbourhoods.md#checked-against-other-programs)). On: 1,260 made-up cells and a public slide of 150,174.
- **How to use it:** [manual](neighbourhoods.md).

Only the arithmetic is checked. Nothing here says what the numbers mean for a patient.

## Correcting or adding to this page

Each method has a record in [evidence/](https://github.com/jim-bo/patina/blob/main/evidence/README.md), and this page is made from them. To correct a number or add a test, change the record in a pull request, or [open an issue](https://github.com/jim-bo/patina/issues).
