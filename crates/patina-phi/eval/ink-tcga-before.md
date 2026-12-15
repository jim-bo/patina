# Ink pass on the TCGA set: before

The overview ink pass as it was on main at 501b25d (PR 68: solid 3x3 ink,
parts sized before closing), run on the 51 slides of `ink-tcga.toml` with
`ink_eval run`. Every box was a question on the review sheet. Sizes are
the box in mm. TCGA-EB-A3XD was labelled clean for this run and relabelled
dye afterwards (red ink blots on the glass); the old pass found nothing on
it, which meets either label.

| slide | label | questions | specks | marks (class w x h mm) | target |
|---|---|---|---|---|---|
| TCGA-P3-A6T3-01Z-00-DX1 | writing +ring | 13 | 0 | ink 2.8x1.3; ink 2.3x2.9; ink 5.5x10.8; ink 3.3x5.7; ink 1.0x0.9; ink 3.0x2.1; ink 3.4x3.8; ink 1.5x2.5; ink 3.9x5.4; ink 2.9x2.3; ink 5.0x4.7; ink 10.0x0.3; ink 7.6x0.2 | MISSED |
| TCGA-OR-A5JA-01Z-00-DX5 | pen (or writing) | 1 | 0 | ink 3.6x2.0 | met |
| TCGA-FA-A82F-01Z-00-DX1 | pen +ring | 1 | 0 | ink 7.0x9.7 | met |
| TCGA-FA-A86F-01Z-00-DX1 | pen +ring | 2 | 0 | ink 4.7x6.8; ink 0.7x1.3 | MISSED |
| TCGA-02-0085-01Z-00-DX1 | pen +ring | 3 | 0 | ink 1.0x1.0; ink 2.3x2.3; ink 1.2x1.0 | MISSED |
| TCGA-B0-4847-01Z-00-DX1 | pen +ring | 13 | 0 | ink 2.1x1.4; ink 0.8x0.5; ink 1.0x0.8; ink 1.5x1.1; ink 0.7x0.7; ink 0.6x0.7; ink 1.2x2.3; ink 0.6x1.7; ink 1.5x3.0; ink 0.6x1.0; ink 1.9x1.5; ink 1.2x1.1; ink 1.4x0.8 | MISSED |
| TCGA-DX-A23V-01Z-00-DX1 | pen +ring | 5 | 0 | ink 6.9x13.8; ink 11.4x8.3; ink 0.9x0.9; ink 17.7x6.5; ink 0.9x0.9 | met |
| TCGA-YL-A9WI-01Z-00-DX1 | pen +ring | 0 | 0 |  | MISSED |
| TCGA-EJ-5506-01Z-00-DX1 | pen +ring | 1 | 0 | ink 12.4x5.4 | met |
| TCGA-OR-A5K9-01Z-00-DX1 | pen +ring | 2 | 0 | ink 1.0x1.0; ink 1.5x1.4 | MISSED |
| TCGA-EB-A6QZ-01Z-00-DX1 | pen +ring | 1 | 0 | ink 3.1x1.5 | MISSED |
| TCGA-86-7953-01Z-00-DX1 | pen +ring | 7 | 0 | ink 4.6x8.3; ink 2.5x1.4; ink 0.7x0.6; ink 6.4x1.5; ink 1.4x1.4; ink 1.2x0.8; ink 2.6x1.4 | met |
| TCGA-BR-8058-01Z-00-DX1 | pen +ring | 9 | 0 | ink 2.7x10.0; ink 28.2x2.2; ink 1.4x0.6; ink 0.4x1.7; ink 2.2x1.4; ink 0.8x0.9; ink 20.3x5.5; ink 1.2x1.2; ink 1.9x0.5 | met |
| TCGA-KK-A7B3-01Z-00-DX1 | pen +ring | 3 | 0 | ink 1.0x0.8; ink 1.1x0.7; ink 0.8x0.7 | MISSED |
| TCGA-SN-A6IS-01Z-00-DX2 | pen +ring | 6 | 0 | ink 0.8x1.0; ink 0.6x0.9; ink 0.8x1.0; ink 1.7x1.1; ink 1.3x0.8; ink 1.4x1.1 | MISSED |
| TCGA-85-7696-01Z-00-DX1 | pen +ring | 7 | 0 | ink 5.2x2.7; ink 0.7x0.6; ink 1.5x3.8; ink 1.1x0.6; ink 2.4x2.8; ink 1.6x1.9; ink 0.6x0.5 | MISSED |
| TCGA-3X-AAVC-01Z-00-DX1 | pen | 1 | 0 | ink 1.6x1.7 | met |
| TCGA-3X-AAVE-01Z-00-DX1 | pen | 2 | 0 | ink 1.0x1.6; ink 1.0x1.5 | met |
| TCGA-WD-A7RX-01Z-00-DX1 | pen | 2 | 0 | ink 3.0x3.1; ink 2.0x1.6 | met |
| TCGA-ZH-A8Y1-01Z-00-DX1 | pen | 1 | 0 | ink 2.2x2.2 | met |
| TCGA-2G-AAFO-01Z-00-DX1 | pen | 3 | 0 | ink 2.9x3.4; ink 1.6x1.5; ink 2.2x2.9 | met |
| TCGA-AX-A06F-01Z-00-DX1 | pen | 2 | 0 | ink 1.3x2.7; ink 0.8x0.6 | met |
| TCGA-BA-6869-01Z-00-DX1 | pen | 2 | 0 | ink 3.7x2.5; ink 1.6x1.4 | met |
| TCGA-CJ-4913-01Z-00-DX1 | pen | 1 | 0 | ink 4.9x2.3 | met |
| TCGA-DD-AAEK-01Z-00-DX1 | pen | 3 | 0 | ink 1.8x8.6; ink 1.6x8.6; ink 1.2x7.6 | met |
| TCGA-B6-A0WV-01Z-00-DX1 | pen | 1 | 0 | ink 0.8x0.6 | met |
| TCGA-IB-AAUR-01Z-00-DX1 | pen | 2 | 0 | ink 1.0x1.7; ink 1.0x2.1 | met |
| TCGA-V1-A9OH-01Z-00-DX1 | pen | 10 | 0 | ink 0.7x1.0; ink 0.6x0.8; ink 0.5x0.8; ink 0.8x0.9; ink 0.5x0.8; ink 0.6x0.6; ink 0.7x1.6; ink 0.6x0.6; ink 0.9x1.6; ink 0.7x2.4 | met |
| TCGA-BB-7861-01Z-00-DX1 | pen | 0 | 0 |  | MISSED |
| TCGA-S9-A6U1-01Z-00-DX1 | pen | 2 | 0 | ink 2.1x3.9; ink 1.7x5.7 | met |
| TCGA-FB-AAPU-01Z-00-DX1 | pen +ring | 0 | 0 |  | MISSED |
| TCGA-A3-3383-01Z-00-DX1 | dye | 2 | 0 | ink 0.8x0.5; ink 0.9x0.8 | met |
| TCGA-EM-A3FN-01Z-00-DX1 | dye | 1 | 0 | ink 0.6x0.3 | met |
| TCGA-3X-AAVA-01Z-00-DX1 | clean | 3 | 0 | ink 3.0x1.5; ink 2.1x1.5; ink 2.1x1.5 | MISSED |
| TCGA-FF-8046-01Z-00-DX1 | clean | 1 | 0 | ink 15.0x0.5 | MISSED |
| TCGA-FF-8061-01Z-00-DX1 | clean | 1 | 0 | ink 9.8x0.5 | MISSED |
| TCGA-GR-7353-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-V4-A9EK-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-VD-A8KI-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-WC-A881-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-FA-A6HO-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-55-8204-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-AA-3509-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-2G-AALY-01Z-00-DX3 | clean | 0 | 0 |  | met |
| TCGA-XU-A92X-01Z-00-DX1 | clean | 6 | 0 | ink 2.0x1.0; ink 2.0x1.0; ink 2.0x1.0; ink 2.0x1.0; ink 2.0x1.0; ink 2.0x1.0 | MISSED |
| TCGA-EB-A3XD-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-A8-A081-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-CG-5727-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-12-0619-01Z-00-DX3 | clean | 0 | 0 |  | met |
| TCGA-GS-A9TV-01Z-00-DX1 | clean | 0 | 0 |  | met |
| TCGA-W5-AA2Q-01Z-00-DX1 | clean | 0 | 0 |  | met |

35 of 51 slides meet the target; 120 questions in all, 11 on clean slides.
