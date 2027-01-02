# Designs

The design behind each part of Patina: why it was built that way, what was
decided, what was turned down and what is still open. Each page is a short
version of a longer document. For how things work today, read the
[manual](../../docs/README.md). For what comes next, read [the plan](../README.md).

**Last checked: 2027-01-02.**

## Keeping this current

- **A design isn't finished until it is here.** The pull request that starts the
  work adds its page, or its row if a plan page already holds the design.
- **A pull request that builds, changes or drops a design updates its row** and
  the page's first line.
- **An expired design moves to [`archive/`](archive/)**, with a first line that
  says when and by what it was replaced. Expired means replaced, or no longer
  true. A design that was built and still describes Patina stays here.
- **Steps belong to a plan.** A design whose goal has no plan page of its own may carry
  its steps, and [the plan](../README.md) then links to it as that goal's page.
- **Write what lasts:** the reasons, the decisions and the numbers they rest on.
  Link to the manual and the plan instead of repeating them.
- **This folder is public.** Leave out what the
  [planning rules](../README.md#how-planning-works-here) leave out, and also
  accounts, costs, visitor numbers and answers to tests. A design that can't be
  shared is not listed.

"Original" is the full document with its pictures. It opens only for people it is
shared with, so nothing here depends on it.

## Built

| Design | Date | Left over | Original |
| --- | --- | --- | --- |
| [PHI review and blacked-out copies](phi-review.md) | 2026-12-14 | | [review](https://claude.ai/artifact/2ijPRN5PzZsHzxKFXienyS), [blackout](https://claude.ai/artifact/Y96LwLQA5uVovupW2pcZWi) |
| [The server's own pages, and the manual](server-pages.md) | 2026-12-14 | | [design](https://claude.ai/artifact/KPhq4nUQCUgH1Qn1NzmZHZ) |
| [The data catalog](data-catalog.md) | 2026-12-15 | | [design](https://claude.ai/artifact/V83k13FaGeBt6d9rTfuNQ5), [mock-ups](https://claude.ai/artifact/GoG2Z3Guv6dd6LiAokTmvR) |
| [Configurable workflows](workflows.md) | 2026-12-16 | Spectral unmixing, cycle registration, a template editor | [design](https://claude.ai/artifact/5tJJJdn4V1meSdofQNsNqE) |
| [patina.bio without sign-in](view-only-site.md) | 2026-12-17 | | [design](https://claude.ai/artifact/Kr6EPHZC6zHbguZwYJXrbU), [front page](https://claude.ai/artifact/EbSPnjsMpcZmWTB3AxGFdE) |
| [One MCP server that also drives the open window](viewer-relay.md) | 2026-12-18 | | [design](https://claude.ai/artifact/WVLRNLSKZy5djAJYjNkoiP) |
| Several genes at once on the cells of a Xenium run: [how it works](../../docs/xenium.md#several-genes-at-once). Chosen on 2026-12-28 over two genes side by side, and over only hiding Compare: one picture shows how genes relate, and works on a phone | 2026-12-28 | The same gene in two runs on one scale | |
| Zoomed-out cells coloured by a gene, each in its own shape and colour: [how it works](../../docs/xenium.md#what-the-colours-mean). Chosen on 2027-01-01 over the smooth map of averages it replaces, which looked blurry as soon as 10,000 cells were in view and had a colour scale of its own, and over a plain average of the cells that share a dot, which loses the few that have a rare gene | 2027-01-01 | A try on a section of several hundred thousand cells in the browser | |
| [Gene sets from papers](gene-sets.md) | 2027-01-01 | A specialist's check, sets of one's own | |
| [Agent notes](agent-notes.md) | 2026-12-18 | The built-in assistant | [design](https://claude.ai/artifact/4ahtVPCwWGNBAHMABd6qUn) |
| [The layers and classes panel](layers-panel.md) | 2026-12-18 | | [design](https://claude.ai/artifact/W1iAKz7b4HrY64fmNLzS1Q), [mock-ups](https://claude.ai/artifact/XgyrtaGUzkgtHtirA9dYvY) |
| [The web app: HTML around a Rust viewer](web-shell.md) | 2026-12-21 | | [trial](https://claude.ai/artifact/2MbvCPUepz1bhgNt2i7Sxp) |
| [Clean names for published datasets](clean-names.md) | 2026-12-22 | | [proposal](https://claude.ai/artifact/7c8a1oDC2ubQPejqbpfF2P) |
| [Clinical data for the catalog](clinical-data.md) | 2026-12-26 | A specialist's check | [survey](https://claude.ai/artifact/5N4gGkBXf4jPtNyKvZVK9C), [mock-up](https://claude.ai/artifact/PyUDmhURa373ntU5AesALq) |

## Still open

Some of each is built. The page says what is left.

| Design | Date | Open | Original |
| --- | --- | --- | --- |
| [Radiology and the DICOM archive](radiology.md) | 2026-12-19 | PACS, other planes, PET over CT, structured reports | [design](https://claude.ai/artifact/ViXTtZeeB9Vyu3kijcjiiL) |
| [Institutional storage and compute](storage-and-studies.md) | 2026-12-19 | Studies with approvals, more storage kinds, outside pipelines | [design](https://claude.ai/artifact/HP5REJBrdpniKK1LsMRYxj) |
| [One compute layer](compute.md) | 2026-12-22 | Launchers for more clouds and batch systems, more training recipes | [interface](https://claude.ai/artifact/PdPMXXwWks7fUHxhPUaHaE), [layer](https://claude.ai/artifact/1dkZbujcraDmxAsgYqXvtV) |
| [Outside methods](outside-methods.md) | 2026-12-28 | Cells and regions as results, containers and servers | [proposal](outside-methods-proposal.md) |
| [Several sets of cells on one slide](cell-sets.md) | 2026-12-28 | Cells from an outside method | |
| [More IHC and multiplex sets](ihc-multiplex-datasets.md) | 2027-01-01 | Licences of three sets, marker names, the sets not added yet | [report](https://claude.ai/artifact/XGoZJYBvZmpiXV7CRz7wXJ) |
| [Registration you can trust](registration.md) | 2026-12-22 | An error map, runs on the server, harder pairs | [plan](https://claude.ai/artifact/AnK8jDvhZ96gntXEhvxp5J) |
| [Registration benchmark v2](registration-benchmark-v2.md) | 2026-12-31 | Plan by setting, organ and cancer, with a 15-patient rule. Colon cancer (ANHIR) is the first real set with a measured error; breast (ACROBAT) shows only how often it aligns; HyReCo waits | |
| [Signing in on patina.bio](patina-bio-sign-in.md) | 2026-12-23 | Letting others than the owner in | [plan](https://claude.ai/artifact/PVa8dRnpQpjduWCyaMkDwD) |
| [Outlines, volumes and radiomics on scans](scan-outlines.md) | 2026-12-24 | Drawing across slices | [plan](https://claude.ai/artifact/QVQqGbhjsSaqBTwk314jAo) |
| [Finding a lesion on the next CT](lesion-follow-up.md) | 2027-01-01 | Outlining it there by a model, target lesions and their sum, a whole scan at once, the desktop app | |
| [All of HTAN's images and clinical data](htan-images.md) | 2026-12-27 | The General Commons, two formats | [plan](https://claude.ai/artifact/WuzdLBetbNBwe8S7iBqNbS) |
| [A simulated clinician review](clinician-review.md) | 2026-12-28 | 22 bugs, the seven worst fixed, and 16 missing features in the backlog | [report](https://claude.ai/artifact/Q7nuL85nRq9Q61MPYzDgHq) |
| [Slide-level prediction](slide-level-prediction.md) | 2026-12-29 | A cut-off that holds on new patients, the app | [plan](https://claude.ai/artifact/943Uz1x2aSiyrp8hvP4CgC) |
| [A record of how well each method works](method-evidence.md) | 2026-12-29 | Cancers without a score yet, slide alignment, cells on fluorescence | [assessment](https://claude.ai/artifact/Dou27Gn53Pvg9xRoE1RysN), [plan](https://claude.ai/artifact/8VEmF4bPEi3bzfVRDt7jtH) |
| [The Benchmarks page](benchmarks-page.md) | 2026-12-31 | Results beside the method, trying it on your own images, the Mac app | [mock-up](https://claude.ai/artifact/4HwgZpmcm7UxgUE5bdZEQP), [plan](https://claude.ai/artifact/9SSBz6BqS3NBzZVRMLj1TS) |
| [Spatial statistics](spatial-statistics.md) | 2026-12-29 | Naming groups, reviewing gates across a project | |
| [Quality checks for whole multiplex slides](mxif-slide-qc.md) | 2026-12-29 | A detector for folds and single markers (not agreed) | [plan](https://claude.ai/artifact/RJsjnHpuFd8F6yKFELcQSd) |
| [Cell types on H&E](cell-types-on-he.md) | 2026-12-28 | Correcting a cell's type, more of the authors' models, evening out stains, a pathologist's check, demos | |
| [Adoption gaps review](adoption-gaps.md) | 2026-12-28 | Review notes (not an agreed plan): major missing features for pathologists, scientists and method developers | |
| [Visium HD: cells and genes on the H&E](visium-hd.md) | 2026-12-30 | Agreed 2026-12-31. Steps 0 to 3 are built: a run folder, 13 catalog runs, three runs in the browser. Squares as a map by a gene (not agreed) | |

## Kept elsewhere in this repository

These designs were in git already, so they have no page here.

| Design | Status | Where it is | Original |
| --- | --- | --- | --- |
| Viewer layouts | Built | [mockups/viewer](../../mockups/viewer/README.md) | [mock-ups](https://claude.ai/artifact/Pty9PqHpoms7uwZCP4heAb) |
| Brand kit | Built | [brand](../../brand/README.md) | [guide](https://claude.ai/artifact/Q96rRFtssRVsYQDUv6Pg9k) |
| Screening slides for PHI with an agent | Built | [The PHI check](../../docs/phi.md) | [walkthrough](https://claude.ai/artifact/U42FfQipjTxqXNxfSvexLa) |
| Teaching the tissue classifier | Built | [Pixel classifier](../../docs/pixel-classifier.md) | [guide](https://claude.ai/artifact/FSMT6Vv7HKfBxTJJYnJ19F) |
| UX philosophy and its tests | Built, most agent rules open | [Design rules](../../docs/design.md), [testing](../../docs/testing.md#behaviour-files) | [philosophy](https://claude.ai/artifact/GDXT7hZih2kpc2KCe9jnf2) |
| Scans and slides as one viewer | Built in the browser | [Plan](../scans-and-slides.md) | [mock-up](https://claude.ai/artifact/MQmJ98jwevJCjXZzWuMBzZ) |
| Scan segmentation in Rust | Built | [Plan](../scan-segmentation.md) | [plan](https://claude.ai/artifact/SpnxnnaEcdADtCwAWFyMTD) |
| Sharing and working together | Built in the browser, most of it in the Mac app | [Plan](../collaboration.md) | [plan](https://claude.ai/artifact/EAUfsBxiAHzzCqJvhqTLRs) |
| Ready for patient data (HIPAA) | Still open | [Plan](../patient-data/README.md) | [review](https://claude.ai/artifact/WRo6oeqyq9rnh3JMv7Hbym) |
| Testing the PHI check | Still open | [Plan](../patient-data/phi-testing.md) | |
| Serverless Google Cloud | Still open | [Plan](../google-cloud.md) | [options](https://claude.ai/artifact/GfAfkYv9anyXJAmJe1XCV5) |

## Archived

| Design | Date | Replaced by | Original |
| --- | --- | --- | --- |
| [The first plan for Patina](archive/mvp-plan.md) | 2026-12-10 | [The plan](../README.md) | [plan](https://claude.ai/artifact/AARVAyohghtyB4PCsxbSYJ) |
| [A public demo server](archive/demo-server.md) | 2026-12-15 | [The view-only site](view-only-site.md) and [signing in](patina-bio-sign-in.md) | [plan](https://claude.ai/artifact/BnvGohLAu61NeWLbPkMDGB) |
| [Hosting on Google Cloud in stages](archive/google-cloud-hosting.md) | 2026-12-17 | [Google Cloud](../google-cloud.md) and [On premise](../on-premise.md) | [plan](https://claude.ai/artifact/Kr6EPHZC6zHbguZwYJXrbU) |
| [The navigation map](archive/navigation-map.md) | 2026-12-18 | [The viewer layout](../../docs/getting-around.md) and the [web shell](web-shell.md) | [map](https://claude.ai/artifact/1oqXdyK8Gcacn1jkZJdqAm) |
| [ORION in Patina, Viv and Minerva](archive/orion-benchmark.md) | 2026-12-19 | Nothing yet: the numbers are out of date | [benchmark](https://claude.ai/artifact/4G4HVkuyu5oa6MWF6pdkr7) |
| [Audits and rounds of fixes](archive/finished-rounds.md) | 2026-12-22 to 26 | [The issues](https://github.com/jim-bo/patina/issues) | [code](https://claude.ai/artifact/DXKKSP6jxBdRy916VRe7oU), [milestones](https://claude.ai/artifact/1hz8M8iGtdCmoNu9zmEJTv), [parallel fixes](https://claude.ai/artifact/BP37nuA6qJmDiR5JUYnGX2), [UX](https://claude.ai/artifact/Mv2pq1Dv924ux3eLCfE489), [wording](https://claude.ai/artifact/N76NE3Nh9CderqfxnF1XgE), [clinical brief](https://claude.ai/artifact/VnoPk8N1j9ekZCfyz3V77D) |
