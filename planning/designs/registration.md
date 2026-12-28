# Registration you can trust: the reasoning

**Partly built.** Designed 2026-12-22. The steps, scores and open ideas are in
the plan: [Trustworthy alignment](../alignment.md).
How it works today: [Compare mode](../../docs/compare.md) and the
[benchmark](../../e2e/registration-benchmark/README.md).
This page keeps what was found, and why the benchmark looks as it does.

## Why failures looked perfect

When too few patches could be checked, Patina showed the distance between matched
features instead. With no features matched, the middle value of an empty list is
0, and 0 was saved as the error. The false zero then spread: the browser picked
the failed run as the best one.

## Why the check found nothing to check

It compared single nuclei, and **neighbouring sections do not contain the same
nuclei**. On a public pair of neighbouring sections (HTAN SARDANA), 45 places
were tried at several scales:

| Scale (µm per pixel) | Places kept, aligned | Places kept, moved 3 mm off | Shift put in | Shift measured |
| --- | --- | --- | --- | --- |
| 1.44 (then used) | 0 | 0 | 17 µm | none kept |
| 3 | 9 | 0 | 36 µm | 38 µm |
| 6 | 17 | 0 | 72 µm | 72 µm |
| 12 | 20 | 0 | 144 µm | 144 µm |
| 20 | 26 | 0 | 240 µm | 239 µm |

Larger structures carry over between sections, so the check now looks at
several scales.

**It also cannot judge a non-rigid registration fairly.** The bend was fitted to the same
detail the check reads. Only points placed by a person, which never change the
fit, are a fair test.

## The benchmark

Four questions: how far off is it, is the stated error honest, does it refuse
what it should, and how often does it give up on a good pair. "Verified" on a
pair without a true match is the worst failure.

| Pairs | Where the answer comes from | What they cannot show |
| --- | --- | --- |
| A slide and a changed copy of itself | Exact, by construction | Real differences of stain and section, so scores look too good |
| Two stains already aligned by their authors, then moved | The known move | Errors smaller than the authors' own |
| Pairs that must be refused | No true match exists | Accuracy |
| Real pairs with landmarks | Points placed by people | Fluorescence, as no public set was found |

Same-section and neighbouring-section pairs are always scored apart.
