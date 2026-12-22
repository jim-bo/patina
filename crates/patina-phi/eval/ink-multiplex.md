# Ink pass on multiplex slides, with simulated writing

The pass in `src/multiplex_ink.rs` (rules "2026-12-22"), run on public
multiplex slides as they are, and again with made-up writing and rings drawn
into every channel by `src/multiplex_writing.rs`.

**The ink is simulated, not real.** No public multiplex slide with marker on
it was found, and no published measurement of marker in a fluorescence scan.
How much light each ink lets through is plausible, not measured, and the
same author wrote the generator and the detector. Real marker on
non-patient slides, scanned on a multiplex scanner, is the test that is
still missing.

Before this pass the check did not look at multiplex slides at all, so every
row below was 0 found.

Run it again:

```text
cargo run --release -p patina-phi --example multiplex_ink -- fetch SLIDES.txt CACHE
cargo run --release -p patina-phi --example multiplex_ink -- run SLIDES.txt CACHE FONTS SEED [OUT] [--channels N]
```

FONTS held Caveat, Indie Flower, Kalam, Permanent Marker and Reenie Beanie
(from google/fonts). "Found" means that at least half of the drawn ink is
inside the boxes. "Other" boxes lie away
from the drawn mark.

## Slides the pass had never seen

Six ORION colorectal slides (a one-round spectral scan, 19 channels, about
21 µm a pixel), seed 31. The pass was frozen before they were opened.

| case | slides | found as writing | found as any ink | other writing boxes | other pen boxes |
|---|---|---|---|---|---|
| clean | 6 | 0 | 0 | 0 | 0 |
| ring black | 6 | 0 | 6 | 0 | 0 |
| ring blue | 6 | 1 | 6 | 0 | 0 |
| write black | 6 | 6 | 6 | 0 | 0 |
| write black back | 6 | 2 | 2 | 0 | 0 |
| write blue | 6 | 6 | 6 | 0 | 0 |
| write glowing | 6 | 5 | 5 | 0 | 0 |
| write green | 6 | 6 | 6 | 0 | 0 |
| write red | 6 | 0 | 0 | 0 | 0 |

## HTAN slides

Twelve HTAN slides (cyclic scans, 30 to 55 channels; HTA7 are large
sections, HTA9 are small core biopsies), seed 21. These slides had been held
out for one earlier run, and what that run missed was then fixed, so this is
a check that nothing broke, not a score on unseen slides. A case has fewer
than 12 slides where the marks did not fit on the tissue.

| case | slides | found as writing | found as any ink | other writing boxes | other pen boxes |
|---|---|---|---|---|---|
| clean | 12 | 0 | 0 | 4 | 5 |
| ring black | 10 | 1 | 8 | 3 | 3 |
| ring blue | 11 | 4 | 8 | 2 | 4 |
| write black | 10 | 8 | 8 | 1 | 3 |
| write black back | 10 | 1 | 2 | 4 | 6 |
| write blue | 9 | 8 | 8 | 4 | 3 |
| write glowing | 10 | 9 | 9 | 2 | 3 |
| write green | 10 | 7 | 7 | 2 | 4 |
| write red | 11 | 7 | 7 | 1 | 4 |

In that first run, before the fixes, on the eight large sections: black 8 of
8, green 8, blue 7, red 4, glowing 3.

## Small panels

The first version of the pass was scored only on slides with 19 channels or
more. The PHI test pilot then ran it on slides with six, and it called
writing on 3 of 5 clean ones: half of six channels are often dark together
by chance. With the first channel and five others picked at random, it put
27 false writing boxes on the 35 slides listed below. Writing now needs at
least eight channels, or all but one on a slide with fewer, which leaves 7,
all on HTA7_947_1000 and HTA7_966_1000. The price is some faint coloured
ink: blue writing found on 21 of 31 slides instead of 27. Slides with 16
channels or more get the same answers as before.

Scored after that change on six more ORION slides that the pass had never
seen, seed 41, with six channels:

| case | slides | found as writing | found as any ink | other writing boxes | other pen boxes |
|---|---|---|---|---|---|
| clean | 6 | 0 | 0 | 0 | 0 |
| ring black | 6 | 0 | 6 | 0 | 0 |
| ring blue | 6 | 1 | 5 | 0 | 0 |
| write black | 6 | 6 | 6 | 0 | 0 |
| write black back | 6 | 2 | 2 | 0 | 0 |
| write blue | 6 | 5 | 5 | 0 | 0 |
| write glowing | 6 | 6 | 6 | 0 | 0 |
| write green | 6 | 6 | 6 | 0 | 0 |
| write red | 6 | 0 | 0 | 0 | 0 |

and with all 19:

| case | slides | found as writing | found as any ink | other writing boxes | other pen boxes |
|---|---|---|---|---|---|
| clean | 6 | 0 | 0 | 0 | 0 |
| ring black | 6 | 0 | 6 | 0 | 0 |
| ring blue | 6 | 0 | 6 | 0 | 0 |
| write black | 6 | 6 | 6 | 0 | 0 |
| write black back | 6 | 1 | 1 | 0 | 0 |
| write blue | 6 | 6 | 6 | 0 | 0 |
| write glowing | 6 | 6 | 6 | 0 | 0 |
| write green | 6 | 5 | 5 | 0 | 0 |
| write red | 6 | 0 | 0 | 0 | 0 |

## What it misses

- **Red marker on a one-round spectral scan**: 0 of 12. Red ink lets the
  far-red channels through, and fewer than half of the channels show it.
- **Writing on the back of the slide**: 3 of 12 on ORION, 1 of 10 on HTAN. It
  is a slide's thickness out of focus.
- **Small core biopsies**, where most of the writing lies over bare glass:
  bare glass has no light for the ink to take away.
- **False boxes**: none on the clean ORION slides, 4 writing and 5 pen boxes
  on the 12 clean HTAN slides (folds and tears are dark in every channel
  too). A glass margin under about 0.85 mm between the tissue and the frame
  can be taken for a pen line.

## Slides used

Do not use these in a hidden test set: the pass was tuned on them or they
have been looked at.

ORION (Lin et al. 2023, bucket `lin-2023-orion-crc`; the slides' licence is
not stated, so no picture of them is kept here). Scored above:

- ORION_CRC03: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC03/P37_S31_A24_C59kX_E15_20220106_014409_014236-zlib.ome.tiff
- ORION_CRC07: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC07/P37_S35_A24_C59kX_E15_20220108_012037_490594-zlib.ome.tiff
- ORION_CRC12: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC12/P37_S44_Full_A24_C59mX_E15_20220128_171448_903938-zlib.ome.tiff
- ORION_CRC17: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC17/P37_S49_Full_A24_C59mX_E15_20220129_015121_911264-zlib.ome.tiff
- ORION_CRC23: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC23/P37_S60_Full_A24_C59nX_E15_20220224_011127_971497-zlib.ome.tiff
- ORION_CRC31: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC31/P37_S74_Full_A24_C59qX_E15_20220302_234837_137590-zlib.ome.tiff

Scored above, small panels:

- ORION_CRC04: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC04/P37_S32_A24_C59kX_E15_20220106_014630_553652-zlib.ome.tiff
- ORION_CRC08: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC08/P37_S57_Full_A24_C59nX_E15_20220224_011032_774034-zlib.ome.tiff
- ORION_CRC15: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC15/P37_S47_Full_A24_C59mX_E15_20220128_020654_901143-zlib.ome.tiff
- ORION_CRC20: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC20/P37_S52_Full_A24_C59mX_E15_20220129_015324_574779-zlib.ome.tiff
- ORION_CRC26: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC26/P37_S63_Full_A24_C59nX_E15_20220224_011246_458738-zlib.ome.tiff
- ORION_CRC35: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC35/P37_S78_Full_A24_C59qX_E15_20220302_235239_498836-zlib.ome.tiff

Used while building the pass:

- ORION_CRC02: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC02/P37_S30_A24_C59kX_E15_20220106_014319_409148-zlib.ome.tiff
- ORION_CRC05: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC05/P37_S33_A24_C59kX_E15_20220107_180446_881530-zlib.ome.tiff
- ORION_CRC09: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC09/P37_S37_A24_C59kX_E15_20220108_012113_953544-zlib.ome.tiff
- ORION_CRC14: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC14/P37_S46_Full_A24_C59mX_E15_20220128_013821_398547-zlib.ome.tiff
- ORION_CRC21: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC21/P37_S58_Full_A24_C59nX_E15_20220224_011058_014787-zlib.ome.tiff
- ORION_CRC28: https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC28/P37_S65_Full_A24_C59nX_E15_20220224_011333_386280-zlib.ome.tiff

HTAN (CC BY 4.0, from the NCI Imaging Data Commons; HTA7 Harvard Medical
School, HTA9 Oregon Health & Science University). Scored above:

- HTA7_940_1000: s3://idc-open-data/32fb01b9-d7af-4033-a8e9-924f1ff138f0/
- HTA7_947_1000: s3://idc-open-data/7f8185e9-4ffb-4ae5-aa5b-f5b1789587e3/
- HTA7_963_1000: s3://idc-open-data/42d075f2-de7d-4bb6-9ae6-db1a6aa37116/
- HTA7_965_1000: s3://idc-open-data/4d4f4c0f-f56f-4003-a79e-735b9273444f/
- HTA7_966_1000: s3://idc-open-data/d4664fad-d4fb-4473-b9ed-0c52502fba29/
- HTA7_972_1000: s3://idc-open-data/fc33e647-80fb-4feb-83ec-a1e8ec77ae62/
- HTA7_982_1000: s3://idc-open-data/0ab719e1-824e-4fd9-9987-3d0e023a7723/
- HTA7_989_1000: s3://idc-open-data/29deb524-f3e7-4727-acad-d001b119d3cb/
- HTA9_1_19354: s3://idc-open-data/4ada40a0-b9da-4fde-89ff-401fd5ff1d57/
- HTA9_1_19373: s3://idc-open-data/4c2e786f-2d6c-4eda-8c27-9c336eceac47/
- HTA9_1_19391: s3://idc-open-data/c462db0f-ffaa-44bd-ac1e-35a31da50b3c/
- HTA9_1_19404: s3://idc-open-data/21dee502-6b6c-486d-9213-f04c27ff79ff/

Used while building the pass:

- HTA7_920_1000: s3://idc-open-data/fc078201-b5c5-47d1-92da-3c81dd8cc2c5/
- HTA7_922_1000: s3://idc-open-data/9ae8a7ba-20cf-48d4-81a0-7f9e58241479/
- HTA7_925_1000: s3://idc-open-data/2ef04eea-f6fe-4982-8f7f-774c0fbc7e78/
- HTA7_926_1000: s3://idc-open-data/969f7508-a387-4fae-bc8c-3b32b3304d6b/
- HTA7_927_1000: s3://idc-open-data/faf450a7-fd10-40ee-9166-d3f0c6adcdb7/
- HTA7_931_1000: s3://idc-open-data/24e6f04d-4ff9-46b3-89f7-e3f3e601a6ec/
- HTA7_932_1000: s3://idc-open-data/9470d416-17e6-4630-9af6-53d346b7e104/
- HTA7_934_1000: s3://idc-open-data/8804b3f9-be42-4741-96e3-533a6b9f3527/
- HTA9_1_19352: s3://idc-open-data/7cb02fca-6b69-4e5b-aabf-3ef4c9ef509a/
- HTA9_1_19361: s3://idc-open-data/34dee460-55c1-4dd1-ac20-877895f5b64a/
- HTA9_1_19371: s3://idc-open-data/6765a04c-dd2f-46f4-b5e8-8a62ff89f85b/

HTA13_1_7045 (s3://idc-open-data/4045e8ea-539f-4e2d-a24a-5b9b33374750/) could not be scored: its smaller level
does not decode ("failed to parse COD marker", JPEG 2000). The check now says
so in a finding.
