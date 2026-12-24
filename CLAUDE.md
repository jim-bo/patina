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
