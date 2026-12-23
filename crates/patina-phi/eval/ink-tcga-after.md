# Ink pass on the TCGA set: after

The ink pass in `src/ink.rs` (rules "2026-12-22"), run on the same 51
slides with `ink_eval run`. Questions count pen marks and possible writing
(one review-sheet item per box); specks go in the report only. "(ring)"
marks a loop or arc drawn round tissue.

Target: no questions on clean slides; every slide with pen marks gets one,
with any ring found; possible writing only where there is writing.

The rules of 2026-12-15 met it on 48 of 51 but missed most writing over tissue,
in red or worn ink, or cut off by the edge of the scan. The new ones look for
those and pay with six more pen slides called possible writing: drawings in
several colours (TCGA-FA-A82F, 86-7953, BR-8058, 85-7696), a broad smear
(S9-A6U1) and a mark cut off by the edge that may well be a letter (WD-A7RX).

The other three are as before: TCGA-OR-A5K9's pale teal ring and
TCGA-SN-A6IS's ring of sub-millimetre near-black dots are found only in part
(both slides still get a pen-mark question); TCGA-B6-A0WV's only mark is a
0.8 mm dot, a speck by the 1 mm rule, so it is in the report but asks nothing.

| slide | label | questions | specks | marks (class w x h mm) | target |
|---|---|---|---|---|---|
| TCGA-P3-A6T3-01Z-00-DX1 | writing +ring | 6 | 17 | writing 5.3x10.6; writing 7.1x17.5; writing 6.3x6.2; pen (ring) 20.5x9.5; pen (ring) 10.7x6.5; pen 1.3x0.5 | met |
| TCGA-OR-A5JA-01Z-00-DX5 | pen (or writing) | 2 | 0 | writing 3.4x1.8; pen 3.4x1.6 | met |
| TCGA-FA-A82F-01Z-00-DX1 | pen +ring | 2 | 3 | writing 5.2x5.8; pen (ring) 31.1x21.9 | MISSED |
| TCGA-FA-A86F-01Z-00-DX1 | pen +ring | 1 | 0 | pen (ring) 16.2x13.7 | met |
| TCGA-02-0085-01Z-00-DX1 | pen +ring | 1 | 9 | pen (ring) 20.5x14.9 | met |
| TCGA-B0-4847-01Z-00-DX1 | pen +ring | 1 | 3 | pen (ring) 11.8x12.0 | met |
| TCGA-DX-A23V-01Z-00-DX1 | pen +ring | 3 | 1 | pen (ring) 15.9x16.4; pen 6.7x6.8; pen 1.6x3.0 | met |
| TCGA-YL-A9WI-01Z-00-DX1 | pen +ring | 1 | 0 | pen (ring) 18.3x16.2 | met |
| TCGA-EJ-5506-01Z-00-DX1 | pen +ring | 1 | 0 | pen (ring) 18.8x11.6 | met |
| TCGA-OR-A5K9-01Z-00-DX1 | pen +ring | 2 | 4 | pen 5.7x5.4; pen 3.2x0.7 | MISSED |
| TCGA-EB-A6QZ-01Z-00-DX1 | pen +ring | 1 | 0 | pen (ring) 19.1x13.2 | met |
| TCGA-86-7953-01Z-00-DX1 | pen +ring | 3 | 4 | writing 3.4x2.3; pen (ring) 10.6x11.6; pen (ring) 11.7x3.9 | MISSED |
| TCGA-BR-8058-01Z-00-DX1 | pen +ring | 3 | 3 | writing 27.6x14.2; pen (ring) 29.9x12.2; pen 0.4x1.8 | MISSED |
| TCGA-KK-A7B3-01Z-00-DX1 | pen +ring | 7 | 14 | pen 9.0x5.3; pen 2.7x2.6; pen 1.7x1.1; pen 1.0x1.0; pen 1.0x1.0; pen 1.6x0.9; pen 1.6x0.7 | met |
| TCGA-SN-A6IS-01Z-00-DX2 | pen +ring | 2 | 39 | pen 6.3x3.1; pen 0.7x1.0 | MISSED |
| TCGA-85-7696-01Z-00-DX1 | pen +ring | 2 | 2 | writing 8.4x7.4; pen 8.6x5.7 | MISSED |
| TCGA-3X-AAVC-01Z-00-DX1 | pen | 1 | 0 | pen 1.4x1.6 | met |
| TCGA-3X-AAVE-01Z-00-DX1 | pen | 1 | 0 | pen 2.6x1.7 | met |
| TCGA-WD-A7RX-01Z-00-DX1 | pen | 2 | 2 | writing 2.9x4.1; pen 1.3x4.8 | MISSED |
| TCGA-ZH-A8Y1-01Z-00-DX1 | pen | 1 | 0 | pen 1.8x1.9 | met |
| TCGA-2G-AAFO-01Z-00-DX1 | pen | 3 | 1 | pen 2.7x3.3; pen 2.0x2.7; pen 1.7x1.4 | met |
| TCGA-AX-A06F-01Z-00-DX1 | pen | 1 | 5 | pen 1.0x1.0 | met |
| TCGA-BA-6869-01Z-00-DX1 | pen | 1 | 5 | pen 3.4x4.0 | met |
| TCGA-CJ-4913-01Z-00-DX1 | pen | 1 | 0 | pen 4.7x2.1 | met |
| TCGA-DD-AAEK-01Z-00-DX1 | pen | 3 | 0 | pen 1.4x8.6; pen 1.6x8.6; pen 1.0x7.5 | met |
| TCGA-B6-A0WV-01Z-00-DX1 | pen | 0 | 3 |  | MISSED |
| TCGA-IB-AAUR-01Z-00-DX1 | pen | 1 | 3 | pen 2.7x1.7 | met |
| TCGA-V1-A9OH-01Z-00-DX1 | pen | 3 | 22 | pen 0.6x2.3; pen 0.8x1.4; pen 0.5x1.4 | met |
| TCGA-BB-7861-01Z-00-DX1 | pen | 1 | 4 | pen 1.5x3.3 | met |
| TCGA-S9-A6U1-01Z-00-DX1 | pen | 3 | 0 | writing 1.6x6.2; pen (ring) 17.5x21.4; pen 2.0x3.9 | MISSED |
| TCGA-FB-AAPU-01Z-00-DX1 | pen +ring | 3 | 0 | pen (ring) 6.8x4.3; pen 4.9x4.0; pen 4.8x3.2 | met |
| TCGA-A3-3383-01Z-00-DX1 | dye | 1 | 10 | pen 3.2x2.2 | met |
| TCGA-EM-A3FN-01Z-00-DX1 | dye | 0 | 6 |  | met |
| TCGA-3X-AAVA-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-FF-8046-01Z-00-DX1 | clean | 0 | 1 |  | met |
| TCGA-FF-8061-01Z-00-DX1 | clean | 0 | 2 |  | met |
| TCGA-GR-7353-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-V4-A9EK-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-VD-A8KI-01Z-00-DX1 | clean | 0 | 1 |  | met |
| TCGA-WC-A881-01Z-00-DX1 | clean | 0 | 23 |  | met |
| TCGA-FA-A6HO-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-55-8204-01Z-00-DX1 | clean | 0 | 6 |  | met |
| TCGA-AA-3509-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-2G-AALY-01Z-00-DX3 | clean | 0 | 1 |  | met |
| TCGA-XU-A92X-01Z-00-DX1 | clean | 0 | 1 |  | met |
| TCGA-EB-A3XD-01Z-00-DX1 | dye | 1 | 0 | pen 1.2x3.6 | met |
| TCGA-A8-A081-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-CG-5727-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-12-0619-01Z-00-DX3 | clean | 0 | 1 |  | met |
| TCGA-GS-A9TV-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-W5-AA2Q-01Z-00-DX1 | clean | 0 | 0 |  | met |

42 of 51 slides meet the target; 65 questions in all, 0 on clean slides.
