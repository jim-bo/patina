//! Outline anatomy: a model outlines organs, bones, muscles and vessels on
//! the CT series open, on this computer (`patina anatomy` does the same from
//! the command line). These are its commands; the work is in
//! `viewer/anatomy.rs`.

use patina_api::{Command, Extension, Menu, Registry, Value, json};

pub struct AnatomyCommands;

fn command(
    id: &'static str,
    op: &'static str,
    label: &'static str,
    params: Value,
    description: &'static str,
) -> Command {
    let params = json!({ "type": "object", "properties": params });
    Command::with_args(id, label, Menu::Analyze, params, move |v, args| {
        v.series_op(op, args)
    })
    .describe(description)
}

impl Extension for AnatomyCommands {
    fn name(&self) -> &'static str {
        "anatomy"
    }

    fn register(&self, r: &mut Registry) {
        let path = |of: &str| {
            json!({ "path": { "type": "string", "description":
                format!("Where to write {of}. Without it, a file dialog opens.") } })
        };
        r.add(command(
            "anatomy.dialog",
            "anatomy-dialog",
            "Outline anatomy…",
            json!({}),
            "Open the dialog that outlines organs, bones, muscles and vessels on the CT series open.",
        ));
        r.add(
            command(
                "anatomy.outline",
                "anatomy-outline",
                "Outline anatomy",
                json!({ "fast": { "type": "boolean", "description":
                    "The coarse network: voxels of 3 mm instead of 1.5 mm, much faster, small structures come out rough" } }),
                "Have a model (TotalSegmentator) outline up to 117 organs, bones, muscles and vessels \
                 on the CT series open, and work out their volumes. It runs in the background on this \
                 computer for a few minutes and needs about 6 GB of memory: ask anatomy.status how far \
                 it is, then read anatomy.volumes. The first run downloads the network from its \
                 authors (about 200 MB). The outlines are kept with the scan and start hidden; \
                 series.structure shows them. They replace earlier ones from here, which edit.undo \
                 brings back. Nobody has checked them: say so whenever you report them.",
            )
            .hidden(),
        );
        r.add(
            command(
                "anatomy.status",
                "anatomy-status",
                "Anatomy progress",
                json!({}),
                "How far anatomy.outline is, or how the last run ended.",
            )
            .read_only()
            .hidden(),
        );
        r.add(
            command(
                "anatomy.cancel",
                "anatomy-cancel",
                "Cancel outlining anatomy",
                json!({}),
                "Stop anatomy.outline. Outlines from before stay as they were.",
            )
            .hidden(),
        );
        r.add(
            command(
                "anatomy.volumes",
                "anatomy-volumes",
                "Anatomy volumes",
                json!({}),
                "The structures a model outlined on the series open, with their volumes in mL. \
                 reaches_end_of_scan means part of it may lie outside the scan, so that its volume \
                 may be too small. A structure that is not listed was not found, which does not mean \
                 it is absent. Nobody has checked these.",
            )
            .read_only()
            .hidden(),
        );
        r.add(
            command(
                "anatomy.export-volumes",
                "anatomy-export-volumes",
                "Save anatomy volumes…",
                path("the table (CSV)"),
                "Write the volumes of the anatomy outlined on the series open as CSV.",
            )
            .read_only(),
        );
        r.add(
            command(
                "anatomy.export",
                "anatomy-export",
                "Save anatomy outlines…",
                path("the DICOM file"),
                "Write the anatomy outlined on the series open as a DICOM Segmentation, which other \
                 programs read. It names the patient as the scan does.",
            )
            .read_only(),
        );
        r.add(command(
            "anatomy.remove",
            "anatomy-remove",
            "Remove anatomy outlines",
            json!({}),
            "Remove the anatomy outlined on the series open. Undo brings it back.",
        ));
    }
}
