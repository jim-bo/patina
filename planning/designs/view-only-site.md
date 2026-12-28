# patina.bio without sign-in

**Built.** Designed 2026-12-17, front page 2026-12-18.
How it works today: [A view-only site](../../docs/view-only.md).
Work: [#101](https://github.com/jim-bo/patina/pull/101) to
[#106](https://github.com/jim-bo/patina/pull/106),
[#112](https://github.com/jim-bo/patina/pull/112),
[#113](https://github.com/jim-bo/patina/pull/113), and the front page in
[#116](https://github.com/jim-bo/patina/pull/116).

## Why

The [first plan for a public server](archive/demo-server.md) needed a machine
that is always on, accounts and quotas, to let people look at public slides.
Looking needs none of these.

## Decided

- **No server for visitors.** A project is published as plain files, and a
  Cloudflare Worker answers the same addresses a Patina server would. The viewer
  does not know the difference.
- **Original slides are never copied.** Tiles are read from the publisher.
  Keeping tiles that were already drawn is allowed, as long as it stays fast.
- **The front page shows real tissue first** and says what Patina is in a line.
- **Read-only.** Drawing lasts for the visit.

## What followed

Visitors can open the whole catalog, not only the examples. Signing in is a
[separate design](patina-bio-sign-in.md) on the same site.
