# Registration benchmark: 92 pairs

Does Patina align slides well, does it say honestly how well, and does it
refuse slides that do not match? This is the small first round: 40 pairs whose
answer is known, 12 real H&E and multiplex pairs moved on purpose, and 40 pairs
that must be refused.

The same Claude session wrote the check being tested, the pairs and the
scoring, and there is no hidden set. It shows weak spots, not a certified error rate.

## Scores (2026-12-24)

Full tables: [`results/summary.md`](results/summary.md), every pair:
[`results/pairs.csv`](results/pairs.csv). The first run is Patina at `622607f`.
The pairs and the limits did not change in between, but the bend rule was
designed on 21 of the 52 pairs that match. On the other 31 it behaves alike
(median 1.2 to 0.7 µm; worse than rigid in 2, was 6).

| | First run | Finer rigid fit | Bend only where it helps | Upper limit stated |
| --- | --- | --- | --- | --- |
| Pairs that do not match, refused | 40 of 40 | 40 of 40 | 40 of 40 | 40 of 40 |
| True error, rigid, 40 known-answer pairs (median) | 9.8 µm | 2.7 µm | 2.7 µm | 2.7 µm |
| True error, non-rigid, same pairs (median) | 1.8 µm | 1.6 µm | 1.3 µm | 1.3 µm |
| Non-rigid worse than rigid, of 52 pairs that match | 1 | 13 | 4 | 4 |
| Usable (rigid), of 52 | 42 | 45 | 45 | 45 |
| **Stated error at or above the true one, of 52** | 32 | 36 | 36 | **48** |
| Stated error at least 80% of the true one, of 52 | 51 | 49 | 49 | 50 |

- **Refusing:** 0 of 40 wrongly verified fits a true rate of up to 7%; showing
  under 1% takes 300 pairs.
- **Honesty:** the target set beforehand, a stated error at or above the true
  one in 90% of pairs, is **met: 48 of 52 (92%)**. Patina used to state the
  middle of 40 measured shifts, which is as often too low as too high. It now
  measures 120 and states the 70th smallest: with 95% confidence at least half
  the tissue is within it. The alignments themselves did not change.
  - The four that still miss: one is 0.3 µm low (stated 10.8, truly 11.1), two
    are PhenoCycler pairs 0.1 to 0.2 µm low, which is finer than their pixels
    and than their authors' own alignment can tell. One, a torn slide where 62
    of 120 places matched, is now "not verified" and gets no number.
  - The price is a higher number, by about 1 µm or less on 40 of the 51 pairs
    that had one before and after. The torn slide
    that was stated 2.3 µm and truly 6.9 is now stated 72.
  - The limit for 90% of the tissue is given for 40 pairs, and is at or above
    the true one in 39.
  - 48 of 52 is close to the target of 47, so another set of pairs could land
    just under it.
- **Rigid accuracy:** a slide that was only turned was 7 to 18 µm off and is
  now within 0.01 µm. That is the best case: a copy shares its pixels with its
  source. What is left on the other pairs is mostly bending, which a rigid fit
  cannot follow.
- **Warps:** Patina keeps a bend only in the parts of the slide where cells
  clearly line up better with it. Of the 4 pairs still worse than rigid, 3
  differ by 0.25 µm or less, which is finer than their authors' own alignment
  can tell, and one is a torn slide, 0.16 against 0.03 µm. On real
  neighbouring sections (HTAN SARDANA) the result now stays rigid, 7.8 µm from
  the authors' alignment.
- **Tears:** the rigid fit follows one half and leaves the other up to 800 µm
  off, and calls that verified while saying the rest is unknown. The non-rigid
  step brings most of the other half in: 90% of points within 5 to 74 µm on
  four of the five torn slides, 225 µm on the fifth.

## Comparison with VALIS (2026-12-30)

Full tables: [`results/valis.md`](results/valis.md), every pair:
[`results/valis.csv`](results/valis.csv). `valis-wsi 1.2.0` ran at default
settings on the same 80 public IDC pairs (Parts A and B; Part A2 was skipped
here because Zenodo rate-limited downloads and ORION requires local files).

| | Patina | VALIS 1.2.0 |
| --- | --- | --- |
| Pairs that do not match, refused (Part B, of 40) | **40 of 40** | 0 of 40 (5 errored/OOMed, 35 returned a warp) |
| True error, rigid, 40 known-answer pairs (median) | **2.8 µm** | 27.1 µm |
| True error, non-rigid, same pairs (median) | 1.3 µm | **1.0 µm** |
| Usable (≤ 25 µm non-rigid), of 40 | **40 of 40** | 38 of 40 |
| Stated error at or above true error, of 40 | 38 of 40 | 38 of 40 |
| Non-rigid warp fold % (max, Part A / Part B) | — | 0.16% / 4.21% |
| Median runtime per pair (Part A, non-rigid) | **63.2 s** | 76.6 s |

- **Refusal:** VALIS has no built-in pass/fail gate. On 35 of 40 mismatched
  Part B pairs it returned a rigid and non-rigid transform (median stated `D`
  569.6 µm, max tissue folding 4.21%, p95 local area change up to 155.8%). On
  `B25` (unrelated round cores) VALIS stated 21.96 µm. On 5 pairs VALIS failed
  instead of returning a warp: 3 internal preprocessing/matching errors (`B02`,
  `B03`, `B08`) and 2 OOM crashes (`B06`, `B34`, killed at exit 137 on 15 GB
  RAM + 8 GB swap after a bogus initial scale sent a `9130×8901` or `3534×4118`
  image into DiskFD re-matching).
- **Accuracy:** Patina's rigid fit is an order of magnitude tighter (2.8 vs
  27.1 µm median) because VALIS runs rigid at 512 px without Patina's fine
  rigid pass. After non-rigid warping, VALIS is slightly tighter on the pairs
  it succeeds on (1.0 vs 1.3 µm median, with ≤ 0.16% folding and 0.6% median
  p95 area change), but fails on `A29` (turned, internal `threshold_multiotsu`
  error) and misses `A19` (torn: locked onto one half with 500.2 µm true error
  while stating 24.7 µm).

## The pairs

| Part | Pairs | What they are | Where the answer comes from |
| --- | --- | --- | --- |
| A | 40 | A slide against a copy that was turned, rescanned at another pixel size, bent, torn, recoloured or blurred; 5 are multiplex | Exact |
| A2 | 12 | 3 real H&E and multiplex pairs that their authors aligned, each as it is and moved three ways | The authors' alignment plus a known move |
| B | 40 | Two people, a mirrored slide, unrelated round cores, two samples from one donor, H&E and multiplex of two people | No match exists |

Every changed copy also gets new noise, other brightness and new JPEG
compression. True error is the median over 300 points spread over the tissue.
An alignment counts as usable when that is 25 µm or less. Both limits were set
before the first run.

**Part A2 cannot see errors smaller than the authors' own.** So the score also
compares Patina's answer for the moved H&E with its answer for the unmoved one,
where the authors' error drops out. After a turn alone the two differ by 0.1 µm
on all three pairs (10 µm on the whole ORION slide before the second fit). After a bend they must differ, as a
rigid fit cannot follow it.

## Limits

- Parts A and B compare a slide with itself or with something plainly
  different. Real pairs lie in between: other stains, neighbouring sections,
  folds. Good scores here are needed, not sufficient.
- Slides are kept at about 2 µm a pixel (2.6 for multiplex).
- Four of the 12 A2 pairs come from one small region of pancreas and eight from
  one ORION slide. The check was tuned on that ORION slide, so those eight
  prove nothing about it.
- The VALIS 1.2.0 comparison covers the 80 public IDC pairs (Parts A and B),
  not Part A2.

## Run it

About 35 GB of disk and an hour on 4 cores. Delete `$REG_BENCH/src/*.npy` once
the pairs are made to free most of it.

```sh
export REG_BENCH=/tmp/registration-benchmark
pip install numpy scipy opencv-python-headless tifffile imagecodecs pydicom requests fsspec aiohttp
cargo build --release -p patina-register --example register
cd e2e/registration-benchmark
python download.py
mkdir -p $REG_BENCH/aligned/phenocycler && cd $REG_BENCH/aligned/phenocycler
for f in he-cutout.ome.tif if-cutout.ome.tif he-matrix.csv if-matrix.csv; do
  curl -L -o $f https://zenodo.org/api/records/15757766/files/$f/content; done; cd -
python make.py       # or: python make.py A B, or some pair ids
python score.py      # PATINA_NO_REFINE=1 scores without the second fit
python valis_bench.py A B  # v1 VALIS comparison (needs pyvips + libvips)
python run_v2.py all A B   # v2.1 blind, fault-isolated runner (Patina + VALIS, max 1-proc RSS, 16 µm distortion)
python run_v2.py crosscheck A03 A05 A10  # provenance + live Rust vs Python offline scorer check -> results/v2_dev_meta.json
python run_v2.py repeat 3 A03 A10 B29    # uncached repeats for registration-only time & repeatability -> results/v2_dev_repeat.csv
python report_v2.py A B    # builds results/v2_dev.md and results/v2_dev.csv
```

The harness verification report on the 80 synthetic `dev` pairs (blind
subprocess isolation, canonical 16 µm physical-grid distortion,
patient-clustered 95% CIs, separate rigid vs. non-rigid calibration, max
single-process RSS, and uncached repeatability) is in
[`results/v2_dev.md`](results/v2_dev.md) and [`results/v2_dev.csv`](results/v2_dev.csv).
This is a harness check, not a quotable benchmark claim (benchmark claims
belong on real neighbouring sections; see
[`planning/designs/registration-benchmark-v2.md`](../../planning/designs/registration-benchmark-v2.md)).

On GitHub, Actions > Benchmarks does all this on six machines, without the
ORION pairs. `SHARD=2/6` is how one of them makes and scores its share.

`score.py` reuses finished runs: empty `$REG_BENCH/runs` after a rebuild.
`valis_bench.py` caches runs under `$REG_BENCH/valis-runs`; `run_v2.py` caches
runs under `$REG_BENCH/v2-runs` and transforms under `$REG_BENCH/v2-transforms`.

The ORION pairs need the local copy that `scripts/make-registration-pairs.py`
makes, named by `PATINA_REGISTRATION_DATA`. Without it, run
`python make.py A B M01 M02 M03 M04`.

## Sources

[`sources.json`](sources.json) lists 88 slides from 80 people, picked at random
within each group by [`choose.py`](choose.py): GTEx, CPTAC and HTAN-HMS, all
CC BY 4.0 in the NCI Imaging Data Commons. The aligned PhenoCycler and H&E
region is [doi 10.5281/zenodo.15757766](https://doi.org/10.5281/zenodo.15757766),
CC BY 4.0; the same nuclei are visible in both images. ORION CRC01
([Lin et al. 2023](https://doi.org/10.1038/s43018-023-00576-1)) states no licence
for its images, so only its scores are here. No image is stored in this repository.
