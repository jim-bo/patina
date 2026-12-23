# PHI testing

**Goal:** people who don't know the answers have scored the PHI check, so that
a claim about how much writing gets through rests on evidence.

**Status, 2026-12-23:** waiting for reviewers.
Tasks: [milestone](https://github.com/jim-bo/patina/milestone/2).
What the check does: [PHI check](../../docs/phi.md).

> **Might you be a reviewer?** This page is safe to read. Don't open
> `e2e/phi-pilot` or the PHI evidence page (`docs/phi-evidence.md`): they give
> the answers away.

## Why

Every score so far comes from slides made or chosen by the same project that
wrote the check. That finds faults, but it can't support a claim to others.

## Steps

| Step | Status | Work |
| --- | --- | --- |
| 1. Pilot of 60 public slides, read by the check and by an AI agent | Done | [#240](https://github.com/jim-bo/patina/pull/240) |
| 2. Better ink rules, on brightfield and multiplex slides | Done | [#239](https://github.com/jim-bo/patina/pull/239), [#249](https://github.com/jim-bo/patina/pull/249) |
| 3. A public page with the evidence | Done | [#252](https://github.com/jim-bo/patina/pull/252) |
| 4. A person reviews the 60 slides without knowing the answers | Waiting for a person | [#281](https://github.com/jim-bo/patina/issues/281) |
| 5. Publish those slides on Hugging Face | After step 4, needs approval | [#292](https://github.com/jim-bo/patina/issues/292) |
| 6. A hidden set, built by someone who has not worked on the check | Waiting for people | [#290](https://github.com/jim-bo/patina/issues/290) |
| 7. Real marker on multiplex slides | Waiting for about five blank slides | [#291](https://github.com/jim-bo/patina/issues/291) |

## Rules

- Set the targets before anyone scores. For the hidden set the target is at
  most 1 of 360 slides with writing getting through the whole workflow.
- Test the whole workflow, people included, and not only the automatic check.
- Never commit or publish the hidden slides, their names or the answers.

## Later

Mix slides with made-up writing into an institution's routine batches, and
count how many come out the other end. This needs its privacy office to agree.
