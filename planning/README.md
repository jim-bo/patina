# Patina: the plan

Patina is an open cancer imaging platform: pathology slides and radiology
scans in one place, on the desktop, in the browser and on a server. People and
AI agents use the same tools. It is for research use only, not for diagnosis.

**Status, 2026-12-29:** the viewer, analysis, server and browser version are
built, and [patina.bio](https://patina.bio) is live. The latest
release is v0.2.1, and much of what is below is newer than it. The latest work
added methods for scans, patient and sample data, sharing, and spatial
transcriptomics. What these need most now is specialists to look at the results.

## Goals

| Goal | Finished when | Status | Next step |
| --- | --- | --- | --- |
| [Consistent, dependable UX](https://github.com/jim-bo/patina/milestone/8) | The [design rules](../docs/design.md) hold, and the standard flows are tested against them | Rules written down, and the standard flows tested against them in the app and the browser; most rules for agents are still to be built | Close the gaps the rules list, each of which has an issue once a test shows it |
| [Trustworthy alignment](alignment.md) | The stated error can be relied on, and hard pairs are handled or refused | Partly done, nothing in progress | Agree which of the steps left to take |
| [PHI testing](patient-data/phi-testing.md) | People who don't know the answers have scored the PHI check | Waiting for reviewers | [Blind review of 60 slides (#281)](https://github.com/jim-bo/patina/issues/281) |
| [Ready for patient data](patient-data/README.md) | The remaining gaps in the HIPAA review are closed | First three steps done, nothing in progress | [Decide what a deleted project leaves behind (#283)](https://github.com/jim-bo/patina/issues/283) |
| [Guided demos](../docs/guided-demos.md) | A new user can learn the main workflows inside the app | Ten demos: alignment, slide QC, PHI review and anatomy on CT; the first also runs in the browser on patina.bio | Choose which workflows get a demo next |
| [Slide QC and tissue maps](slide-qc-and-tissue.md) | Results have been compared with people's judgement | Built, waiting for reviewers | [Review of 96 slides (#280)](https://github.com/jim-bo/patina/issues/280) |
| [Scans and slides together](scans-and-slides.md) | You can move between a patient's CT and slide as one case | All three steps done, in the browser | [Decide whether the desktop app gets them too](scans-and-slides.md#not-agreed) |
| [Outlining anatomy on scans](scan-segmentation.md) | Organs and bones are outlined on a CT inside the app, as well as the original tool does it | It works on the open scan in the Mac app and the browser, and on every CT of a project on a server; a workflow has a person check the outlines before they are measured into the patient data | [Run it on a cluster](scan-segmentation.md#what-is-left-of-these-steps) |
| [Patient and sample data](clinical-data.md) | You can see, compare and search the patients of several studies, with simple statistics | The browser and the Mac app have a summary with survival, a patient list and a patient page, for slides and scans, in one project or across all of them. What was measured on scans, and the cells counted on slides, are charted, compared and exported beside them | [A clinician looks over the shared fields](clinical-data.md#next) |
| [Spatial transcriptomics](spatial-transcriptomics.md) | Public spatial data of cancer opens in Patina, with its genes on the tissue | The Mac app opens Xenium runs: cells coloured by a gene, and single transcripts. Tested on a section of 699,110 cells. The catalog has 80 public cancer datasets | To be chosen: [not agreed yet](spatial-transcriptomics.md#not-agreed) |
| [Google Cloud](google-cloud.md) | Patina runs on Google Cloud and costs little when idle | Design agreed and the first test passed; a whole server passed trials on Cloud Run with its records in Firestore, as one copy and as three; a script sets up a server for anyone to try, and ran once | [Settle what is left before real use](google-cloud.md#the-database) |
| [On premise](on-premise.md) | An institution can run all of Patina on its own hardware, GPUs included | One site runs with Docker Compose, signs people in through Keycloak, and can keep its records in PostgreSQL | [A GPU image](on-premise.md#steps) |
| [Working together](collaboration.md) | People share a project, talk on the slide and see whose work is whose, without an administrator's help | Sharing, replies, mentions, comparing two people's outlines, reading independently and following each other on a slide are built in the browser, and most of it in the Mac app | [The rest in the Mac app](collaboration.md#next) |
| [Shared clusters](shared-clusters.md) | A server run by IT submits Slurm jobs that belong to the person who asked | A plan only. From your own computer it works, over SSH | [Ask one site's IT](shared-clusters.md#what-to-ask-it) |

Work that belongs to no goal is in the
[backlog](https://github.com/jim-bo/patina/issues?q=is%3Aissue+is%3Aopen+no%3Amilestone).

## Waiting for a person

- **Someone to look at 60 slides** for writing, without knowing the answers
  ([#281](https://github.com/jim-bo/patina/issues/281)).
- **Two or three people who can judge H&E slides**, for slide QC
  ([#280](https://github.com/jim-bo/patina/issues/280)).
- **A pathologist and a radiologist** to look over the results: the cells found
  on slides and the types suggested for them, the anatomy outlined on CT and the shared clinical fields. No
  specialist has checked them in Patina. A
  [review by AI agents](designs/clinician-review.md) playing twelve of them found
  22 bugs and lists what to ask real ones.
- **One try of single sign-on from the Mac app**
  ([#299](https://github.com/jim-bo/patina/issues/299)).
- **An Apple Developer certificate**, to sign the Mac app
  ([#284](https://github.com/jim-bo/patina/issues/284)).
- **A trial run of 100 catalog slides** on a Linux server, before preparing the
  whole catalog for patina.bio ([#286](https://github.com/jim-bo/patina/issues/286)).
- **An IT department with a Slurm cluster**, to answer
  [six questions](shared-clusters.md#what-to-ask-it).

## Built so far

| Area | What there is |
| --- | --- |
| Viewer | Slides, multiplex images, and CT, MRI and PET series |
| Annotation and analysis | QuPath's tools and format, cell detection, [suggested cell types on H&E](../docs/analysis.md#the-types-kongnet-gives), tissue classes, gating, linked plots; [cells, gene counts and transcripts of Xenium runs](../docs/xenium.md); [anatomy on CT](../docs/anatomy.md) |
| Compare | Linked panes, automatic registration, overlay and lens |
| Projects and data | Local and server projects, and a catalog of public slides, scans and [Xenium runs of human cancers](../docs/xenium.md#runs-from-the-data-catalog) |
| Review | Reader studies, PHI review, figures, and six more [workflows](../docs/workflows.md#templates), slide QC among them |
| Server and browser | Accounts, groups, sharing, single sign-on, access log, DICOM archive, jobs on Slurm, also straight from the desktop app over SSH |
| Training networks | [Labelled tiles](../docs/training.md) from outlines, an example notebook in PyTorch, scores back on the slide, runs over several machines, encoders used in Patina |
| Testing | Checks chosen by what a change touches, full checks before a release, and the alignment and slide QC [benchmarks](../docs/testing.md), all spread over many machines |
| AI agents | Nearly every action is an MCP tool; notes; approval of AI connections |

The [README](../README.md) and the [manual](https://jim-bo.github.io/patina/)
describe these in full, and the [designs](designs/README.md) say why they are built
that way.

## Later, not scheduled

- Bulk import of whole studies. Agents can already register many slides.
- A built-in AI assistant.
- Search by meaning across slides, annotations and metadata.
- 3D volumes, and channel mixing on the server for weak devices.
- Other clouds and Kubernetes, after Google Cloud.

## How planning works here

- **This page** says where the project is going and where it stands. Keep it to
  about one screen of text around its tables.
- **A plan** in this folder covers one goal: why, what is done, what is next and
  what is undecided. One file is enough for most. A goal with several plans
  gets a folder whose `README.md` is the overview.
- **[Designs](designs/README.md)** keep the reasons and decisions behind each part,
  marked built, still open or archived. A design isn't finished until it is
  there, and an expired one moves to its archive.
- **[Issues](https://github.com/jim-bo/patina/issues)** hold the tasks, and
  [milestones](https://github.com/jim-bo/patina/milestones) group them by goal.
  Where a plan and an issue disagree about a task, the issue is right.
- **The [manual](../docs/README.md)** describes what exists, never what is
  planned.

A pull request that finishes a step updates the plan's steps, this page's
status and the date. "Not agreed" in a plan marks an idea the project owner
has not approved: don't start it or file it as an issue before asking.

This folder is public. Leave out patient data, private cases, people,
employers and server addresses.
