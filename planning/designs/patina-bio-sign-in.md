# Signing in on patina.bio

**First part built, and on patina.bio for its owner only.** Designed 2026-12-23.
How it works: [accounts on a view-only site](../../docs/view-only.md#accounts)
and [a server open to the public](../../docs/server.md#a-server-open-to-the-public).
Work: [#408](https://github.com/jim-bo/patina/pull/408),
[#410](https://github.com/jim-bo/patina/pull/410),
[#417](https://github.com/jim-bo/patina/pull/417),
[#418](https://github.com/jim-bo/patina/pull/418), and cell detection in
[#526](https://github.com/jim-bo/patina/pull/526) and
[#541](https://github.com/jim-bo/patina/pull/541).

## Decided

- **One public site.** Anyone can look, as before. People who sign in also get
  projects and annotations of their own there.
- **Looking never depends on accounts.** Only a signed-in person's requests go
  to the accounts server. If it is down or asleep, viewing still works.
- **The accounts server answers the site only**, not people who go round it.
- **Institutions are let in by a list**, plus single addresses. Everyone else is
  told how to ask.
- **A Google button or a code by email; no passwords.** A code shows that the
  person still has the address. It is a code and not a link, because hospital
  mail scanners open links and use them up.
- **Slides come from the catalog only.** Uploading would bring patient data to a
  public site.
- **No sharing between people here.** Sharing is for an institution's own server
  ([Working together](../collaboration.md)).
- **Unused projects are deleted after 90 days.**

## Changed since

Cell detection was planned for a second phase and is already built on the test
copy, for an area or a whole slide. Each run gets a machine of its own for its
duration, with limits for each person and for the site.

## Left

- Before others are let in, the original plan asks for a trial on the staging copy with
  invited people. "No passwords" and deletion after 90 days were its recommendations;
  the owner has not confirmed them in so many words.
- Letting other people in, which is the owner's decision, and Google keys of its
  own at the sign-in provider before that.
- Cell detection on patina.bio, once its usage limits are settled.
- Later: other workflows, and a person's own AI agent on their projects.
