# Cell types on H&E

**Built, except the parts listed as open.** Designed 2026-12-28.
How it works today: [Cell detection and measurements](../../docs/analysis.md#the-types-kongnet-gives).

StarDist finds nuclei on H&E but doesn't say what they are. This adds a published
network that does both, as one more model in **Detect cells**.

## Decided

- **KongNet, trained on PanNuke** ([Lv et al. 2026](https://doi.org/10.1016/j.media.2026.104233)).
  Its weights are open to download, it is made for nuclei on H&E, and it is built from
  parts that are practical to write in Rust. It gives five types: Neoplastic,
  Inflammatory, Connective, Dead and Epithelial.
- **The licence is CC BY-NC-SA 4.0, for non-commercial use.** Patina doesn't host the
  file. It is downloaded from the authors, with a fixed address and checksum, and its
  licence is shown before the download and kept with each run.
- **A cell detector, not a new kind of result.** Whatever works on detected cells works on
  these too: measurements, classes, Undo, the server, workflows, patient tables, export.
- **The authors' type names, unchanged.** "Neoplastic" isn't renamed "Tumor": it
  is the model's label, and it doesn't say malignant.
- **StarDist stays the default.** KongNet is slower, its types depend on the tissue and
  the stain, and its licence is narrower. It runs only when someone picks it.
- **The probability of every type is kept** as a measurement, so doubtful
  types can be found.
- **A tile is cut at the edge of the slide, not mirrored.** With mirroring, a nucleus and its
  reflection merged into one, and nuclei at the edge were lost.
- **In Rust, with no new library.** Matrix multiplication written for the CT networks is
  now shared by both.

## Turned down

- **Running the authors' Python beside Patina**: it needs PyTorch on every computer.
- **Correcting types with rules of our own** before anyone has measured that they help.

## Open

- **Correcting the type of a cell, or of the cells in an outline.** An independent try-out
  found this the largest gap: the app says to check the types, and offers no way to
  record the check.
- **The authors' other weights** for colon (six types), melanoma, and mitoses. Each is one more
  entry in the catalogue if its output is read the same way.
- **Evening out the stain** between laboratories, which may help where the types are poor.
- **A check by a pathologist** on slides that are neither PanNuke nor PUMA.
- **Guided demos**: one where it goes well, one where it goes wrong.
