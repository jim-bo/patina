# Trustworthy alignment

**Goal:** when Patina lines up two slides, the error it states can be relied
on, and pairs it cannot align are handled or refused.

**Status, 2026-12-25:** partly done, nothing in progress.
Tasks: [milestone](https://github.com/jim-bo/patina/milestone/1).
How it works today: [Compare mode](../docs/compare.md).
Why it is built this way: [the design](designs/registration.md).

## Why

Patina used to show an error of 0.0 µm for some alignments that had failed. A
wrong number is worse than none, so honest reporting came first and better
matching last.

## Where it stands

From the [benchmark](../e2e/registration-benchmark/README.md) of 92 pairs:

| Question | Now | Target |
| --- | --- | --- |
| Pairs that don't match, refused | 40 of 40 | All |
| Stated error at or above the true one | 48 of 52 (92%) | 90% |
| True error, rigid (median, 40 known-answer pairs) | 2.7 µm | None set |
| True error, non-rigid (same pairs) | 1.3 µm | None set |

These pairs are easier than real ones, and there is no hidden set. The numbers
show weak spots; they do not certify an error rate.

## Steps

| Step | Status | Work |
| --- | --- | --- |
| 1. Say verified, not verified or failed, never a false 0 | Done | [#248](https://github.com/jim-bo/patina/pull/248) |
| 2. A check that works on neighbouring sections | Done, but reads high there | [#248](https://github.com/jim-bo/patina/pull/248) |
| 3. Check points placed by a person, which never change the fit | Done | [#267](https://github.com/jim-bo/patina/pull/267) |
| 3b. State an upper limit instead of the middle value | Done | [#294](https://github.com/jim-bo/patina/issues/294) |
| 4. Show where an alignment is off, as a map | Not agreed | |
| 5. Shorter alignment replies for agents | Not agreed | |
| 6. Many pairs at once | List with a picture per pair done; runs on the server not agreed | [#274](https://github.com/jim-bo/patina/pull/274) |
| 7. Better matching | Finer rigid fit and selective bending done; landmarks as a start, a stronger fallback and bent cores not agreed | [#270](https://github.com/jim-bo/patina/pull/270), [#272](https://github.com/jim-bo/patina/pull/272) |

## Next

No agreed step is left. The SARDANA nuclear channel now reads without
converting it ([#295](https://github.com/jim-bo/patina/issues/295)), and that
pair of slides aligns as "verified", with a stated error of 28 µm.

## Not agreed

- Blinking between two aligned images, and a one-click nuclei-only view.
- Harder pairs in the benchmark, and public pairs with landmarks placed by
  people. HyReCo and ANHIR have them, but need a sign-in and accepted terms.
- A comparison with VALIS on the same pairs.

## What would change this plan

- If check points placed by people disagree with the automatic check, fix the
  check before growing the benchmark.
- If many real pairs fail to match at all, the stronger fallback in step 7
  moves ahead of runs on the server.
