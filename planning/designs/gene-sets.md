# Gene sets from papers

**Built on 2027-01-01.** [How to use them](../../docs/xenium.md#gene-sets-from-papers) ·
[the files](../../docs/reference/gene-sets.md)

## Why

A multiplex slide opens with groups of markers that someone chose. A spatial run opened with a search field
and the genes that are found most, which are seldom the ones that tell something. The owner asked for ready sets,
best those that the dataset's own paper highlights.

## Decided

- **From papers only, with the link.** A set says what its genes stand for and where that is from. Patina makes up none.
- **Files in the catalog**, like the [clean names](clean-names.md) of multiplex channels: one for each study,
  built in, and approved by merging.
- **Five genes at most**, as many as can be shown together. The colours go to the genes that the panel has, in the set's
  order, as the first colours are the easiest to tell apart.
- **Honest about what is missing.** Panels differ. A gene that is not on the panel is named, and a set is not offered
  when it lost most of its genes, or all genes of something in its name. The first outside try showed why: a set on vessels and
  immune cells had no gene of vessels left, and its pink macrophages read as vessels.
- **Whose findings they are is always said**: this run's paper, another study of the same cancer, or a study of
  another tissue. Most of 10x Genomics' example runs have no paper, and they are the ones on patina.bio, so sets from
  other studies matter there.
- **Showing a set is showing its genes.** It goes through the same command as any genes, so Undo, links and agents
  work without anything new.

- **A run without sets says so** (2027-01-01). The owner opened the melanoma run, found nothing where the sets had been
  on other runs, and took them for lost. Its panel of 282 genes lacks most genes of every set that was offered there. Runs of
  related cancers now share sets, and where none fits, the panel says why.

- **Papers from outside the catalog where it has none** (2027-01-01, the owner's idea). Many datasets have no paper yet, so
  cancers such as prostate had only sets of immune cells. Sets from other papers fill in, each with its link, and a study
  of tissue without cancer says so in its heading.

## Turned down

- **Scores** (the mean of many genes in each cell). They need normalised counts to be fair, and Patina shows
  the counts as the instrument gave them.
- **Pathway collections** such as MSigDB. They have tens to hundreds of genes, which no one can see at once, and most are
  not on a panel of 300.

## Open

- A set for cervical cancer, large cell neuroendocrine carcinoma and schwannoma.
- A pathologist's or biologist's check of the choices.
- Sets that people save for themselves.
- Sets for mouse runs.
