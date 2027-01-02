# Ready for patient data

**Goal:** an institution can run Patina on a shared server with patient data,
with the technical safeguards HIPAA asks for.

**Status, 2026-12-27:** the first three steps are done, nothing in progress.
Radiology scans can't be de-identified yet.
Tasks: [milestone](https://github.com/jim-bo/patina/milestone/6).
A second plan covers the PHI check: [PHI testing](phi-testing.md).

Software is not HIPAA compliant by itself. Patina supplies technical
safeguards; the institution supplies the risk analysis, policies, agreements
and training. [PHI mode](../../docs/phi-mode.md#what-is-left-to-you) lists what
stays with the institution.

## Steps

Steps 1 to 3 are the minimum before patient data goes on a shared server. They
have not been tried with a real identity provider or HTTPS proxy.

| Step | Status | Work |
| --- | --- | --- |
| 1. [Access log](../../docs/access-log.md): who opened what, on the server and the desktop | Done | [#257](https://github.com/jim-bo/patina/pull/257), [#258](https://github.com/jim-bo/patina/pull/258) |
| 2. [Only approved AI](../../docs/ai-approval.md) sees slides that may hold patient data | Done | [#260](https://github.com/jim-bo/patina/pull/260), [#268](https://github.com/jim-bo/patina/pull/268) |
| 3. [PHI mode](../../docs/phi-mode.md): one setting that turns the protections on | Done | [#262](https://github.com/jim-bo/patina/pull/262) |
| 4. Log export and review | Export done, not tried with a monitoring system; administrator screens not agreed | [#257](https://github.com/jim-bo/patina/pull/257) |
| 5. Desktop protections | Signing waits for a certificate; idle lock, disk encryption check and clearing cached slides not agreed | [#284](https://github.com/jim-bo/patina/issues/284) |
| 6. Storage and recovery | Backup covers scans and de-identified copies; encrypted backups and a tested restore not agreed | [#268](https://github.com/jim-bo/patina/pull/268) |
| 7. Documents and checks for a security review | Not agreed | |
| 8. De-identified copies of radiology scans; today only slides have them | Put off by the owner until after the work on segmentation | [#604](https://github.com/jim-bo/patina/issues/604) |

## Next

- Decide which records of a deleted project to keep, and for how long
  ([#283](https://github.com/jim-bo/patina/issues/283)).
- Read every DICOM file of a folder in the PHI check, not the first 500
  ([#605](https://github.com/jim-bo/patina/issues/605)).
- Settle what signing off a slide claims: whether it "certifies" it as
  de-identified ([#574](https://github.com/jim-bo/patina/issues/574)).
- Sign the Mac app ([#284](https://github.com/jim-bo/patina/issues/284)), once
  there is a certificate.

## Undecided

- Whether to build to the proposed version of the HIPAA security rule, as the
  review suggested, and whether a restore within 72 hours is the target for
  step 6.

- Who runs the first server with patient data.
- Whether AI agents ever need to see identified slides.
- Which security questionnaire Patina would have to pass.
