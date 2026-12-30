# Contributing

[The plan](planning/README.md) says where Patina is going. The
[issues](https://github.com/jim-bo/patina/issues) hold the tasks. The work is
done by people and by AI agents, and both follow the steps below.

## Pick an issue

1. **Find a free one:**
   [open issues that nobody has](https://github.com/jim-bo/patina/issues?q=is%3Aissue%20is%3Aopen%20no%3Aassignee%20-label%3A%22in%20progress%22%20-label%3A%22needs%20you%22).
   A small `bug` with a "Done when" is a good first one.
2. **Check that it is still free.** Someone may have an
   [open pull request](https://github.com/jim-bo/patina/pulls) for it already.
3. **Take it.** Assign it to yourself and change its label from `backlog` or
   `next` to `in progress`. If you can't change those, say in a comment that you
   are working on it.
4. **Give it back if you stop:** remove yourself, put `backlog` back, and say in a
   comment how far you got.

| Label | Meaning |
| --- | --- |
| `next` | Chosen to be worked on next |
| `backlog` | Agreed to do later, and free to take |
| `in progress` | Someone is working on it, even if nobody is assigned |
| `needs you` | Waits for the project owner |
| `needs-clinician` | A pathologist or radiologist should decide the wording |

An `enhancement` is often bigger than it looks: ask in the issue how it should
work before you build it. An idea in a plan marked "Not agreed" isn't ready to
start.

## Send a change

- [README](README.md#development) has the build and test commands, and
  [Testing](docs/testing.md) says what runs when. Run
  `node scripts/test-plan.mjs` before pushing to see which CI checks your
  branch will trigger.
- Branch from `main`, and write "Closes #N" in the pull request (batching
  related small fixes in the same crate/area into one pull request keeps CI
  cheap). A bug fix comes with a test that failed before it.
- [CLAUDE.md](CLAUDE.md) has the rules for bugs, grouping pull requests, new
  methods, designs and medical wording. They hold for people too.

## Ask

Ask in the issue, so that the answer helps the next person. This repository is
public: leave out patient data, people, employers and private servers, and don't
report a security hole in an issue. Tell the project owner directly.
