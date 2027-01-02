//! Which extensions this build has.
//!
//! Patina has no runtime plugins. An extension is a crate that implements
//! [`patina_api::Extension`]; it is listed here behind a Cargo feature of
//! `patina-app` (see `EXTENDING.md`). The built-in commands register the
//! same way, first, so an extension can replace any of them by id.

use patina_api::{Extension, Registry};

/// The registry with every built-in command, the compiled-in extensions
/// and, on desktop, a detector for each installed model.
pub fn registry() -> Registry {
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    let mut list = builtin_extensions();
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&InstalledModels);
    // Compiled-in extensions go here, each behind its feature.
    #[cfg(all(feature = "ext-example", not(target_arch = "wasm32")))]
    list.push(&patina_ext_example::Example);
    let mut r = Registry::with(&list);
    for (old, new) in RENAMED {
        r.alias(old, new);
    }
    r
}

/// Command ids renamed on 2026-12-13 so every id reads
/// `namespace.verb-object`, cell selection lives under `selection.*`, and a
/// dialog that gathers a command's arguments is named after it with
/// `-dialog`. The old ids still run (scripts, MCP tool names, saved action
/// logs); menus, the MCP tool list and `docs/commands.md` show the new ones.
pub const RENAMED: &[(&str, &str)] = &[
    ("select.cells", "selection.set"),
    ("select.clear", "selection.clear"),
    ("select.invert", "selection.invert"),
    ("analysis.models", "analysis.download-models-dialog"),
    ("analysis.models-available", "analysis.list-models"),
    ("analysis.detect-cells", "analysis.detect-dialog"),
    ("stats.view-open", "stats.open-plot"),
    ("stats.view-set", "stats.set-plot"),
    ("stats.view-close", "stats.close-plot"),
    ("registration.landmark-add", "registration.add-landmark"),
    (
        "registration.landmark-remove",
        "registration.remove-landmark",
    ),
    ("image.channels-show-all", "image.show-all-channels"),
    ("image.channels-hide-all", "image.hide-all-channels"),
];

/// The command sets Patina itself registers, in order.
pub(crate) fn builtin_extensions() -> Vec<&'static dyn Extension> {
    let mut list: Vec<&'static dyn Extension> = vec![&crate::builtin::Builtins];
    list.push(&crate::nav::NavCommands);
    list.push(&crate::project_cmds::ProjectCommands);
    list.push(&crate::clinical_cmds::ClinicalCommands);
    list.push(&crate::server_cmds::ServerCommands);
    list.push(&crate::work_cmds::WorkCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::study::StudyCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::catalog::CatalogCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::review::ReviewCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::phi::PhiCommands);
    list.push(&crate::analysis::AnalysisCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::pixels::PixelCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::clusters::ClusterCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::trident::TridentCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::figure::FigureCommands);
    list.push(&crate::multiplex::MultiplexCommands);
    list.push(&crate::compare_cmds::CompareCommands);
    list.push(&crate::series::SeriesCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::anatomy::AnatomyCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::features::FeatureCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::viewer::ScanFindingCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::methods::MethodCommands);
    list.push(&crate::explore::ExploreCommands);
    list.push(&crate::spatial::SpatialCommands);
    list.push(&crate::genes::GeneCommands);
    list.push(&crate::predictions::PredictionsCommands);
    list.push(&crate::cell_sets::CellSetCommands);
    list.push(&crate::notes::NotesCommands);
    list.push(&crate::together::TogetherCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::guide::GuideCommands);
    list.push(&crate::viewer::LogCommands);
    list
}

/// StarDist models found in the model folders (`PATINA_MODELS` and the
/// per-user folder), as detectors.
#[cfg(not(target_arch = "wasm32"))]
struct InstalledModels;

#[cfg(not(target_arch = "wasm32"))]
impl Extension for InstalledModels {
    fn name(&self) -> &'static str {
        "installed-models"
    }

    fn register(&self, registry: &mut Registry) {
        for d in patina_analysis::installed_detectors() {
            registry.add_detector(d);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    //! Checks on the command registry as a whole, and the generated
    //! command reference in `docs/commands.md`.

    use std::collections::BTreeMap;

    use super::*;

    /// `namespace.name`, lower case, words joined by `-`.
    fn well_formed(id: &str) -> bool {
        let mut parts = id.split('.');
        let ns = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        let word = |w: &str| {
            !w.is_empty()
                && w.split('-').all(|p| {
                    !p.is_empty()
                        && p.chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                })
        };
        !ns.is_empty()
            && ns.chars().all(|c| c.is_ascii_lowercase())
            && !rest.is_empty()
            && rest.iter().all(|w| word(w))
    }

    #[test]
    fn command_ids_are_unique_and_well_formed() {
        // Registry::add lets a later command replace an earlier one with
        // the same id (so extensions can override), which would hide an
        // accidental clash between two built-in sets. Register each set on
        // its own to see every id.
        let mut seen: BTreeMap<&'static str, &'static str> = BTreeMap::new();
        for ext in builtin_extensions() {
            let r = Registry::with(&[ext]);
            for c in r.commands() {
                assert!(well_formed(c.id), "{}: command id {:?}", ext.name(), c.id);
                if let Some(other) = seen.insert(c.id, ext.name()) {
                    panic!("{} is registered by both {other} and {}", c.id, ext.name());
                }
            }
        }
    }

    #[test]
    fn every_command_says_what_it_does() {
        let r = registry();
        let missing: Vec<&str> = r
            .commands()
            .iter()
            .filter(|c| c.description.trim().is_empty() && c.label.trim().is_empty())
            .map(|c| c.id)
            .collect();
        assert!(
            missing.is_empty(),
            "commands with no label or description: {missing:?}"
        );
    }

    #[test]
    fn desktop_only_list_names_real_commands() {
        let r = registry();
        for id in crate::mcp::DESKTOP_ONLY.iter().chain(&crate::mcp::UI_ONLY) {
            // By the current id: an old, renamed id would resolve through
            // its alias but no longer match the tool list's filter.
            assert!(
                r.commands().iter().any(|c| c.id == *id),
                "mcp.rs names {id}, which no longer exists"
            );
        }
    }

    #[test]
    fn renamed_ids_point_at_real_commands() {
        let r = registry();
        for (old, new) in RENAMED {
            assert!(well_formed(old), "{old}");
            assert!(
                r.commands().iter().any(|c| c.id == *new),
                "{old} is renamed to {new}, which does not exist"
            );
            assert!(
                !r.commands().iter().any(|c| c.id == *old),
                "{old} is both renamed and still registered"
            );
            assert_eq!(r.get(old).map(|c| c.id), Some(*new));
            assert!(
                !RENAMED.iter().any(|(o, _)| o == new),
                "{new} is itself renamed"
            );
        }
    }

    /// The command reference, generated from the registry.
    fn reference() -> String {
        let r = Registry::with(&builtin_extensions());
        let mut by_ns: BTreeMap<&str, Vec<&patina_api::Command>> = BTreeMap::new();
        for c in r.commands() {
            by_ns
                .entry(c.id.split('.').next().unwrap_or(""))
                .or_default()
                .push(c);
        }
        let cell = |s: &str| {
            s.replace('|', "\\|")
                .replace('\n', " ")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let mut out = String::from(
            "<!-- Generated from the command registry by a test in \
             crates/patina-app/src/extensions.rs. Do not edit by hand: run\n     \
             PATINA_UPDATE_DOCS=1 cargo test -p patina-app --lib commands_reference -->\n\n\
             # Command reference\n\n\
             Every action in Patina is a registry command: menus, shortcuts, \
             `--automation` scripts and agents all run the same ones. An MCP tool's \
             name is the command id with `.` and `-` replaced by `_` (see \
             [mcp.md](mcp.md)). This list covers the commands built into the desktop \
             app; the browser build leaves out the desktop-only ones and study \
             commands, and compiled-in extensions add their own.\n\n\
             Columns: **Args** marks commands that take a JSON object of arguments \
             (its schema is in the MCP tool list); **Read** marks pure queries, \
             which are never logged or undone; **Notes** marks commands that are \
             not MCP tools (they need the keyboard or a file dialog) and those \
             the browser build leaves out.\n",
        );
        for (ns, cmds) in by_ns {
            out.push_str(&format!("\n## `{ns}`\n\n| Command | Label | Args | Read | Notes | What it does |\n| --- | --- | --- | --- | --- | --- |\n"));
            for c in cmds {
                out.push_str(&format!(
                    "| `{}` | {} | {} | {} | {} | {} |\n",
                    c.id,
                    cell(c.label),
                    if c.params.is_some() { "yes" } else { "" },
                    if c.read_only { "yes" } else { "" },
                    if crate::mcp::UI_ONLY.contains(&c.id) {
                        "not an MCP tool"
                    } else if crate::mcp::DESKTOP_ONLY.contains(&c.id) {
                        "desktop only"
                    } else {
                        ""
                    },
                    cell(c.description),
                ));
            }
        }
        out.push_str(
            "\n## Renamed commands\n\n\
             These ids were renamed so every id reads `namespace.verb-object`. \
             The old ids, and their MCP tool names, still run the new command; \
             new scripts should use the new ids.\n\n\
             | Old id | New id |\n| --- | --- |\n",
        );
        for (old, new) in RENAMED {
            out.push_str(&format!("| `{old}` | `{new}` |\n"));
        }
        out
    }

    #[test]
    fn commands_reference_is_up_to_date() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/commands.md");
        let want = reference();
        if std::env::var_os("PATINA_UPDATE_DOCS").is_some() {
            std::fs::write(&path, &want).expect("write docs/commands.md");
            return;
        }
        let have = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            have == want,
            "docs/commands.md is out of date with the registry. Regenerate it with\n  \
             PATINA_UPDATE_DOCS=1 cargo test -p patina-app --lib commands_reference"
        );
    }
}
