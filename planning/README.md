# Patina: the plan

Patina is an open cancer imaging platform: pathology slides and radiology
scans in one place, on the desktop, in the browser and on a server. People and
AI agents use the same tools. It is for research use only, not for diagnosis.

**Status, 2027-01-02:** the viewer, analysis, server and browser version are
built, and [patina.bio](https://patina.bio) is live. The latest release is
v0.2.6 (2026-12-30). The last week added a record of how well each method
works with a Benchmarks page, methods from outside Patina, Visium HD runs, and
finding a lesion again on the next CT. No pathologist or radiologist has
checked any result yet, and that holds back more goals than anything else.

## Goals

A goal's name links to its plan. Where a goal has no plan page, the link is to
the design that carries its steps.

### Viewing and data

| Goal | Finished when | Status | Next step |
| --- | --- | --- | --- |
| [Spatial transcriptomics](spatial-transcriptomics.md) | Public spatial data of cancer opens in Patina, with its genes on the tissue | Xenium runs open in the Mac app and a few in the browser; 80 public datasets are in the catalog. Visium HD, agreed 2026-12-31, opens with its cells and genes on the H&E, with 13 catalog runs and three in the browser | [Finish Visium HD](designs/visium-hd.md#steps); what follows is not agreed |
| [The data catalog](designs/data-catalog.md) | The public images of cancer that can be opened are listed, with their labels and clinical data | Slides, scans and spatial runs, with published outlines and patient tables. Added last: [HTAN's images](designs/htan-images.md) and [11 IHC and multiplex sets](designs/ihc-multiplex-datasets.md) | Licences and marker names of the new sets ([tasks](https://github.com/jim-bo/patina/milestone/9)) |
| [Working together](collaboration.md) | People share a project, talk on the slide and see whose work is whose, without an administrator's help | Built in the browser, and most of it in the Mac app. Tested with made-up accounts only | [The rest in the Mac app](collaboration.md#next) |

### Methods and their evidence

| Goal | Finished when | Status | Next step |
| --- | --- | --- | --- |
| [A record of how well each method works](designs/method-evidence.md) | Each method states how well it works, on which images, and people can check it on their own | Records for every method, scores by organ and cancer, and a [Benchmarks page](designs/benchmarks-page.md) in the browser (steps 1 and 2 of 5) | The owner decides whether the page goes on to step 3 ([tasks](https://github.com/jim-bo/patina/milestone/10)) |
| [Trustworthy alignment](alignment.md) | The stated error can be relied on, and hard pairs are handled or refused | Honest on the first benchmark. On real neighbouring sections the stated limit is too low ([#1181](https://github.com/jim-bo/patina/issues/1181)) | Fix that and two faults on real slides, and finish the [second benchmark](designs/registration-benchmark-v2.md) |
| [Slide QC and tissue maps](slide-qc-and-tissue.md) | Results have been compared with people's judgement | Built, waiting for reviewers. [Checks for whole multiplex slides](designs/mxif-slide-qc.md) are built too | [Review of 96 slides (#280)](https://github.com/jim-bo/patina/issues/280) |
| [Outlining anatomy on scans](scan-segmentation.md) | Organs and bones are outlined on a CT inside the app, as well as the original tool does it | All seven steps done: the Mac app, the browser, and every CT of a project on a server | [Run it on a cluster](scan-segmentation.md#what-is-left-of-these-steps) |
| [Finding a lesion on the next CT](designs/lesion-follow-up.md) | A lesion can be followed over a patient's scans, with its sizes | A lesion's place is proposed on the next CT, in the browser and the desktop app, and a person settles it | Not agreed: target lesions and their sum ([#720](https://github.com/jim-bo/patina/issues/720)) |
| [Cells: types on H&E](designs/cell-types-on-he.md) and [spatial statistics](designs/spatial-statistics.md) | What the cells are, and how they are arranged, can be measured and checked | Both built, for one slide and a whole project | A way to correct a cell's type; naming neighbourhood groups |
| [Outside methods](designs/outside-methods.md) | Someone else's program runs on a slide, with results people can check and undo | A local runner, prediction layers and runs over many slides are built in the desktop app | Cells and regions as results; containers and servers |
| [Slide-level prediction](designs/slide-level-prediction.md) | An outcome is learned from many slides, with a test that can be believed | Steps 1 to 3 done, on the command line. The cut-off can fail at a new site ([#857](https://github.com/jim-bo/patina/issues/857)) | Not agreed: steps 4 to 6, the app first |

### Running Patina

| Goal | Finished when | Status | Next step |
| --- | --- | --- | --- |
| [patina.bio](designs/view-only-site.md) | Anyone can look, and people who sign in keep projects of their own | Live for looking. [Signing in](designs/patina-bio-sign-in.md) works for the owner only | The owner decides when others are let in |
| [Google Cloud](google-cloud.md) | Patina runs on Google Cloud and costs little when idle | A whole server passed trials on Cloud Run with its records in Firestore, as one copy and as three; a script sets one up for anyone to try | [Settle what is left before real use](google-cloud.md#the-database) |
| [On premise](on-premise.md) | An institution can run all of Patina on its own hardware, GPUs included | One site runs with Docker Compose, signs people in through Keycloak, and can keep its records in PostgreSQL | [A GPU image](on-premise.md#steps) |
| [Shared clusters](shared-clusters.md) | A server run by IT submits Slurm jobs that belong to the person who asked | A plan only. From your own computer it works, over SSH | [Ask one site's IT](shared-clusters.md#what-to-ask-it) |

### Trust

| Goal | Finished when | Status | Next step |
| --- | --- | --- | --- |
| Specialist review (proposed as a goal, not agreed) | A pathologist and a radiologist have looked at what Patina shows and measures, and their findings are filed | Nothing arranged. A [review by AI agents](designs/clinician-review.md) playing twelve specialists lists what to ask real ones | Agree a fixed set to show each of them, about an hour's work |
| [Consistent, dependable UX](https://github.com/jim-bo/patina/milestone/8) | The [design rules](../docs/design.md) hold, and the standard flows are tested against them | Rules written down, and the standard flows tested in the app and the browser; most rules for agents are still to be built | Close the gaps the rules list |
| [PHI testing](patient-data/phi-testing.md) | People who don't know the answers have scored the PHI check | Waiting for reviewers | [Blind review of 60 slides (#281)](https://github.com/jim-bo/patina/issues/281) |
| [Ready for patient data](patient-data/README.md) | The remaining gaps in the HIPAA review are closed | First three steps done, nothing in progress | Two decisions: [#283](https://github.com/jim-bo/patina/issues/283) and [#574](https://github.com/jim-bo/patina/issues/574) |
| [Guided demos](../docs/guided-demos.md) | A new user can learn the main workflows inside the app | Ten demos; eight methods have a manual page and no demo | Choose which workflows get a demo next |

### Finished

- [Scans and slides together](scans-and-slides.md): all three steps, in the
  browser. Open: whether the desktop app gets them too.
- [Patient and sample data](clinical-data.md): all five steps, in the browser and
  the Mac app. Open: a clinician's look at the shared fields.

Work that belongs to no goal is in the
[backlog](https://github.com/jim-bo/patina/issues?q=is%3Aissue+is%3Aopen+no%3Amilestone).

## Decisions waiting for the owner

Work stops at each of these until the owner answers. A plan's "Not agreed"
section holds the detail.

| Decision | Where |
| --- | --- |
| Whether the Benchmarks page goes on to step 3, a line beside each method | [Benchmarks page](designs/benchmarks-page.md#steps) |
| Which alignment steps follow the current fixes: an error map, runs on a server, harder pairs | [Alignment](alignment.md#not-agreed) |
| Steps 4 to 6 of slide-level prediction | [Slide-level prediction](designs/slide-level-prediction.md#steps) |
| What follows Visium HD: squares as a map, Visium spots, CosMx or MERSCOPE | [Spatial transcriptomics](spatial-transcriptomics.md#not-agreed) |
| Target lesions and their sum over time | [#720](https://github.com/jim-bo/patina/issues/720) |
| Whether the desktop app gets scans and slides as one case | [Scans and slides](scans-and-slides.md#not-agreed) |
| What a deleted project leaves behind | [#283](https://github.com/jim-bo/patina/issues/283) |
| Whether signing off "certifies" a slide as de-identified | [#574](https://github.com/jim-bo/patina/issues/574) |
| When people other than the owner may sign in on patina.bio | [Signing in](designs/patina-bio-sign-in.md#left) |
| Whether a full repeat of a published training recipe is planned | [Compute](designs/compute.md#decided) |
| Studies as the governed unit, and the other open points of institutional storage | [Storage and studies](designs/storage-and-studies.md#open-not-agreed) |
| Whether specialist review becomes a goal, and what to show | This page, under Trust |

## A proposed order

Not agreed. It follows what the plans themselves argue.

1. **Now:** finish what is started (alignment on real pairs, Visium HD, the open
   bugs), answer the decisions above, and arrange specialist review.
2. **Next:** sign the Mac app and settle a Windows build; take methods towards a
   number a report can use, each starting with a test on open data; open
   sign-in on patina.bio to others.
3. **Later:** shared clusters, a GPU image, more clouds, and the list under
   "Later, not scheduled".

## Waiting for a person

- **Someone to look at 60 slides** for writing, without knowing the answers
  ([#281](https://github.com/jim-bo/patina/issues/281)).
- **Two or three people who can judge H&E slides**, for slide QC
  ([#280](https://github.com/jim-bo/patina/issues/280)).
- **A pathologist and a radiologist** to look over the results: the cells found
  on slides and the types suggested for them, the anatomy outlined on CT, the
  shared clinical fields, the gene sets and the Benchmarks page. No specialist
  has checked them in Patina.
- **One try of single sign-on from the Mac app**
  ([#299](https://github.com/jim-bo/patina/issues/299)).
- **An Apple Developer certificate**, to sign the Mac app
  ([#284](https://github.com/jim-bo/patina/issues/284)).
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

- **This page** says where the project is going and where it stands. Keep each
  row to a line or two, and the detail in the plans.
- **A plan** in this folder covers one goal: why, what is done, what is next and
  what is undecided. One file is enough for most. A goal with several plans
  gets a folder whose `README.md` is the overview. A small goal may keep its
  steps on its design page instead.
- **[Designs](designs/README.md)** keep the reasons and decisions behind each part,
  marked built, still open or archived. A design isn't finished until it is
  there, and an expired one moves to its archive.
- **[Issues](https://github.com/jim-bo/patina/issues)** hold the tasks, and
  [milestones](https://github.com/jim-bo/patina/milestones) group them by goal.
  Where a plan and an issue disagree about a task, the issue is right.
- **The [manual](../docs/README.md)** describes what exists, never what is
  planned.

A pull request that finishes a step updates the plan's steps, this page's
status and the date. One that settles or raises a decision for the owner
updates "Decisions waiting for the owner". "Not agreed" in a plan marks an idea the project owner
has not approved: don't start it or file it as an issue before asking.

This folder is public. Leave out patient data, private cases, people,
employers and server addresses.
