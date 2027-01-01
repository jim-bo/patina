# Slides for the guided demos

Small cut-outs of public slides, made by [`../make-slides.py`](../make-slides.py)
and [`../make-check-slides.py`](../make-check-slides.py). The app downloads
them from here on `main` and checks them against [`index.toml`](index.toml):
never change one that is there, give the new one a new name.
All may be shared with attribution (CC BY 4.0).

| File | What it is | Source | Changed |
| --- | --- | --- | --- |
| `pancreas-multiplex.ome.tif` | Pancreas, PhenoCycler: DAPI, keratin 19, collagen I | Domanskyi 2025, [doi 10.5281/zenodo.15757766](https://doi.org/10.5281/zenodo.15757766) | 3 of 39 channels, compressed again |
| `pancreas-multiplex-fibre.ome.tif` | The same cut-out | the same | **a bright fibre drawn on**, compressed again ([`../make-multiplex-fibre.py`](../make-multiplex-fibre.py)) |
| `pancreas-he.ome.tif` | The same section, H&E | the same | half size (0.5 µm a pixel), compressed again |
| `pancreas-he-stretched.ome.tif` | The same H&E | the same | **bent on purpose** by up to 60 µm, slight noise |
| `other-patient-he.ome.tif` | Another person's pancreas, H&E | GTEx, slide GTEX-1445S-1625, from the NCI Imaging Data Commons | cut out, compressed again |
| `artery-he.ome.tif` | Artery of the leg, H&E | GTEx, slide GTEX-1MJK2-0125, from the NCI Imaging Data Commons | cut out, 2 µm a pixel, compressed again |
| `muscle-he-damaged.ome.tif` | Heart muscle, H&E | GTEx, slide GTEX-1J8Q3-1225, from the same | cut out, 2 µm a pixel; **blur, folds and pen drawn on** |
| `demo-slide-1.svs` | Artery of the leg, H&E | GTEx, slide GTEX-1HBPI-1625, from the same | 2 µm a pixel, saved as a scanner would. Not used since the check stopped flagging it; older versions of the app still open it |
| `demo-slide-2.svs` | Pituitary gland, H&E | GTEx, slide GTEX-11WQK-3225, from the same | 2 µm a pixel; **a made-up name, numbers, date, label and handwriting added** |
| `demo-slide-3.svs` | Nerve of the leg, H&E | GTEx, slide GTEX-15D79-0325, from the same | 2 µm a pixel, saved as a scanner would. No demo uses it since the check stopped flagging it; older versions of the app still open it |
| `demo-slide-4.svs` | Skeletal muscle, H&E | GTEx, slide GTEX-11NSD-2025, from the same | cut out, 2 µm a pixel, saved as a scanner would |

The scan is made by [`../make-scans.py`](../make-scans.py), under the same rules:

| File | What it is | Source | Changed |
| --- | --- | --- | --- |
| `abdomen-ct.zip` | Abdomen, venous phase CT, 90 slices, and the anatomy a model outlined on it (TotalSegmentator, 1.5 mm; nobody has checked it) | StageII-Colorectal-CT, patient 001, from the NCI Imaging Data Commons, [doi 10.7937/p5k5-tg43](https://doi.org/10.7937/p5k5-tg43) | half size (256 x 256), new identifiers |

Everyone in them had already been given a study code by the publisher. No
slide here holds a real person's details: the patient on `demo-slide-2.svs`
does not exist.
