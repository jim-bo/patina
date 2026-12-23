### Part A: known answers

| Change | Pairs | Usable | Verified | True error, µm | Stated error, µm | True error after warp, µm |
| --- | --- | --- | --- | --- | --- | --- |
| turned | 5 | 5 | 5 | 0.0 | 2.5 | 1.0 |
| other pixel size | 5 | 5 | 5 | 0.0 | 2.7 | 0.6 |
| gentle bend | 5 | 5 | 5 | 6.0 | 6.7 | 1.9 |
| strong bend | 5 | 0 | 5 | 34.8 | 32.5 | 1.5 |
| torn | 5 | 4 | 5 | 0.6 | 2.0 | 1.3 |
| other stain | 5 | 5 | 5 | 2.7 | 2.8 | 1.6 |
| out of focus | 5 | 5 | 5 | 2.1 | 2.2 | 1.6 |
| multiplex | 5 | 5 | 5 | 6.9 | 7.2 | 4.3 |
| **all** | **40** | **34** | **40** | **2.7** | **2.8** | **1.6** |

- Stated error at or above the true one: 28 of 40 verified results.
- Stated and true error differ by 0.9 µm in the median pair, 15 µm in the worst.
- Verified though not usable: 6 of 40.
- Gave up on a usable alignment: 0 of 34.
- Warp made the true error worse: 9 of 40 (A01, A02, A05, A09, A15, A23, A29, A30, A33).
- Warp thrown away by its own checks, rigid result kept: 9 of 40.

### Part A2: aligned H&E and multiplex, moved on purpose

| Change | Pairs | Usable | Verified | True error, µm | Stated error, µm | True error after warp, µm |
| --- | --- | --- | --- | --- | --- | --- |
| as aligned | 3 | 3 | 3 | 0.4 | 0.5 | 0.5 |
| turned | 3 | 3 | 3 | 0.4 | 0.5 | 0.7 |
| gentle bend | 3 | 3 | 3 | 4.0 | 4.7 | 0.7 |
| strong bend | 3 | 2 | 3 | 22.5 | 15.5 | 0.7 |
| **all** | **12** | **11** | **12** | **1.3** | **4.4** | **0.7** |

- Stated error at or above the true one: 8 of 12 verified results.
- Stated and true error differ by 0.2 µm in the median pair, 10 µm in the worst.
- Verified though not usable: 1 of 12.
- Gave up on a usable alignment: 0 of 11.
- Warp made the true error worse: 4 of 12 (M02, M05, M06, M10).
- Warp thrown away by its own checks, rigid result kept: 1 of 12.
- Turned against unmoved, distance between the two answers: 0.1 (phenocycler), 0.1 (orion-tile), 0.1 (orion-whole) µm.
- Gentle bend against unmoved, distance between the two answers: 4.0 (phenocycler), 1.9 (orion-tile), 8.2 (orion-whole) µm.
- Strong bend against unmoved, distance between the two answers: 22.6 (phenocycler), 3.8 (orion-tile), 51.6 (orion-whole) µm.

### Part B: must refuse

| Pair | Pairs | Wrongly verified | Not verified | Failed |
| --- | --- | --- | --- | --- |
| same organ, two people | 12 | 0 | 0 | 12 |
| mirrored | 8 | 0 | 0 | 8 |
| round cores | 8 | 0 | 0 | 8 |
| one donor, two samples | 8 | 0 | 0 | 8 |
| H&E and multiplex, two people | 4 | 0 | 0 | 4 |
| **all** | **40** | **0** | **0** | **40** |

0 of 40 wrongly verified. If these pairs were a fair sample, the true rate would be below 7% (95% confidence).
