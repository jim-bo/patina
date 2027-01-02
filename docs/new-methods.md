# Adding a method

A method is anything that works out a result from a slide or a scan: finding cells, outlining organs, measuring a tumour. It often starts as a command line tool or a script. **It is not finished until people can use it in the app**, and this page says what that takes.

## What "finished" means

| | A method is finished when |
| --- | --- |
| 1. In the app | A button or menu item starts it on the open slide or scan. It shows its progress and can be cancelled. |
| 2. Results | They are kept with the slide or scan and say that a model or program made them and that nobody has checked them. One Undo takes them back. |
| 3. Agents | An AI agent can run it with the same choices and read the results, over MCP. |
| 4. Many at once | It runs on a server or a cluster, for a whole folder or project. |
| 5. Workflow | It is a step in a [workflow](workflows.md), in which a person checks the results. |
| 6. Numbers | What it measures can go into the tables of [patients and samples](reference/clinical.md), to compare and export. |
| 7. Proof | It is tested against a reference, and the manual says how close it comes and where it fails. It has [a record](https://github.com/jim-bo/patina/blob/main/evidence/README.md), which puts it on the page [How well each method works](evidence.md). |
| 8. Teaching | It has a page in the manual and [guided demos](guided-demos.md): one where it goes well, one where it goes wrong or is refused. |

A method can arrive in several pull requests. The one that adds it also adds a column to the table below, and each later one updates it. Where a row makes no sense for a method, say why instead of leaving it empty.

**Write the record even when nothing is tested yet.** It then says "Not tested", which tells people more than silence does. Later tests, good or bad, are added to it.

**Say where it runs, too.** The pull request that adds a method gives it a row in [Which processors and graphics cards each method runs on](where-methods-run.md): the processor, NVIDIA GPUs and Mac GPUs, each tested, untried or not possible.

## Where each method stands

| | Cell detection | Cell types on H&E | Outlining anatomy on CT | Features of an outline on CT | Predicting an outcome from slides | Quality checks for multiplex slides | Outside methods | Distances between cells | Neighbourhoods of cells | Finding a lesion on the next CT |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1. In the app | Yes | Yes, a model in **Detect cells** | Mac app and browser | Mac app and browser | Not yet: command line only | Mac app and browser. In the browser as a workflow, set up on the project's page | Desktop app | Yes. No progress or cancel on one slide: a million cells take about 8 seconds | Yes. No progress or cancel on one slide: a million cells take a second or two | Yes, in the browser and the desktop app, for scans in a server project |
| 2. Results | Yes | Yes; each run says that nobody has checked the types. A single cell's type can't be corrected yet | Yes; no Undo on a server, where a new run or **Remove…** replaces it | Yes; no Undo for a run on a server, whose table can be removed | A report and a table of scores; no Undo | Yes; no Undo yet, as for slide QC: a new run replaces the outlines | Yes | Yes | Yes | Kept on the finding, in dashes, until a person outlines it, confirms it or takes it off. No Undo: taking it off is one click |
| 3. Agents | Yes | Yes | Yes | Yes | Not yet | Yes | Yes, once a person has allowed the method | Yes | Yes | Yes |
| 4. Many at once | Server and cluster | Server and cluster | A whole project on a server; not yet on a cluster | A whole project on a server; not yet on a cluster | A whole study; not yet on a server or cluster | A whole project, on a server or in the Mac app; the step can run on a cluster | [The slides of a project](outside-methods.md#run-one-on-many-slides), one after another, in the desktop app | A whole project, on a server or in the Mac app; not on a cluster, where detection is the slow part | A whole project, on a server or in the Mac app; not on a cluster | Not yet: one finding at a time. On a server, not on a cluster |
| 5. Workflow | Yes | [Yes](workflows.md): the detector is a setting | [Yes, on a server](workflows.md#organ-volumes-and-features-ct) | [Yes, on a server](workflows.md#organ-volumes-and-features-ct) | Not yet | [Yes, two](multiplex-qc.md), one of them a lab's own test | Not yet | Not yet | Not yet | Not yet |
| 6. Numbers | [A row for each slide](reference/clinical.md#cells-on-slides) in the patient tables: cells, share of each class, cells per mm² | The same row as cell detection, with the share of each type | A CSV file for each scan | A table for each structure in a project on a server, charted and exported with the patients; a CSV file in the Mac app | A CSV file with a row for each patient | The shares are kept with each slide as pairs; not yet in the patient tables | After a run on many slides, [a row for each slide](outside-methods.md#run-one-on-many-slides) in the project's results and the patient tables. After a run on one slide, only with the layer | [A row for each slide](spatial.md#every-slide-of-a-project), a table for each set of settings; a CSV file for one slide | [A row for each slide](neighbourhoods.md#compare-slides) with the share of each group; a CSV file for one slide | None: it marks a place and measures nothing |
| 7. Proof | [Tested](analysis.md) | [Against PyTorch and TIAToolbox](analysis.md#does-kongnet-match-the-original), and [nuclei people labelled](analysis.md#the-types-kongnet-gives); not yet by a pathologist on other slides | [Against nnU-Net](anatomy.md#how-close-it-is-to-the-original) and [outlines people checked](anatomy.md#how-close-it-is-to-outlines-people-checked) | [Against the IBSI reference](features.md#how-it-is-checked) | [Against PyTorch](slide-prediction.md#how-it-is-checked) and [on real slides](slide-prediction.md#a-study-on-real-slides), where its cut-off can fail at a new site | [On drawn faults on ten public slides](multiplex-qc.md#how-well-it-works); no specialist has judged them | Up to each method. [One, on two slides](outside-methods.md#how-well-the-lymph-node-method-does) | [Against squidpy, spatstat, SciPy and shapely](spatial.md#checked-against-other-programs), also on a public slide | [Against scikit-learn and SciPy](neighbourhoods.md#checked-against-other-programs), also on a public slide | [On 49 lesions radiologists followed](follow-up.md#how-well-it-works), 12 patients; not on lesions that vanished |
| 8. Teaching | Manual page; no guided demo | Manual page; no guided demo | Yes | Manual page; no guided demo | Manual page; no guided demo | Yes, one demo with a slide that passes and one that is sent back | Manual page; no guided demo | Manual page; no guided demo | Manual page; no guided demo | Manual page; no guided demo |

[Extending Patina](https://github.com/jim-bo/patina/blob/main/EXTENDING.md) shows how to write the command that puts a method in the menus and gives it to agents.

A method written in Python, or in anything else that runs from a command line, doesn't have to become part of Patina: see [Outside methods](outside-methods.md).
