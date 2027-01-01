# Patina on the Mac

On macOS Patina behaves as a Mac app rather than a window with its own
menus. Linux and the browser build keep the in-window menu bar; all three
share one command registry, so a command added there shows up everywhere.

## What is native

- **Menu bar.** The menus are in the system menu bar: the Patina menu
  (About, Settings… ⌘,, Services, Hide, Quit), then File, Edit, View, Go,
  Annotate, Analyze, Compare and Review from the registry, then Window
  (Minimize, Zoom, Bring All to Front) and Help. File has Open Recent (the
  library's last projects, then recent slides) and Close Window ⌘W after
  Open…, and Sign out… for a server. Edit reads Undo, Redo, then Cut, Copy
  and Paste (the selected annotations, as GeoJSON), Delete and Select All.
  View ends with Enter Full Screen. Commands that can't run now are greyed
  out, and toggles (panels, layers, the current tool) carry a tick. The
  browser's in-window menus are the same, less Quit and the things a
  browser build doesn't have: importing a QuPath project from disk, and,
  for now, the Data catalog.
- **Shortcuts.** Commands with a ⌘ shortcut show it in the menu and the
  menu takes the key. Single-key shortcuts (M for Move, + to zoom) are left
  to the window, so typing in a text field never fires them. With a text
  field focused, ⌘C, ⌘X, ⌘V, ⌘A, ⌘Z and ⇧⌘Z edit the text, as in any Mac
  app.
- **Title bar.** The window has no separate title strip: the content runs up
  under a transparent title bar and Patina draws a 52 pt toolbar there, with
  the traffic lights inset at its left, then back, forward and
  the breadcrumb, and **Find anything** (⌘K) at the right. The task tabs and
  the drawing tools float over the slide instead ([Getting
  around](getting-around.md)). Drag the bar to move the window; double-click it to zoom.
- **Look.** San Francisco, the system font, for text (Inter elsewhere),.
  Highlights are Patina's own teal, the same as in the browser. Patina stays dark,
  since slides read best on a dark surround, and asks AppKit for the dark
  appearance so menus, file dialogs and alerts match.
- **Trackpad.** Two fingers pan the slide and pinching zooms, as in Maps and
  Preview. A mouse wheel zooms at the pointer.
- **Files from Finder.** Patina.app declares the files it opens: `.patina`
  projects (Patina is their owner), whole-slide images (SVS, NDPI, MRXS,
  SCN, BIF, CZI, VSI, DICOM and more), OME-Zarr folders, and TIFF (as an
  alternative to Preview). Double-click, Open With, or drop them on the
  Dock icon.
- **Work goes on behind other windows.** macOS slows down an app that can't be
  seen. While something you started is still running (a PHI check, cells being
  found, a slide or dataset being read), Patina asks it not to, so it takes no
  longer with the window hidden or the screen locked. The Mac may still go to
  sleep by itself.
- **Window.** Its size and position come back as they were left.
- **Settings** (⌘,): the overview's visibility and corner.

## Trying it

```bash
cargo build --release -p patina-app
packaging/macos/make-app.sh target/release/patina target
open target/Patina.app
```

Running `target/release/patina` directly also gets the menu bar and title
bar, but Finder only knows about the file types once the app is a bundle.

## How it is built

- `crates/patina-app/src/macos.rs` builds the menu bar with
  [muda](https://crates.io/crates/muda) from the registry and keeps the
  items' enabled and ticked states in step each frame.
- `crates/patina-macos` holds the few AppKit calls that need `unsafe`
  (forbidden in the rest of the workspace): opening files from Finder, the
  pasteboard, the accent colour and the dark appearance.
- `main.rs` builds the winit event loop itself (`eframe::create_native`) so
  it can leave out winit's stock menu and catch files opened from Finder
  before the first frame.
- `StartOptions::mac_chrome` lays the window out as above and
  `mac_native` hooks into macOS. Tests set only `mac_chrome`
  (`tests/mac.rs`); AppKit needs the main thread, which test threads are not.

## Not yet

- Vibrancy (translucent sidebars) would need a transparent window with an
  `NSVisualEffectView` behind the GPU surface.
- Following the system's light appearance: Patina has one, dark, theme.
- Code signing and notarization (see `packaging/README.md`).
