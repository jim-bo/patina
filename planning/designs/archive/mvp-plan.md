# Archived: the first plan for Patina

**Replaced on 2026-12-23** by [the plan](../../README.md). Written from
2026-12-10, when Patina was to be a QuPath alternative in Rust.

## Founding decisions, and what became of them

| Decision | Today |
| --- | --- |
| A fast viewer and annotator first, with one analysis path | Built, and far exceeded |
| Read and write QuPath's annotation format | Still true |
| The core knows nothing of the user interface | Still true. It made the browser version and the server possible |
| egui and wgpu for the app. iced and Slint make a custom canvas harder; Tauri splits the app in two | Still true on the desktop. The browser has an [HTML shell](../web-shell.md) |
| wsi-rs reads slides, behind a trait so that another reader could replace it | Still true |
| No plugins that load at run time. You extend Patina with a Rust crate and a rebuild | Still true |
| Every action is a named command that people, scripts and agents share | Still true, and the base for everything agents do |
| Local first, with an optional server and OMERO-like groups | Still true |
| Models are fetched from their authors, never hosted | Still true |
| MIT licence | Still true |

## Phases that were never built

- **A built-in AI assistant** ([research](../../../docs/reference/built-in-ai.md)).
- **Bulk import** ([research](../../../docs/reference/bulk-import.md)).
- **Search by meaning**, 3D volumes, and channel mixing on the server.

They are in the plan under
[Later, not scheduled](../../README.md#later-not-scheduled).
