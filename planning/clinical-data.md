# Patient and sample data

**Goal:** you can see, compare and search the patients of several studies, with
simple statistics, beside their slides and scans.

**Status, 2026-12-27:** all five steps are done, in the browser and the Mac
app. No specialist has checked the shared fields.
How it works today: [Patient and sample data](../docs/reference/clinical.md).
What the survey of public studies found: [the design](designs/clinical-data.md).
Protecting patient data is a plan of its own:
[Ready for patient data](patient-data/README.md).

## Decided

- **Basic statistics only:** charts, one survival curve, one plot of two
  numbers, and a table to save.
- **Studies stay comparable.** Published values are kept as they are, and a
  mapping to shared fields says what can be compared.
- **Published tables are read from their publisher.** Where that can't work and the
  licence allows it, a small dated copy is kept in the repository (decided
  2026-12-30).
- **A patient number alone never joins two tables.** Plain numbers repeat
  between studies.

## Steps

| Step | Status | Work |
| --- | --- | --- |
| 1. Survey what public studies publish | Done | |
| 2. Storage, import and shared fields, for people and agents | Done | [#608](https://github.com/jim-bo/patina/pull/608) |
| 3. Summary, patient list and patient page | Done | Browser [#613](https://github.com/jim-bo/patina/pull/613), Mac app [#618](https://github.com/jim-bo/patina/pull/618) |
| 4. Search and compare across projects | Done | [#621](https://github.com/jim-bo/patina/pull/621) |
| 5. Measured numbers beside the patients: features of outlines on CT, and cells on slides | Done | [#629](https://github.com/jim-bo/patina/pull/629), [#633](https://github.com/jim-bo/patina/pull/633), [#640](https://github.com/jim-bo/patina/pull/640) |

Tried on a public study of 80 patients with 3.9 million published nuclei: the
totals, survival curves and saved table matched independent counts.

The five HTAN studies in the catalog got their tables on 2026-12-27: all 69
patients with slides are in them.

## Next

- A clinician looks over the [shared fields](../docs/reference/clinical.md#where-the-files-are)
  and how published values were mapped to them.

## Not agreed

- Slide QC and tissue areas as numbers beside the patients.
- A record of which cells a person has checked.
