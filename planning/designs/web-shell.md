# The web app: HTML around a Rust viewer

**Built.** A trial on 2026-12-21, then chosen.
How it works today: [Patina in the browser](../../docs/web.md).
Work: [#174](https://github.com/jim-bo/patina/pull/174),
[#178](https://github.com/jim-bo/patina/pull/178),
[#204](https://github.com/jim-bo/patina/pull/204) and later.

## Why

Every page waited for 5.5 MB of viewer before it showed anything.

| Cold start, 50 Mbit/s | All Rust | HTML shell |
| --- | --- | --- |
| First screen with content | 2.0 s | 0.18 s |
| A project's slides listed | 5.4 s | 0.27 s |
| First slide on screen | 6.3 s | 3.7 s |

Measured in the trial, in a browser without a graphics card.

## Decided

- **The line is the edge of the canvas.** A page, form, list or button is HTML.
  Anything drawn over the slide stays Rust.
- **The shell uses the viewer's own commands** through `window.patina`, so
  people and agents do the same thing on every platform.
- **Svelte 5.** It gave the smallest shell, 24 KB compressed.
- **The desktop app stays egui.** The shell is for the browser only.
- **One viewer everywhere, phones included.** It loads in the background while
  the first pages show. This replaced separate phone pages.

- **A still preview comes before the viewer** (2026-12-30). The viewer had grown
  from 5.4 to 7.9 MB compressed, all of it needed before the first slide showed.
  The shell now puts a slide's own tiles where the viewer will draw them, and
  the viewer is built for size: 6.3 MB. On a first visit at 20 Mbit/s a slide
  shows after about 1.8 s instead of 6.
- **The viewer stays one file.** Loading rarely used parts on demand was looked at:
  the commands and panels share the viewer's state, so splitting them off
  means tools Rust doesn't have yet for the browser.

## Considered

- **Leptos or Dioxus** would keep one language, but bring back a download before
  the first screen.
- **React** has the most ready-made parts and is heavier.
- **Tauri**, the same shell on the desktop. To look at again only if the shell
  covers every screen the desktop has, and the canvas is as fast there as in the
  native app.

## The cost

Screens exist twice, in egui and in HTML. The
[design rules](../../docs/design.md) and the behaviour tests keep them alike.
