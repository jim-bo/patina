# Working together

**Goal:** people share a project, talk on the slide and see whose work is
whose, without an administrator's help.

**Status, 2026-12-27:** all four steps are built in the browser, and most of
them in the Mac app. They were tested with made-up accounts, not yet by a real
group.

## Why

A server has had accounts and groups since the start, but only an administrator
at a command line could put people in them, and a project was open to a whole
group or to nobody. Two people looking at the same slide could not answer each
other either.

## Steps

| Step | What people can do | Status |
| --- | --- | --- |
| 1. Share a project | Share with a person or a group to view, annotate or edit; copy a link to a project or an exact view; ask for access; a group's owners manage its people | Built in the browser ([how it works](../docs/server.md#sharing-one-project)). The Mac app shares a project and answers requests; asking for access, links to a view and a group's people are in the browser |
| 2. Talk on the slide | Reply to a note, mention someone, resolve it; see what is new since the last visit | Built in the browser ([how it works](../docs/notes.md#talking-about-a-slide)). The Mac app has replies, mentions and resolving, not yet what is new |
| 3. Whose work is whose | Colour annotations by person, show where two people differ, read independently | Built ([colours and differences](../docs/server.md#whose-shapes-are-whose), [reading independently](../docs/server.md#reading-independently)) |
| 4. Be there together | See who is on the slide and where they point, follow them; agents in the same row, marked as AI | Built in the browser and the Mac app ([how it works](../docs/server.md#on-a-slide-together)) |

## Next

Bring the rest to the Mac app: what is new since the last visit, asking for
access, links to an exact view, and managing a group's people.

## Not confirmed

The original plan asked for a setting that lets an administrator stop sharing
outside a group, and for every share to go in the server's log. This page never
recorded whether they were built. Check before a server with patient data
turns sharing on.

## Left out on purpose

Links that work without signing in, a general chat, sharing on patina.bio, and
two people dragging the same shape at once.
