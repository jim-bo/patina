# The Benchmarks page

**Being built.** Designed 2026-12-31, chosen by the owner the same day. How it works today:
[Benchmarks](../../docs/benchmarks.md).

Revised the same day after the owner tried it, and after two agents, as a pathologist and as a scientist, reviewed it.

The tests of Patina's methods are in [a manual page](../../docs/evidence.md) that is out of sight while someone
chooses a method. The page answers the question people arrive with, "How will it do on my images?", inside the app.

## Decided

- **It shows how the methods Patina adopted do in different settings.** It is not a contest with other programs, and it
  never says which method to use.
- **Its own place in the rail**, for every kind of image Patina opens, not only H&E. Where nothing was tested, it says so.
- **Technical terms.** The readers are pathologists and scientists: recall, precision, Dice, registration, serial sections.
- **Marks say how strong the evidence is,** in one colour. Green read as "passed".
- **Two tables:** by image type, and by organ and tumour, with one score per cell and signs for a small sample and for training overlap, possible (†) or confirmed (‡). Scores are compared only inside one image set,
  because other people marked the others.
- **Results on few patients show, with a sign (△).** Fewer than 15 patients, or 50 images or fewer from a set that names no patients.
- **The mark for the evidence follows from [the records](method-evidence.md).** Nobody picks it.
- **One file with all results**, made by `evidence/build.py` from the records, the nuclei scores and the files that the
  [alignment benchmark](registration-benchmark-v2.md) hands over. CI stops a change that leaves it out of date.
- **Pictures only from sets that allow it** (CC0, CC BY).
- **Signed-in people first.** Visitors of patina.bio would read the page as a public statement, so they get it when the owner
  says so.
- **What people add never changes a score** (step 5). It stands beside it, with its source.

## Steps

1. The results file and its check. *Built.*
2. The page to read, in the browser, on a laptop and a phone. *Built.*
3. One line beside the method, where it is chosen: how it did on this organ.
4. Try it on my images: mark the answer with the methods' results hidden, compare, and keep it as a check to run again.
   Nuclei first, then organs on CT, then alignment.
5. Add what you know: a published result with its DOI, or something a person has seen.

The Mac app gets each part after the browser. The owner decides after step 2 whether to go on.

## Open

- Scores still to come: alignment on real slides, CT by organ, and nuclei on immunostains and multiplex.
- Tools for agents to read the same results.
- No pathologist or radiologist has checked the page.
