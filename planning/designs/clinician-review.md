# A simulated clinician review

**Report of 2026-12-28. The seven bugs it puts first are fixed; the others and the
missing features are in the backlog.**

**The reviewers were AI agents, not clinicians.** Twelve agents played eight
pathologists and four radiologists. They used the website, a phone-sized browser
and the desktop app with public images, and were told nothing about the plans or
the known problems. Their readings of tissue are not expert opinion, and many
points come from one reviewer. Use this as good questions for real pathologists
and radiologists.

## In short

None would report a case or score a trial with Patina. Most would use it now to
teach, to look at public slides, or to show a patient's scan and slide together.

- **They trusted the viewing.** They praised a scan beside a slide, alignment
  that refuses to state an error it cannot support, links that open the same
  field, and slides on a phone.
- **They did not trust the counting and measuring.** Three bugs can give a wrong
  count, or a wrong record of how it was made, without a warning.
- **The largest gap is the case:** the patient, the date, the question and the
  answer.

## Bugs

All 22 are filed, the seven below fixed in
[#742](https://github.com/jim-bo/patina/pull/742), [#681](https://github.com/jim-bo/patina/issues/681) to
[#702](https://github.com/jim-bo/patina/issues/702). The report puts these first,
because a reader could trust a wrong result or let a name out:
[#681](https://github.com/jim-bo/patina/issues/681),
[#682](https://github.com/jim-bo/patina/issues/682),
[#683](https://github.com/jim-bo/patina/issues/683),
[#685](https://github.com/jim-bo/patina/issues/685),
[#692](https://github.com/jim-bo/patina/issues/692),
[#693](https://github.com/jim-bo/patina/issues/693),
[#694](https://github.com/jim-bo/patina/issues/694).

## Missing features

In the report's order. All are filed in the backlog,
[#706](https://github.com/jim-bo/patina/issues/706) to [#720](https://github.com/jim-bo/patina/issues/720) and [#604](https://github.com/jim-bo/patina/issues/604);
none has been started.

1. Letters for left, right, front and back on scans.
2. The patient, date and order of scans.
3. Scoring forms and counters.
4. Two scans side by side, scrolling together, then PET over CT.
5. The published diagnosis beside a public slide, with a study mode.
6. One case to one outside colleague.
7. A page for the whole case.
8. Measuring scans on the desktop, with more than one line.
9. Adding slides and scans to a project from the browser.
10. Setting up a reader study by clicking.
11. Counts in a fixed area, such as mitoses per mm².
12. Spatial statistics with a record of the method.
13. Removing identity from scans, faces included
    ([#604](https://github.com/jim-bo/patina/issues/604)).
14. A map of the tissue you have not looked at yet.
15. Projects that are private at the start.
16. Response assessment over time.
