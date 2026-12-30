# The server's front page, sign-in page and themes

A Patina server has its own web pages around the browser viewer:

| Address | Who sees it | What it is |
| --- | --- | --- |
| `/` | Everyone | The landing page: your text on the left, the sign-in box on the right. Someone already signed in goes straight on to their home page. |
| `/home` | Signed in | What to do next: the slide to continue with, your review work, reader studies and analysis jobs, your projects, recent slides, help, and for administrators a summary (below). |
| `/sign-in` | Everyone | The sign-in box alone. The viewer sends people here when they are not signed in, with `?next=` holding where they were, and they come back there afterwards. |
| `/sign-out` | Signed in (a form post) | Ends the browser's session. |
| `/device` | Everyone | Approving a device code from a desktop app or tool ([sign-in.md](sign-in.md)). |
| `/theme/...` | Everyone | The pages' stylesheet, script, logo and your theme's files. |
| `/app/` | Everyone (it signs in through the API) | The browser viewer ([web.md](web.md)). |
| `/docs/` | Everyone | This manual, for the server's own version, when the server has it (below). |

![A branded landing page: the deployer's text, a notice, and the sign-in box with a single sign-on button above the password form](screenshots/site-landing.png)

These pages are plain HTML rendered by the server from templates, so they
load at once, password managers fill the sign-in form, and they work with a
screen reader and on a phone. You can change how they look and what they say
without writing any Rust, in three steps; stop at the first one that is
enough.

`patina serve` (one person, on their own computer) has no password to type:
its front page says to run `patina serve` again for a new sign-in link.

## 1. Settings

`[site]` in `server.toml` (in the data folder, or the file given with
`--config`):

```toml
[site]
name = "Patina at Example Pathology"   # header and page titles (default: --name, else "Patina")
tagline = "Whole-slide images, annotations and reader studies"   # the landing page's heading
accent = "#8a4b2a"                     # buttons, links and focus rings
notice = "Research use only. Not for clinical diagnosis."        # a line on every page
footer = "Example Pathology, Department of Pathology"
docs = "https://jim-bo.github.io/patina/"                        # the Documentation link (default: /docs/ when served)
landing = true                         # false: / goes straight to /sign-in
theme_dir = "/etc/patina/theme"        # step 2

[[site.links]]                         # links in the header, as many as you like
label = "Help desk"
url = "https://help.example.org/patina"

[site.sign_in]
title = "Sign in"
intro = "Use your hospital account."
order = ["hospital", "password"]       # provider ids from [[auth.oidc]] and "password"
auto_redirect = false                  # see below
```

The server has one name. `[site] name` is what the pages show, and
`patina-server --name` is what the desktop app and the browser viewer's
start screen show. Each defaults to the other, so set either one. Set both
only if you want the pages to say something longer than the apps do.

Every key is optional. The sign-in box shows the methods in `order`; the
first is the big button, and anything left out is not shown. Without
`order` it shows the providers in `[[auth.oidc]]` order, then the password
form. With `[auth] disable_passwords = true` the password form is hidden
(administrators open `/sign-in?password` to use theirs). With
`auto_redirect = true`, one provider and passwords off, `/sign-in` skips
the page and goes straight to the provider.

A mistake in these settings, such as an accent that is not a colour or an
`order` entry that names no provider, stops the server at start with a
message saying which.

## 2. A theme folder

Point `theme_dir` at a folder. Every file in it is served at
`/theme/<name>`, and these names have a meaning:

| File | What it does |
| --- | --- |
| `logo.svg` | The logo in the header. Another name or format: `logo = "logo.png"` in `[site]`. |
| `favicon.svg` | The browser tab's icon (`favicon = "..."` for another). |
| `custom.css` | Loaded after Patina's stylesheet (`/theme/patina.css`). The colours, corners and font are custom properties (`--accent`, `--bg`, `--card`, `--ink`, `--muted`, `--line`, `--radius`, `--font`), so a few lines change a lot. |
| `landing.md` | The landing page's text, in Markdown. HTML in it is shown as text unless `allow_html = true` in `[site]`. |
| an image | `hero = "hero.jpg"` in `[site]` shows it under the landing text. |

`patina-server theme init DIR` writes a folder to start from: the built-in
templates, the logo, the landing text and a `custom.css` with the colours to
change. It never overwrites a file.

The viewer at `/app/` keeps the same look after sign-in: its page gets the
site's name as its title, the header strip (`app-frame.html` below), the
notice, `custom.css`, and the accent, which the viewer also uses for its
buttons and selections (lightened if it is too dark to see on the viewer's
dark panels). Sign out is in that strip and in the viewer's File menu.

## The home page

`/home` is where people land once signed in, and the viewer's strip links
back to it. In order, it shows:

- **Continue**: the slide you opened last, with its thumbnail; one click
  opens it again in the viewer.
- **Your work**: cases assigned to you in review workflows
  ([workflows.md](workflows.md)), reader studies you read or coordinate, and
  your analysis jobs, each with a link to its slide.
- **Projects** you can see, the ones you opened lately first.
- **Recent slides**: the others you opened lately, across projects.
- **Help**: the viewer, the documentation, and the address to connect Claude
  or another agent over MCP.
- **Administration**, for administrators: users, groups and single sign-on
  providers.

The viewer tells the server which slides you open
(`POST /api/v1/projects/{p}/slides/{s}/opened`); the server keeps the last
50 per person. `GET /api/v1/home` returns the whole page as JSON, already
filtered by what the caller may see, so the desktop app and agents can show
the same thing.

Choose and order the sections in `server.toml`:

```toml
[site.home]
sections = ["work", "continue", "projects", "help"]   # any of continue, work, projects, recent, help
```

## Terms of use

A server can ask everyone to accept its terms of use, such as your
institution's, before they use it. The terms are a Markdown file in the theme
folder. `patina-server theme init` writes a sample `terms.md` to edit. Turn
them on in `server.toml`:

```toml
[site.terms]
version = "2026-12"          # change this whenever the terms change
title = "Terms of use"       # the heading (default)
intro = "Please read these before you start."
file = "terms.md"            # in the theme folder (default)
```

`{{ site.name }}` and `{{ terms.version }}` in the file are filled in, so one
file can serve several servers.

- **In the browser**, people who have not accepted the current version go to
  `/terms` after signing in, before the home page or the viewer. They choose
  **Accept** or sign out. Afterwards, `/terms` shows when they accepted, and
  every page's footer links to it. Anyone can read it, signed in or not.
- **In the desktop app**, the terms show in the server's pane when you
  connect, with **Accept** and **Decline and sign out**. Nothing on that
  server opens until you accept.
- **Over the API** (scripts, agents, `patina-remote`), every call except
  `/api/v1/me`, `/api/v1/terms` and signing in and out fails with
  `{"error": "terms_required"}` until the caller accepts
  (`POST /api/v1/terms/accept` with the version). `GET /api/v1/server` and
  `GET /api/v1/me` say which terms apply and whether they were accepted.

Each acceptance is kept per person and version, with the time, and goes in
the audit log (`terms-accept`). When you change `version`, everyone is asked
again the next time they use the server. The server checks at start that the
file is there.

## 3. Templates

A file in the theme folder's `templates/` replaces the built-in template of
the same name. The templates use [Jinja](https://jinja.palletsprojects.com/)
syntax (rendered by [MiniJinja](https://github.com/mitsuhiko/minijinja)):

| Template | What it is |
| --- | --- |
| `base.html` | Every page's frame: head, header, notice, footer. The others extend it. |
| `landing.html` | `/` |
| `sign-in.html` | `/sign-in` |
| `sign-in-card.html` | The sign-in box, included by both |
| `message.html` | Short pages: errors, "sign in with a link", device sign-in |
| `home.html` | `/home`; it also gets `home` (the same data as `GET /api/v1/home`), `sections` and `app` |
| `app-frame.html` | The strip above the viewer at `/app/`: logo, name, links, notice, who is signed in and Sign out. It is styled by the built-in `app-frame.css` (dark, like the viewer) and then `custom.css`; `header.top.app { display: none }` hides it. |

They get `site` (the settings above, plus `version`), `user` (who is signed
in, or nothing), `sign_in.methods` (each a `provider` with `label` and
`url`, or `password`), `next`, `csrf`, `error` and `login`. Copy only the
templates you change, and delete the rest from `templates/`, so the others
keep up with new versions of Patina. Keep the sign-in form's
`autocomplete="username"` and `"current-password"` fields and its hidden
`csrf` and `next` inputs.

```sh
patina-server --config /etc/patina/server.toml theme check   # renders every page with sample values
patina-server --data /srv/patina --theme-dev ...             # re-reads templates on every request
kill -HUP <pid>                                              # re-read them on a running server
```

A template that fails to load stops the server at start; one that fails on
`SIGHUP` is reported and the old one stays.

## Security

- The pages send a strict `Content-Security-Policy`: scripts, styles, images
  and fonts come from this server only, no inline scripts or styles run, and
  no other site may frame them. So your theme's files must be in the theme
  folder, not on another site.
- The sign-in form is a real form post, which cannot carry the API's
  `x-patina-csrf` header. Instead it carries a token that must match an
  HttpOnly `SameSite=Strict` cookie, and when the browser sends an `Origin`
  it must be this server. This also stops another site signing a visitor in
  as someone else.
- After signing in, `next` is followed only to a path on this server.
- Wrong passwords slow down exactly as they do through the API
  ([sign-in.md](sign-in.md)), and the page says only "wrong login or
  password".
- Sign-in and sign-out are in the audit log, as `login` and `logout` with
  `"client": "sign-in page"`.

## The manual at `/docs/`

The server serves this manual, built with [mdBook](https://rust-lang.github.io/mdBook/),
at `/docs/`, so people on a network without internet access can read the
version that matches their server. It looks for the built site in `--docs
DIR`, then `PATINA_DOCS_DIR`, then a `docs/` folder next to its own binary
(`--no-docs` turns it off). Build it from the repository with:

```sh
mdbook build          # writes target/book/
patina-server --data /srv/patina --docs target/book ...
```

With the manual there, the pages' header links to it unless `[site] docs`
says otherwise (`docs = ""` hides the link). The same site is published at
[jim-bo.github.io/patina](https://jim-bo.github.io/patina/) from `main`.
