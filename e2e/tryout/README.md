# Agent reviews: someone who didn't build it tries it

Before a feature that people see is called done, an agent that didn't build it
tries it, where people will use it. Checks tell whether it works as we meant. This
tells whether someone who arrives with a question gets an answer they can trust.
Both reviews of the Xenium runs found faults that every check had passed
([first](https://github.com/jim-bo/patina/pull/673#issuecomment-8151876385),
[second](https://github.com/jim-bo/patina/pull/703#issuecomment-8151876754)).

It doesn't replace a person. The report is an AI playing a role, so never quote it
as a pathologist's or a patient's opinion.

## Run one

1. **Put the feature where it can be tried**: a local copy, or the pull request's
   staging copy ([docs/view-only.md](../../docs/view-only.md)). Use public data
   only.
2. **Write the brief** from [BRIEF.md](BRIEF.md), outside the repository. Pick
   someone who would really use the feature, on the device they would use, with a
   phone if the feature works on one.
3. **Keep these out of the brief**: what changed, how it works, names of buttons,
   known problems, and what you hope to hear. If one view worries you, ask for
   that step in the person's words ("look at the whole section and write down
   what you think it shows") and don't say why.
4. **Start a fresh agent** with the brief and nothing else. It must not have your
   conversation. It needs a shell, and to be able to look at pictures.
5. **Check what it says.** See each problem for yourself before you file it.

`ui.mjs` needs Node and Playwright with its Chromium. It keeps the browser open
between commands, and pictures in `/tmp/patina-tryout/NAME`.

## Keep the result

- **The report** goes on the pull request as a comment: the role, what was tried
  (the commit or the site, and the date), the verdict, a table of each finding and
  what became of it, and the full report folded below. Say that an AI wrote it.
- **Each bug** becomes an issue, as [CLAUDE.md](../../CLAUDE.md) says, with a link
  to that comment.
- **Ideas** stay in the table as "open, not filed" until the owner wants them.
- **Pictures** stay out of the repository, apart from the one or two that prove a
  point.
- The repository is public: read the report for private names, addresses, paths
  and patient data before you post it. One that needs them doesn't go on the pull
  request; [CLAUDE.md](../../CLAUDE.md) says where private things go.

If fixes follow, say in the comment which ones the reviewer hasn't seen. After a
large change, ask a new agent: the first one knows where everything is.
