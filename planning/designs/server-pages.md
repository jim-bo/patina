# The server's own pages, and the manual

**Built.** Designed 2026-12-14.
How it works today: [front page, sign-in and themes](../../docs/site.md),
[the browser version](../../docs/web.md).

## Decided

- **Sign-in is a real HTML page.** Password managers, single sign-on buttons and
  screen readers need one. It used to be drawn inside the viewer.
- **A site changes its look without writing Rust**, in three stages: settings,
  a theme folder with a logo and styles, then its own templates.
- **The viewer lives at `/app/`**, and the server owns every other address.
- **The manual is an mdBook made from `docs/`.** It is published on GitHub Pages
  and shipped with the server, so that a server's copy matches its version and
  works offline.
  Material for MkDocs and Docusaurus were the alternatives; both add a second
  toolchain.
- **The API reference is generated from the code** and checked, so it cannot
  drift.
- **People accept a site's own terms at first sign-in.**

## Changed since

The [web shell](web-shell.md) has a Home of its own inside the app. The server
still draws `/home`, where people land after signing in.
