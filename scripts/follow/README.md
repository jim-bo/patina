# Is a finding found on the next CT?

Checks [Find it on another CT](../../docs/follow-up.md) on lesions that
radiologists followed: 49 pairs of the same lesion on two consecutive CTs, from
12 patients (`pairs.csv`).

The scans are [Rojas-Pizarro 2026](https://doi.org/10.5281/zenodo.17788162)
(CC BY 4.0, 4.7 GB). `pairs.csv` names the files and the numbers of the lesions
in their masks. Pairs were made from the names the set gives its target lesions
across dates.

```sh
cargo build --release -p patina-anatomy --example follow
pip install SimpleITK numpy pandas scipy
python3 scripts/follow/check.py final-formatted/images WORK_FOLDER
```

It takes about two minutes on 4 processors and 10 GB in the work folder. It
prints:

- **same**: how far the place is from the middle of the lesion, whether the
  lesion is on the slice proposed, whether it is the nearest lesion there, and
  whether its middle lies in the circle that is drawn;
- **cut off**: the later scan cut so that it ends 25 mm or more before the
  lesion, which must be refused;
- **someone else**: the later scan of another patient, same region and other
  region. These should be refused, but nothing promises it.
