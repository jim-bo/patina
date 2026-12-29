# Cellular neighbourhoods

Which mixes of cells does this tissue have, and where? Patina puts the cells of a slide in groups by who their neighbours are: cells deep in the tumour, cells at its edge among immune cells, cells in stroma, and so on. Papers call such groups *cellular neighbourhoods*. It works on one slide or on every slide of a project with the same groups, and it needs no model and no download.

It works on any cells that have classes: from a detector that names them, from the [gates and phenotypes](multiplex.md) of a multiplex slide, from a [Xenium run](xenium.md), or imported. **The groups are only as good as those classes.** Look at some of the cells on the slide first.

## Group the cells of a slide

1. Open the slide and go to **Cells**. Open **Neighbourhoods** (in the Mac app it is under **Select and plot**).
2. Press **Group cells**. The cells get the colours of their groups, and a table says what is around the cells of each.
3. Try a few numbers of groups, and keep the one whose groups you can name.

| Setting | What it does | At first |
| --- | --- | --- |
| Nearest cells | How many cells are a cell's neighbourhood: itself and those with the nearest centres | 10 |
| Groups | How many groups to make, 2 to 12 | 6 |
| Cells to group | All cells, or only those inside the outlines of one annotation class. The others are not looked at, not even as neighbours | All cells |
| Which groups | New ones, or those of a slide that you grouped earlier. Shown once there are any | New |

Press the number of a group to select its cells. You can then [plot them or save them as a population](explore.md). Each cell's group is also a measurement, `Neighbourhood group`, in the cell table and the exports. Undo takes everything back.

Grouping takes a second or two for a million cells of four classes in the Mac app. More classes take longer, and so does a browser.

## What the groups mean

For each cell Patina counts the classes among its 10 nearest cells, itself among them. Cells with a similar mix go in one group (k-means on the share of each class). This is the method of [Schürch and others, 2020](https://doi.org/10.1016/j.cell.2020.07.005).

- **A group is not a cell type.** It says what is around a cell, not what the cell is. A lymphocyte deep in the tumour is in the tumour's group.
- **The name is a count, not a diagnosis.** "Tumor 78%, Stroma 14%" is what lies around the cells of the group on average. Whether that is the invasive front or a tertiary lymphoid structure is for a person to say, from the image.
- **The number of groups is your choice.** Patina makes as many as you ask for, whether or not the tissue has them. A finding that holds only with 7 groups, and not with 6 or 8, is weak.
- **Near is counted in cells, not in µm.** In dense tissue 10 cells lie close together, in loose tissue far apart, and at the edge of a hole across it. The result says how far they reach.
- **Group 1 has the most cells**, group 2 the next most. Without **Which groups**, group 1 of one slide is not group 1 of another.

If the cells, their classes or the outlines change later, the result says that it is out of date, and so does a file saved from it.

## Compare slides

Groups learned on two slides by themselves can't be compared. There are two ways to have the same ones:

- **On the next slide**, choose the earlier slide under **Which groups**. Patina learns nothing new there: each cell goes to the group whose mix is nearest to its own. The app remembers those of the last five slides until you close it.
- **On every slide of a project**, press **Group every slide…**. Have new groups learned on all slides together, where each slide counts the same, however many cells it has. Or take the groups of this slide.

The answer is a table of each group's share on each slide, side by side. **Show these groups on this slide** colours the open slide by them. The shares also go beside the [patient data](reference/clinical.md#cells-on-slides), one row for each slide, to chart, compare and export. Learning groups anew with the same settings replaces the table of the ones before, because they are other groups. The groups of each table are also offered under **Which groups** on each slide, for as long as the table is there. On a server this is a job that you can stop.

- **Look at the groups on several slides** before you compare patients. A kind of tissue that the first slide lacks still goes to the nearest of its groups, however far that is.
- **The classes must mean the same on every slide.** If one was gated by hand and another found by a model, the groups may only tell those two apart. A class that the groups were not learned with is named in the result.
- **Cells without a class make the other groups smaller.** Patina says so when they are a tenth of a slide's cells or more, and when the slides differ by ten points or more.
- A slide needs a case, which names its patient. Cases are set in the Mac app or by an agent on the server, not in the browser yet.

## With an AI agent

| To do | Mac app (`patina-desktop`) | Server (`patina-server`) |
| --- | --- | --- |
| Group the open slide | `spatial_group` | |
| Read the last result, also as CSV | `spatial_groups` | |
| Remove it | `spatial_remove_groups` | |
| Group every slide into the patient data | `clinical_count_cells` with `groups` | `count_cells` with `groups` |

Each result has a `model`. Give it to the next call as `like` to find the same groups again. For a project the answer has it as `groups`, and the table keeps it.

## Checked against other programs

| What | Against | On | Result |
| --- | --- | --- | --- |
| Which cells are around which | SciPy 1.18 | 1,260 made-up cells, and a public slide: 150,174 cells of the Xenium run `Xenium_V1_hLung_cancer_section` (10x Genomics, CC BY 4.0) in the publisher's 31 clusters | The same number of cells of each class around the cells, and the same number of different mixes |
| The groups | scikit-learn 1.10, the best of 20 starts | 1,260 made-up cells, 4 groups | The same groups; shares within 0.1 percentage points |
| The groups | The same | The public slide, 8 groups | As tight: the mean squared distance to the centre is 0.1% larger |

k-means has no single right answer on real tissue: another start can give other groups that fit nearly as well. Patina tries 16 starts, always the same ones, so the same cells give the same groups every time. Where a slide has more than 10,000 different mixes, it learns from a draw of 10,000 cells and then assigns every cell.

`scripts/spatial-reference.py` makes the references. This shows that the arithmetic is right. It doesn't show that a group means something for a patient, and no pathologist has checked this page.

## Limits

- **The edge of the tissue**, or of the outlines chosen under **Cells to group**: a cell there has its 10 nearest on one side only.
- **A section is flat.** Cells above and below it are not there.
- **Rare classes hardly count.** A class with 1 cell in 100 seldom changes a mix of 10. Ask about it with [distances](spatial.md) instead.

## Not yet

- A name of your own for each group.
- A [workflow](workflows.md) step, and a guided demo.
