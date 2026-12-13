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
    let mut list: Vec<&dyn Extension> = vec![&crate::builtin::Builtins];
    list.push(&crate::project_cmds::ProjectCommands);
    list.push(&crate::server_cmds::ServerCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::study::StudyCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&crate::catalog::CatalogCommands);
    list.push(&crate::analysis::AnalysisCommands);
    list.push(&crate::multiplex::MultiplexCommands);
    list.push(&crate::compare_cmds::CompareCommands);
    list.push(&crate::explore::ExploreCommands);
    #[cfg(not(target_arch = "wasm32"))]
    list.push(&InstalledModels);
    // Compiled-in extensions go here, each behind its feature.
    #[cfg(all(feature = "ext-example", not(target_arch = "wasm32")))]
    list.push(&patina_ext_example::Example);
    Registry::with(&list)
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
