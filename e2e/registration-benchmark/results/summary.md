### Part A: known answers

| Change | Pairs | Usable | Verified | True error, µm | Stated error, µm | True error after warp, µm |
| --- | --- | --- | --- | --- | --- | --- |
| turned | 5 | 5 | 5 | 15.0 | 14.7 | 1.8 |
| other pixel size | 5 | 5 | 5 | 4.7 | 4.6 | 1.8 |
| gentle bend | 5 | 5 | 5 | 13.6 | 12.8 | 1.9 |
| strong bend | 5 | 0 | 5 | 40.5 | 42.6 | 1.6 |
| torn | 5 | 3 | 5 | 7.4 | 8.3 | 1.3 |
| other stain | 5 | 4 | 5 | 7.6 | 8.0 | 7.6 |
| out of focus | 5 | 5 | 5 | 5.1 | 4.9 | 1.8 |
| multiplex | 5 | 5 | 5 | 12.2 | 12.9 | 6.4 |
| **all** | **40** | **32** | **40** | **9.8** | **10.5** | **1.8** |

- Stated error at or above the true one: 23 of 40 verified results.
- Stated and true error differ by 0.6 µm in the median pair, 44 µm in the worst.
- Verified though not usable: 8 of 40.
- Gave up on a usable alignment: 0 of 32.
- Warp made the true error worse: 0 of 40.
- Warp thrown away by its own checks, rigid result kept: 8 of 40.

### Part A2: aligned H&E and multiplex, moved on purpose

| Change | Pairs | Usable | Verified | True error, µm | Stated error, µm | True error after warp, µm |
| --- | --- | --- | --- | --- | --- | --- |
| as aligned | 3 | 3 | 3 | 0.8 | 1.1 | 0.7 |
| turned | 3 | 3 | 3 | 0.7 | 0.7 | 0.7 |
| gentle bend | 3 | 3 | 3 | 6.5 | 6.8 | 0.7 |
| strong bend | 3 | 1 | 3 | 32.2 | 25.8 | 0.7 |
| **all** | **12** | **10** | **12** | **5.2** | **5.4** | **0.7** |

- Stated error at or above the true one: 9 of 12 verified results.
- Stated and true error differ by 0.2 µm in the median pair, 6 µm in the worst.
- Verified though not usable: 2 of 12.
- Gave up on a usable alignment: 0 of 10.
- Warp made the true error worse: 1 of 12 (M02).
- Warp thrown away by its own checks, rigid result kept: 2 of 12.
- Turned against unmoved, distance between the two answers: 0.9 (phenocycler), 0.1 (orion-tile), 9.8 (orion-whole) µm.
- Gentle bend against unmoved, distance between the two answers: 6.9 (phenocycler), 1.8 (orion-tile), 8.9 (orion-whole) µm.
- Strong bend against unmoved, distance between the two answers: 32.2 (phenocycler), 3.8 (orion-tile), 50.9 (orion-whole) µm.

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
