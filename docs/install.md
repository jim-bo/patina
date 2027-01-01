# Install

This page is about the app on your own computer. For a server, or to see what
else there is, start at [Ways to run Patina](ways-to-run.md).

## Download

Each [release](https://github.com/jim-bo/patina/releases) has:

| System | File |
| --- | --- |
| macOS (Apple silicon and Intel) | `patina-<version>-macos-universal.dmg`, or the `.app.zip` |
| Linux (x86-64) | `patina-<version>-linux-x86_64.AppImage`, or the `.tar.gz` |

Recent releases have no Windows build; on Windows, build from source. The last
one with a Windows `.zip` is
[v0.1.0](https://github.com/jim-bo/patina/releases/tag/v0.1.0).

`SHA256SUMS.txt` lists each file's checksum. On macOS, open the disk image
and drag Patina to Applications ([Patina on the Mac](mac.md)).

### Open it the first time

Patina is not signed by Apple yet, so macOS stops it the first time and says that it
can't check the app. To open it anyway:

- **macOS 15 (Sequoia) and newer:** try to open Patina once. Then go to **System
  Settings > Privacy & Security**, scroll down to the message about Patina, choose
  **Open Anyway** and confirm with your password.
- **macOS 14 (Sonoma) and older:** in Applications, Control-click Patina, choose
  **Open**, then **Open** again.

Once for each version is enough. A computer managed by a hospital or a university
may not allow it: ask its IT department.

On Linux, make the AppImage executable, then run it.

The download holds the desktop app (`patina`), which also runs a server on
this computer (`patina serve`), and the shared server (`patina-server`).

## Build from source

Rust 1.99 or newer and a C compiler are needed (on a Mac, the Xcode command
line tools: `xcode-select --install`). There is no C library or cmake to
install: slides are read by the pure-Rust
[wsi-rs](https://github.com/frames-sg/wsi-rs), and the few C libraries Patina
uses, such as SQLite, are compiled along with it.

```sh
git clone https://github.com/jim-bo/patina
cd patina
cargo run --release -p patina-app                       # empty window: File menu to open a slide
cargo run --release -p patina-app -- slide.svs          # open a slide file
cargo run --release -p patina-app -- --demo             # a generated H&E-like slide, no file needed
cargo run --release -p patina-app -- --demo-multiplex   # a generated 6-channel, 16-bit slide
```

The browser version is built separately with
[trunk](https://trunkrs.dev); see [Patina in the browser](web.md).

## First steps

Drag to pan, scroll or pinch to zoom, double-click to zoom in. Every action
is a command in the menus with a shortcut; the [command
reference](commands.md) lists them all. `+` and `-` zoom, `0` fits the
slide, `1` to `9` show or hide channels, and `M` `R` `O` `L` `P` `V` `B` `.`
pick QuPath's drawing tools (move, rectangle, ellipse, line, polygon,
polyline, brush, points).
