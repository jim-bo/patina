//! My work and review workflows: the start screen's list of cases to
//! review, opening one, and (for a project owner) setting up a workflow on
//! a server project and handing its cases out. Agents reach the same
//! commands over MCP. See `docs/workflows.md`.

use patina_api::{Command, Extension, Menu, Registry, Value, json};

pub struct WorkCommands;

/// The built-in templates' summaries, as `workflow.templates` returns them.
pub fn template_list() -> Value {
    json!(
        patina_core::workflow::offered()
            .iter()
            .map(|t| patina_core::workflow::TemplateSummary::of(t, true))
            .collect::<Vec<_>>()
    )
}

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

const SERVER: &str = "The server's URL or name, as server.list shows it, or local for a project in this computer's slide library";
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
    Command::with_args(
        id,
        title,
        Menu::Workflows,
        obj(props, &req),
        move |v, args| v.workflow(&need(args, "server")?, &need(args, "project")?, op, args),
    )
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
        r.add(
            Command::with_args(
                "workflow.my-work",
                "My work…",
                Menu::Workflows,
                obj(
                    json!({"close": {"type": "boolean", "description": "Close the window instead"}}),
                    &[],
                ),
                |v, args| v.workflow_window("my-work", args["close"].as_bool() != Some(true), None),
            )
            .describe("Open the My work window: every case handed to you, on this computer and on each signed-in server, with its slides' stages and a button that opens the next slide to review. Returns My work as work.list does."),
        );
        r.add(
            Command::with_args(
                "workflow.templates",
                "Templates…",
                Menu::Workflows,
                obj(
                    json!({
                        "template": {"type": "string", "description": "Template id to show first, such as slide-qc"},
                        "close": {"type": "boolean", "description": "Close the window instead"}
                    }),
                    &[],
                ),
                |v, args| {
                    v.workflow_window(
                        "templates",
                        args["close"].as_bool() != Some(true),
                        opt_str(args, "template").as_deref(),
                    )
                },
            )
            .describe("Open the Templates window: the workflows Patina knows (PHI review, slide QC, H&E tumour segmentation, ImmunoProfile-style mIF, cyclic multiplex, debris clean-up), each step with who does it, what it runs and whether a published workflow states it. Only templates whose commands all exist can run; the rest are drafts. Returns the templates' summaries."),
        );
        r.add(
            Command::with_args(
                "workflow.template",
                "Show a workflow template",
                Menu::Workflows,
                obj(
                    json!({"template": {"type": "string", "description": "Template id, optionally with @version"}}),
                    &["template"],
                ),
                |_, args| patina_core::workflow::detail(&need(args, "template")?),
            )
            .read_only()
            .hidden()
            .describe("One workflow template in full: its steps (kind auto, human, gate or review; command or sheet; role; needs; source and citation), run order, problems and TOML text."),
        );
        r.add(
            Command::with_args(
                "workflow.check-template",
                "Check a workflow template",
                Menu::Workflows,
                obj(
                    json!({"toml": {"type": "string", "description": "The template as TOML, in the format workflow.template returns"}}),
                    &["toml"],
                ),
                |_, args| Ok(patina_core::workflow::check_text(&need(args, "toml")?)),
            )
            .read_only()
            .hidden()
            .describe("Check a workflow template's TOML without saving it: ok is false when it would not load (unknown steps in needs, a cycle, a bad condition, a person's step without a sheet), runnable is false while a step names a command Patina does not have yet."),
        );
        r.add(workflow_cmd(
            "workflow.status",
            "Workflow progress",
            "status",
            json!({"workflow": {"type": "string", "description": "Workflow id; leave out to list the project's workflows"}}),
            &[],
            "A server project's workflows with their totals; with workflow, that one in full: each case with its assignee and its slides' stages, each reviewer's share, and grid: the template's steps with each slide's state in each step.",
        ).read_only());
        r.add(workflow_cmd(
            "workflow.progress",
            "Review progress",
            "progress",
            json!({"close": {"type": "boolean", "description": "Close the window instead"}}),
            &[],
            "Open the progress window for a server project's workflows: the template's steps with how many slides are done in each, stage totals, each case with its reviewer, second checker and slides, and each reviewer's share. Returns the workflows in full.",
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
                "distribute": {"type": "boolean", "description": "Hand the cases out among the reviewers now"},
                "template": {"type": "string", "description": "The workflow to follow: phi-review (default) or slide-qc; see workflow.templates"},
                "settings": {"type": "object", "description": "Values for the template's settings, such as min_tissue_mm2"}
            }),
            &["name"],
            "Set up a workflow on a server project (PHI review unless template names another, such as slide-qc): its reviewers, the cases it covers (a case is the slides sharing a Case pair), guidance and a due date; distribute hands the cases out evenly by slide count. Needs the right to organise the project.",
        ));
        r.add(workflow_cmd(
            "workflow.run",
            "Run workflow steps",
            "run",
            json!({
                "workflow": {"type": "string", "description": WORKFLOW},
                "step": {"type": "string", "description": "One automatic step; leave out for all"},
                "slides": {"type": "array", "items": {"type": "string"}, "description": "Slide ids; leave out for every slide of the run"}
            }),
            &["workflow"],
            "Run a server workflow's automatic steps (slide QC, the PHI check) on the slides where they are ready, in background jobs on the server. Returns the jobs started.",
        ));
        r.add(workflow_cmd(
            "workflow.tasks",
            "Workflow tasks on a slide",
            "tasks",
            json!({"slide": {"type": "string", "description": "Slide id; the open slide when left out"}}),
            &[],
            "The person steps of a server project's workflows on a slide (the QC check, say): each with its state, its sheet's items and the answers so far. They show beside the open slide.",
        ));
        r.add(
            Command::with_args(
                "workflow.answer",
                "Answer a workflow step",
                Menu::Workflows,
                obj(
                    json!({
                        "server": {"type": "string", "description": SERVER},
                        "project": {"type": "string", "description": PROJECT},
                        "workflow": {"type": "string", "description": WORKFLOW},
                        "slide": {"type": "string", "description": "Slide id"},
                        "step": {"type": "string", "description": "The step, from workflow.tasks"},
                        "answers": {"type": "object", "description": "Item id to answer, as workflow.tasks lists the items"}
                    }),
                    &["server", "project", "workflow", "slide", "step", "answers"],
                ),
                |v, args| {
                    // Who answers is the caller's source, never an argument.
                    let mut args = args.clone();
                    args["agent"] = json!(!v.by_person());
                    v.workflow(&need(&args, "server")?, &need(&args, "project")?, "answer", &args)
                },
            )
            .hidden()
            .describe("Answers to a workflow step's sheet on one slide, as workflow.tasks lists its items. An agent or script may answer the steps a template opens to agents (sign_off = \"any\": drawing ROIs, setting gates, cut-offs) and its answer is recorded as an agent's; sign-offs and reviews stay a person's and are refused."),
        );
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
