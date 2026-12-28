# Archived: a public demo server

**Replaced on 2026-12-17** by the [view-only site](../view-only-site.md), and on
2026-12-23 by [signing in on patina.bio](../patina-bio-sign-in.md). Written
2026-12-15.

## The idea

One Patina server on a small rented machine behind a Cloudflare Tunnel, open to
guests, with catalog slides only. People could sign in and keep projects within
limits, deleted after 14 days without use.

## Why it was replaced

Most visitors only want to look. A machine that is always on, guest accounts and
quotas are a lot to run for that, and published files do it better.

## What was kept

- Images shared by all projects on a server
  ([#93](https://github.com/jim-bo/patina/pull/93)).
- A server that takes catalog slides only, with limits
  ([a server open to the public](../../../docs/server.md#a-server-open-to-the-public)).
- The recipe for [deploying a server](../../../docs/deploy.md).
- The idea of driving an open window through the server, which became the
  [viewer relay](../viewer-relay.md).
