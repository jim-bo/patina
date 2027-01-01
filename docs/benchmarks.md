# Benchmarks

**Benchmarks**, in the rail of the browser version, shows how the methods in Patina score against reference
annotations, by image type, organ and tumour type, and what has not been evaluated. It is read-only for now.

- **Choose an image type.** Each task gives its main scores and how strong the evidence is.
- **Open a task** for all its scores, example images where there are any, and its limitations.
- **Summary** has two tables: the evidence by image type, and nucleus detection and classification by organ and tumour.
  Compare organs only within one dataset, because annotation protocols differ.

The marks give the level of evidence, not how well a method did:

| Mark | Meaning |
| --- | --- |
| Independent test set | Scored against a reference standard, on images not used for training or tuning |
| Possible training overlap | Scored, but the method may have been trained on these images or patients |
| Preliminary | Few images, or synthetic test cases only |
| Software check only | Output matches reference software. Accuracy on tissue or patients not evaluated |
| Not evaluated | No comparison with a reference standard yet |
| No method yet | Patina can show such images, and has no method for them |

In the table by organ, **△** is a small sample (under 15 patients, or up to 50 images without patient IDs) and **†** is
possible training overlap: a set that the method learned from doesn't name its patients, so nobody can rule out that some are the
same. **‡** is confirmed: the method learned from images of the same fields. Either can make a score too high.

| Score | What it is |
| --- | --- |
| Recall | Share of the annotated nuclei (or area) that was found. Also called sensitivity |
| Precision | Share of what was found that is right. Also called positive predictive value |
| F1 | Recall and precision in one number, from 0 to 1 |
| Dice | Overlap of two outlines, from 0 to 1 |
| AUROC | How well a score separates two groups of patients: 0.5 is chance, 1 is perfect |

No pathologist or radiologist has reviewed these results. They are for research use only, not for diagnosis.

It needs an account: visitors of patina.bio don't see it yet, and the Mac app doesn't have it yet. The same tests are in
[How well each method works](evidence.md), for everyone. [How the page is made](https://github.com/jim-bo/patina/blob/main/evidence/README.md#the-benchmarks-page).
