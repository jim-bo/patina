# Working in this repository

For every Claude session that opens it. The plan and its status are in
[planning/README.md](planning/README.md), and how the app should behave is in
[docs/design.md](docs/design.md).

## Turn every bug into an issue

A bug is anything the app does that it shouldn't, whoever notices it: the owner
in passing, a test, a review, or you while doing something else. When you meet
one:

1. **Look first.** Search the [issues](https://github.com/jim-bo/patina/issues),
   closed ones too. If it is there, add what is new as a comment.
2. **File it then**, before fixing it, and even if you fix it the same day. No
   need to ask. One bug, one issue: what happens, what should happen, how to see
   it, the cause if you know it, and "Done when".
3. **Label it** `bug` and `backlog`, or `in progress` if you start on it now, and
   give it the milestone of its goal.
4. **Close it from the pull request** that fixes it ("Closes #N"), with a test
   that failed before the fix. For behaviour on screen that is a
   [behaviour file](docs/testing.md#behaviour-files).
5. **Say its number** when you tell the owner about the bug.

An idea or a missing feature is not a bug: ask before filing one.

The repository is public. Leave out personal details, employers, private servers,
patient data and test answers. If a bug can't be described without them, tell the
owner instead of filing it. The same goes for a security hole.

## Finish a method in the app

A new way to work something out from a slide or a scan (a detector, an outline, a
measurement) is not finished as a command line tool. It is finished when people
and agents can use it in the app, on one image and on many, with results they can
check and undo. [Adding a method](docs/new-methods.md) has the list. Go through it
when you plan the work, and update its table in each pull request that adds to a
method.

## Finish a design in git

A design, plan or report made for this project (a document, a mock-up, a review)
is not finished until it is in [planning/designs](planning/designs/README.md): a
short page with the reasons and decisions, or a row that links to where they are
in the repository. The pull request that starts the work adds it. One that
builds, changes or drops a design updates its status, and moves an expired one,
replaced or no longer true, to `planning/designs/archive/`. Leave private ones out,
and tell the owner which.

## Let someone who didn't build it try it

A feature that people see is not done until an agent that didn't build it has
tried it where people will use it, on a phone too if it works there. Green checks
don't replace this. [Agent reviews](e2e/tryout/README.md) has the brief, the tool
and the steps:

1. **Give it a role and a task**, never what changed, how it works or what worries
   you.
2. **Post its report** as a comment on the pull request, with what became of each
   finding, marked as an AI playing a role. Bugs become issues that link to it.
3. **Fix what misleads** before you call the feature done, and tell the owner what
   is left.

## Use the words of pathology and radiology

Text about tissue or scans has to read right to a pathologist or a radiologist:
interface text, guided demos, docs, dataset descriptions, release notes and
the notes agents post.

1. **Before you write or review such text, load the guide for it**: the skill
   [patina-pathology-language](crates/patina-app/claude-code/patina-pathology-language/SKILL.md)
   for slides, [patina-radiology-language](crates/patina-app/claude-code/patina-radiology-language/SKILL.md)
   for scans. Load the one that fits, not both.
2. **Check your draft** against the guide's "Reviewing text" list. When you
   review a pull request that changes such text, do the same.
3. **No specialist has checked the guides.** If a pathologist or radiologist
   says otherwise, they are right: correct the guide in the same pull request.

The guides live in `crates/patina-app/claude-code/`, because `patina claude-code
install` gives them to other people's agents too; `.claude/skills` links to them.
Keep names of private places and people out of them.
