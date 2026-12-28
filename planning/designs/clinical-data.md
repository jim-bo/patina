# Clinical data for the catalog: what a survey found

**Built.** Survey and mock-up of 2026-12-26. The steps are in the plan:
[Patient and sample data](../clinical-data.md).
How it works today: [the manual](../../docs/reference/clinical.md).
This page keeps the findings behind the shared fields.

## What is published

Of the 173 studies then in the catalog, 134 had clinical data that matched our
patients, and 82 had enough for a useful patient page. The Genomic Data Commons,
the Imaging Data Commons and The Cancer Imaging Archive are the best sources.

| Shared field | Studies where half the patients have it, of 134 |
| --- | --- |
| Age | 106 |
| Sex | 105 |
| Diagnosis | 101 |
| Stage | 71 |
| Vital status and time | 64 |
| Treatment | 59 |
| Recurrence, and time to it | 48 |
| Grade | 47 |

No pathologist or radiologist has checked the list.

## Traps to remember when adding a study

- **Clinical and pathologic stage mix.** Show the basis next to the stage.
- **Some tumours were staged after treatment** (ypT). Don't compare those with
  pT.
- **The edition of the staging system is often missing**, and TCGA spans the 1st
  to the 7th.
- **Impossible values exist**, such as T5. They stay visible as published, and
  out of the shared search.
- **Codes look like values:** one study writes MX as -1.
- **Blanks look like answers:** a dash for "chemotherapy before surgery" means
  not stated, not no.
- **Placeholders look like data:** ages of 000Y, or the same follow-up for every
  patient.
- **A link between a paper's patients and the images can be a guess.** Join only
  on an id the publisher gives.
- **Race and ethnicity** come in lists that do not line up. They are shown as
  published, and left out of the shared search.
