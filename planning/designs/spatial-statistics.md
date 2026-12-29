# Spatial statistics

**Built 2026-12-29 ([#717](https://github.com/jim-bo/patina/issues/717)): one slide and a whole project. Open: the measures under "Left out".** How it works today: [Distances between cells](../../docs/spatial.md).

Papers on the tumour microenvironment ask how cells are arranged, not only how many there are. Before this, people exported Patina's cells and went on in squidpy or QuPath, and the numbers lost the record of how they were made.

## Decided

- **Three measures first:** distance to the nearest, neighbours against chance, and density in bands along a border. They answer the questions that most papers start with, and each is one number that a pathologist can check by eye.
- **Neighbours by distance, not by a mesh.** "Within 30 µm" can be said in a methods section. A Delaunay mesh joins cells across empty glass.
- **Chance in closed form.** squidpy deals the classes out at random a thousand times. The mean and the spread over all ways have a formula (join counts, Cliff and Ord 1981), so the result is exact, the same each time, and needs no wait.
- **Show the ratio, not z.** With 100,000 cells every z is huge. z is in the export, for comparing with squidpy.
- **No density without a known area.** Inside a border Patina has to know where cells were searched for, outside it also where the tissue is. Otherwise it gives counts and says why. A band over bare glass would look like a fall in density.
- **Curves are compared with dealt-out classes, not with an even field.** Tissue has parts, so against πr² nearly every class is clustered. Chance has a closed form for the curves too: join counts at each distance for K, and a hypergeometric count for G-cross. No simulation.
- **Border correction for Ripley's K.** It holds for a tissue outline of any shape, and a person can follow it: cells too near the edge are not asked. It needs the outline, and without one there is no K.
- **One number for a slide from the curves:** the mean of G-cross up to the chosen distance, and what chance gives.
- **Neighbourhood groups as papers make them:** the 10 nearest cells and k-means (Schürch and others, 2020), so that a methods section can cite it. A person picks the number of groups; Patina does not suggest a best one, because a good fit does not say that a group means something.
- **Groups can be found again.** A result keeps the mean mix of each group, and another slide is put into those. For a project they are learned on all slides, each counting the same, or a slide of many cells would decide alone.
- **The result stays with the cells** and says when they changed since. The export carries the model, thresholds, settings and version.
- **For a project, the same settings on each slide**, into the patient data beside the cell counts, so charts, filters and export were there already.
- **Rust, in the app's own process.** One new direct dependency, `rstar`, which was in the tree through `geo`. A million cells take about 8 seconds with bands and curves.

## Left out for now

- A name of one's own for each neighbourhood group.
- Reviewing the gates of every slide first, which #717 also asks for.
