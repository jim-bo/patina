//! My work and review workflows: the start screen's list of cases to
//! review, opening one, and (for a project owner) setting up a workflow on
//! a server project and handing its cases out. Agents reach the same
//! commands over MCP. See `docs/workflows.md`.

use patina_api::{Command, Extension, Menu, Registry, Value, json};

pub struct WorkCommands;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn need(args: &Value, key: &str) -> Result<String, String> {
    opt_str(args, key).ok_or_else(|| format!("{key} is required"))
}

const SERVER: &str = "The server's URL or name, as server.list shows it";
const PROJECT: &str = "Project id or name, as server.projects shows it";
const WORKFLOW: &str = "Workflow id, from workflow.status";

fn workflow_cmd(
    id: &'static str,
    title: &'static str,
    op: &'static str,
    extra: Value,
    required: &[&str],
    describe: &'static str,
) -> Command {
    let mut props = json!({
        "server": {"type": "string", "description": SERVER},
        "project": {"type": "string", "description": PROJECT},
    });
    if let (Some(p), Some(e)) = (props.as_object_mut(), extra.as_object()) {
        p.extend(e.clone());
    }
    let mut req = vec!["server", "project"];
    req.extend_from_slice(required);
    Command::with_args(id, title, Menu::File, obj(props, &req), move |v, args| {
        v.workflow(&need(args, "server")?, &need(args, "project")?, op, args)
    })
    .hidden()
    .describe(describe)
}

impl Extension for WorkCommands {
    fn name(&self) -> &'static str {
        "work"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::with_args(
                "work.list",
                "My work",
                Menu::File,
                obj(
                    json!({"refresh": {"type": "boolean", "description": "Reload from the library and the servers first"}}),
                    &[],
                ),
                |v, args| v.my_work(args["refresh"].as_bool().unwrap_or(false)),
            )
            .read_only()
            .hidden()
            .describe("My work, as the start screen shows it: the cases to review on this computer (library projects with a PHI check, with you as their reviewer) and on each signed-in server (cases assigned to you in a review workflow). Each case lists its slides' stages (check, review, second_look, signed_off), the next slide to review and the PHI findings; counts sum them up."),
        );
        r.add(
            Command::with_args(
                "work.open",
                "Open from My work",
                Menu::File,
                obj(
                    json!({
                        "server": {"type": "string", "description": "The server's URL or name; leave out for this computer's library"},
                        "project": {"type": "string", "description": "Project id"},
                        "slide": {"type": "string", "description": "Slide id; its decision sheet opens with it"}
                    }),
                    &["project"],
                ),
                |v, args| {
                    v.open_work(
                        opt_str(args, "server").as_deref(),
                        &need(args, "project")?,
                        opt_str(args, "slide").as_deref(),
                    )
                },
            )
            .hidden()
            .describe("Open a case's slide from My work: its project, then the slide, with the PHI decision sheet beside it."),
        );
        r.add(workflow_cmd(
            "workflow.status",
            "Workflow progress",
            "status",
            json!({"workflow": {"type": "string", "description": "Workflow id; leave out to list the project's workflows"}}),
            &[],
            "A server project's review workflows with their totals; with workflow, that one in full: each case with its assignee and its slides' stages, and each reviewer's share.",
        ).read_only());
        r.add(workflow_cmd(
            "workflow.progress",
            "Review progress",
            "progress",
            json!({"close": {"type": "boolean", "description": "Close the window instead"}}),
            &[],
            "Open the progress window for a server project's review workflows: stage totals, each case with its reviewer, second checker and slides, and each reviewer's share. Returns the workflows in full.",
        ));
        r.add(workflow_cmd(
            "workflow.create",
            "Set up a review workflow",
            "create",
            json!({
                "name": {"type": "string"},
                "reviewers": {"type": "array", "items": {"type": "string"}, "description": "Reviewers' logins; each must be able to annotate the project"},
                "cases": {"type": "array", "items": {"type": "string"}, "description": "Cases to cover; leave out for every case"},
                "protocol": {"type": "string", "description": "What reviewers should know, shown above the decision sheet"},
                "due": {"type": "string", "description": "Due date, YYYY-MM-DD"},
                "distribute": {"type": "boolean", "description": "Hand the cases out among the reviewers now"}
            }),
            &["name"],
            "Set up a PHI review workflow on a server project: its reviewers, the cases it covers (a case is the slides sharing a Case pair), guidance and a due date; distribute hands the cases out evenly by slide count. Needs the right to organise the project.",
        ));
        r.add(workflow_cmd(
            "workflow.assign",
            "Assign cases",
            "assign",
            json!({
                "workflow": {"type": "string", "description": WORKFLOW},
                "cases": {"type": "array", "items": {"type": "string"}},
                "assignee": {"type": ["string", "null"], "description": "A login, or null to take the cases back"}
            }),
            &["workflow", "cases"],
            "Give cases of a workflow to one reviewer, or take them back. Needs the right to organise the project.",
        ));
        r.add(workflow_cmd(
            "workflow.distribute",
            "Hand out cases",
            "distribute",
            json!({"workflow": {"type": "string", "description": WORKFLOW}}),
            &["workflow"],
            "Hand every unassigned case of a workflow to its reviewers, evenly by slide count. Needs the right to organise the project.",
        ));
    }
}
