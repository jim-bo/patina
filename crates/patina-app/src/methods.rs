//! Outside methods: programs of other people, run beside the app on a slide
//! that is public or signed off as de-identified (`patina-methods`). These
//! are the commands; the run, the window and the results are in
//! `viewer/methods.rs`.
//!
//! No command switches outside methods on, adds a folder of them or allows
//! one. A person does that in the window, so an agent can't.

use patina_api::{Command, Extension, Menu, Registry, Value, json};
use patina_core::Action as Permission;

pub struct MethodCommands;

fn command(
    id: &'static str,
    op: &'static str,
    label: &'static str,
    params: Value,
    description: &'static str,
) -> Command {
    let params = json!({ "type": "object", "properties": params });
    Command::with_args(id, label, Menu::Analyze, params, move |v, args| {
        v.methods(op, args)
    })
    .describe(description)
}

impl Extension for MethodCommands {
    fn name(&self) -> &'static str {
        "methods"
    }

    fn register(&self, r: &mut Registry) {
        r.add(command(
            "method.dialog",
            "dialog",
            "Run method…",
            json!({ "id": { "type": "string", "description": "The method to show first" } }),
            "Open the window that runs an outside method on the open slide. A person also \
             switches outside methods on and allows each one there.",
        ));
        r.add(
            command(
                "method.list",
                "list",
                "List outside methods",
                json!({}),
                "The outside methods on this computer: what each does, its parameters as JSON \
                 Schema, whether a person has allowed it, and why it can't run on the open slide \
                 if it can't. They are off until a person switches them on in Analyze > Run \
                 method…; no command does that.",
            )
            .read_only()
            .hidden(),
        );
        r.add(
            command(
                "method.run",
                "run",
                "Run an outside method",
                json!({
                    "id": { "type": "string", "description": "The method, from method.list" },
                    "params": { "type": "object", "description":
                        "Its parameters. Those left out take their defaults." },
                    "annotation": { "type": "string", "description":
                        "For a method that works on an area: the outline to use, by id. Without \
                         it, the selected one." }
                }),
                "Run an outside method that a person has allowed, on the open slide. It has to be \
                 a file on this computer, in a project, and public or signed off as de-identified. \
                 It runs in the background: ask method.status, then read predictions.list. The \
                 results are kept with the slide as prediction layers, marked unreviewed, and \
                 edit.undo takes them back.",
            )
            .needs_slide()
            .hidden()
            .requires(Permission::Annotate),
        );
        r.add(
            command(
                "method.status",
                "status",
                "Outside method progress",
                json!({}),
                "How far method.run is, or how the last run ended: its layers, the numbers it \
                 gave, or what went wrong.",
            )
            .read_only()
            .hidden(),
        );
        r.add(
            command(
                "method.cancel",
                "cancel",
                "Cancel the outside method",
                json!({}),
                "Stop method.run. Nothing of it is kept, and earlier results stay.",
            )
            .hidden(),
        );
    }
}
