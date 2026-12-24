### Part A: known answers

| Change | Pairs | Usable | Verified | True error, µm | Stated error, µm | True error after warp, µm |
| --- | --- | --- | --- | --- | --- | --- |
| turned | 5 | 5 | 5 | 0.0 | 2.5 | 0.0 |
| other pixel size | 5 | 5 | 5 | 0.0 | 2.7 | 0.0 |
| gentle bend | 5 | 5 | 5 | 6.0 | 7.4 | 1.7 |
| strong bend | 5 | 0 | 5 | 34.8 | 39.9 | 1.5 |
| torn | 5 | 4 | 4 | 0.6 | 25.3 | 0.5 |
| other stain | 5 | 5 | 5 | 2.7 | 3.1 | 1.4 |
| out of focus | 5 | 5 | 5 | 2.1 | 2.5 | 1.4 |
| multiplex | 5 | 5 | 5 | 6.9 | 8.2 | 4.3 |
| **all** | **40** | **34** | **39** | **2.7** | **3.2** | **1.3** |

- Stated error at or above the true one: 38 of 40 (too low: A10); no error stated: 1.
- The same for the error 90% of the points are within: 33 of 40; none stated: 7.
- Stated and true error differ by 1.5 µm in the median pair, 65 µm in the worst.
- Verified though not usable: 6 of 39.
- Gave up on a usable alignment: 1 of 34.
- Warp made the true error worse: 1 of 40 (A33).
- Warp thrown away by its own checks, rigid result kept: 12 of 40.

### Part A2: aligned H&E and multiplex, moved on purpose

| Change | Pairs | Usable | Verified | True error, µm | Stated error, µm | True error after warp, µm |
| --- | --- | --- | --- | --- | --- | --- |
| as aligned | 3 | 3 | 3 | 0.4 | 0.5 | 0.5 |
| turned | 3 | 3 | 3 | 0.4 | 0.5 | 0.5 |
| gentle bend | 3 | 3 | 3 | 4.0 | 5.4 | 0.7 |
| strong bend | 3 | 2 | 3 | 22.5 | 24.1 | 0.7 |
| **all** | **12** | **11** | **12** | **1.3** | **4.8** | **0.6** |

- Stated error at or above the true one: 10 of 12 (too low: M01, M02); no error stated: 0.
- The same for the error 90% of the points are within: 6 of 12; none stated: 5.
- Stated and true error differ by 1.3 µm in the median pair, 10 µm in the worst.
- Verified though not usable: 1 of 12.
- Gave up on a usable alignment: 0 of 11.
- Warp made the true error worse: 3 of 12 (M02, M05, M06).
- Warp thrown away by its own checks, rigid result kept: 2 of 12.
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
