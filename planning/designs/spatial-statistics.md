# Spatial statistics

**Built 2026-12-29 ([#717](https://github.com/jim-bo/patina/issues/717)): one slide and a whole project. Open: the measures under "Left out".** How it works today: [Distances between cells](../../docs/spatial.md).

Papers on the tumour microenvironment ask how cells are arranged, not only how many there are. Before this, people exported Patina's cells and went on in squidpy or QuPath, and the numbers lost the record of how they were made.

## Decided

- **Three measures first:** distance to the nearest, neighbours against chance, and density in bands along a border. They answer the questions that most papers start with, and each is one number that a pathologist can check by eye.
- **Neighbours by distance, not by a mesh.** "Within 30 µm" can be said in a methods section. A Delaunay mesh joins cells across empty glass.
- **Chance in closed form.** squidpy deals the classes out at random a thousand times. The mean and the spread over all ways have a formula (join counts, Cliff and Ord 1981), so the result is exact, the same each time, and needs no wait.
- **Show the ratio, not z.** With 100,000 cells every z is huge. z is in the export, for comparing with squidpy.
- **No density without a known area.** Inside a border Patina has to know where cells were searched for, outside it also where the tissue is. Otherwise it gives counts and says why. A band over bare glass would look like a fall in density.
- **The result stays with the cells** and says when they changed since. The export carries the model, thresholds, settings and version.
- **For a project, the same settings on each slide**, into the patient data beside the cell counts, so charts, filters and export were there already.
- **Rust, in the app's own process.** One new direct dependency, `rstar`, which was in the tree through `geo`. A million cells take about 4 seconds with bands.

## Left out for now

- Ripley's K, G-cross and co-occurrence: curves over distance need plots and an edge correction to be read rightly.
- Grouping cells by neighbourhood: a clustering whose groups someone has to name.
- Reviewing the gates of every slide first, which #717 also asks for.
