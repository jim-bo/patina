//! My work and review workflows: the start screen's list of cases to
//! review, opening one, and (for a project owner) setting up a workflow on
//! a server project and handing its cases out. Agents reach the same
//! commands over MCP. See `docs/workflows.md`.

use patina_api::{Command, Extension, Key, Menu, Registry, Value, json};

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
    Command::with_args(id, title, Menu::Review, obj(props, &req), move |v, args| {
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
                    json!({"refresh": {"type": "boolean", "description": "Reload from the library and the servers first (default true; false gives what the start screen last showed)"}}),
                    &[],
                ),
                // Current by default: a cached list disagreed with review
                // mode right after slides were added (N28, N55).
                |v, args| v.my_work(args["refresh"].as_bool().unwrap_or(true)),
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
                        "slide": {"type": "string", "description": "Slide id; its decision sheet opens with it"},
                        "notes": {"type": "boolean", "description": "Open the Notes panel too, for the agents' findings and questions"}
                    }),
                    &["project"],
                ),
                |v, args| {
                    let out = v.open_work(
                        opt_str(args, "server").as_deref(),
                        &need(args, "project")?,
                        opt_str(args, "slide").as_deref(),
                    )?;
                    if args["notes"].as_bool() == Some(true) {
                        v.set_layer_visible(patina_api::Layer::NotesPanel, true);
                    }
                    Ok(out)
                },
            )
            .hidden()
            .describe("Open a case's slide from My work: its project, then the slide, with the PHI decision sheet beside it."),
        );
        // ---- review mode (crate::review_mode, docs/review-mode.md) ----
        r.add(
            Command::with_args(
                "work.enter",
                "Review mode",
                Menu::Review,
                obj(
                    json!({
                        "server": {"type": "string", "description": "The server's URL or name; leave out (or local) for this computer's library"},
                        "workflow": {"type": "string", "description": "Workflow id; leave out for every case of yours on that store (the library's cases are one PHI review across its projects)"},
                        "project": {"type": "string", "description": "Project id of the case to open first"},
                        "case": {"type": "string", "description": "The case to open first; leave out for the first that needs you"},
                        "role": {"type": "string", "enum": ["review", "second_check"], "description": "Which of your parts in the case, when you have both"},
                        "slide": {"type": "string", "description": "A slide to open first"}
                    }),
                    &[],
                ),
                |v, args| v.work_mode("enter", args),
            )
            .hidden()
            .describe("Enter review mode: work through the cases a workflow hands you. A case bar stays across the top with every case coloured by stage, case N of M, counts and progress; clicking a case opens it in place, even in another project. After Sign off, Send for a second look or a second check, the next slide that needs you opens (the case's next slide, then the next case) unless that is turned off. My work's Continue enters it. Returns the position as work.position does."),
        );
        r.add(
            Command::with_args(
                "work.position",
                "Review mode position",
                Menu::Review,
                obj(
                    json!({"refresh": {"type": "boolean", "description": "Read the cases again from the library or server first"}}),
                    &[],
                ),
                |v, args| v.work_mode("position", args),
            )
            .read_only()
            .hidden()
            .describe("Where review mode stands: the workflow, the open case (index of total, its slides and their stages), every case with its stage, counts by stage, cases done, whether anything is left, whether moving on after sign-off is on, and what moving on last did. active is false outside the mode."),
        );
        let nav: [(&'static str, &'static str, &'static str, Key, &'static str); 4] = [
            (
                "work.next-case",
                "Next case",
                "next-case",
                Key::ArrowDown,
                "Open the next case in review mode's bar (wrapping), at its first slide that needs you.",
            ),
            (
                "work.previous-case",
                "Previous case",
                "previous-case",
                Key::ArrowUp,
                "Open the previous case in review mode's bar (wrapping), at its first slide that needs you.",
            ),
            (
                "work.next-slide",
                "Next slide in case",
                "next-slide",
                Key::PageDown,
                "Open the open case's next slide (wrapping).",
            ),
            (
                "work.previous-slide",
                "Previous slide in case",
                "previous-slide",
                Key::PageUp,
                "Open the open case's previous slide (wrapping).",
            ),
        ];
        for (id, label, op, key, desc) in nav {
            r.add(
                Command::with_args(
                    id,
                    label,
                    Menu::Review,
                    json!({"type": "object"}),
                    move |v, args| v.work_mode(op, args),
                )
                .needs_work_mode()
                .shortcut(crate::review_mode::CASE_MODIFIERS, key)
                .describe(desc),
            );
        }
        r.add(
            Command::with_args(
                "work.case-view",
                "Case view",
                Menu::Review,
                obj(
                    json!({"show": {"type": "boolean", "description": "Show it (true) or go back to the slide (false); left out, the other way round"},
                        "all_channels": {"type": "boolean", "description": "Draw every channel of multichannel slides (true), or only those a slide opens with (false). Kept from case to case"}}),
                    &[],
                ),
                |v, args| v.work_mode("case-view", args),
            )
            .needs_work_mode()
            .shortcut(crate::review_mode::CASE_MODIFIERS, crate::review_mode::GRID_KEY)
            .describe("Show every slide of review mode's open case on one screen: overviews with the boxes on them, the agent's tier, and whether each slide is signed off, ready to approve, or in the way and why. Clicking one opens it. Next and previous case keep the view. Returns what the tiles say (loading while they are read), with the channels each picture leaves out (channels_not_shown): writing can be in one channel only."),
        );
        r.add(
            Command::with_args(
                "work.approve-case",
                "Approve case",
                Menu::Review,
                obj(
                    json!({
                        "note": {"type": "string"},
                        "advance": {"type": "boolean", "description": "Open the next case afterwards; left out, as Move on after sign-off is set"}
                    }),
                    &[],
                ),
                |v, args| v.work_mode("approve-case", args),
            )
            .needs_work_mode()
            .shortcut(crate::review_mode::CASE_MODIFIERS, crate::review_mode::APPROVE_KEY)
            .describe("Sign off every slide of the open case not signed off yet, each as deidentified, taking the suggestions on unanswered items as the person's answers, then open the next case. All or nothing: refused, naming each slide in the way, while an item is unanswered or unsure, something must be removed, a slide waits for a second look or was flagged by an agent (tier look or text), or a file changed since its check; and until every slide has been on screen, opened or in the case view, which it then shows. A person's to do."),
        );
        r.add(
            Command::with_args(
                "work.open-case",
                "Open a case in review mode",
                Menu::Review,
                obj(
                    json!({
                        "case": {"type": "string"},
                        "project": {"type": "string", "description": "Project id, when two projects have a case of that name"},
                        "role": {"type": "string", "enum": ["review", "second_check"]},
                        "slide": {"type": "string", "description": "One of the case's slides; leave out for the first that needs you"}
                    }),
                    &[],
                ),
                |v, args| v.work_mode("open-case", args),
            )
            .hidden()
            .needs_work_mode()
            .describe("Open one of review mode's cases in place, as clicking it in the case bar does: its first slide that needs you, or slide."),
        );
        r.add(
            Command::with_args(
                "work.stay",
                "Stay on the slide just finished",
                Menu::Review,
                json!({"type": "object"}),
                |v, args| v.work_mode("stay", args),
            )
            .hidden()
            .needs_work_mode()
            .describe("Go back to the slide review mode moved on from after a sign-off."),
        );
        r.add(
            Command::with_args(
                "work.auto-advance",
                "Move on after sign-off",
                Menu::Review,
                obj(json!({"on": {"type": "boolean"}}), &["on"]),
                |v, args| v.work_mode("auto-advance", args),
            )
            .hidden()
            .describe("Turn moving on after a sign-off on or off (on unless turned off; kept between sessions). Off, the slide stays open after Sign off and Send for a second look."),
        );
        r.add(
            Command::with_args(
                "work.risk-first",
                "Riskiest cases first",
                Menu::Review,
                obj(json!({"on": {"type": "boolean"}}), &["on"]),
                |v, args| v.work_mode("risk-first", args),
            )
            .hidden()
            .describe("Order review mode's cases by risk, from the PHI check and an agent's triage together, riskiest first (off unless turned on; kept between sessions). Off, by project and case. Changing it re-orders the case bar; the open slide stays open."),
        );
        r.add(
            Command::with_args(
                "work.summary",
                "Review summary",
                Menu::Review,
                obj(
                    json!({"show": {"type": "boolean", "description": "Show (true) or close (false) the summary window"}}),
                    &[],
                ),
                |v, args| v.work_mode("summary", args),
            )
            .needs_work_mode()
            .describe("Review mode's summary: cases and slides, how many signed off, of those how many contain PHI (still needing a de-identified copy vs copied) and how many are de-identified as they stand, second looks, slides sent back and second checks; finished when nothing is left. It shows by itself at the end."),
        );
        r.add(
            Command::with_args(
                "work.leave",
                "Back to My work",
                Menu::Review,
                json!({"type": "object"}),
                |v, args| v.work_mode("leave", args),
            )
            .needs_work_mode()
            .describe("Leave review mode: close the case and show My work, read again from the library and the servers. Returns My work as work.list does."),
        );
        r.add(
            Command::with_args(
                "workflow.my-work",
                "My work…",
                Menu::Review,
                obj(
                    json!({
                "close": {"type": "boolean", "description": "Close the window instead"},
                "docked": {"type": "boolean", "description": "Show it in the project's Workflows tab rather than a window"}
            }),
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
                Menu::Review,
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
                Menu::Review,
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
                Menu::Review,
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
            "work.sign-off-clean",
            "Sign off slides with nothing found",
            "sign-off-clean",
            json!({
                "slides": {"type": "array", "items": {"type": "string"}, "description": "Slide ids"},
                "note": {"type": "string"}
            }),
            &["slides"],
            "Sign off, together, the named slides of a project whose PHI check found nothing (an empty decision sheet), each as deidentified, as signing each off would; the rest are skipped with a reason. My work's Sign off button. A person's to do.",
        ));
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
            json!({
                "close": {"type": "boolean", "description": "Close the window instead"},
                "docked": {"type": "boolean", "description": "Show it in the project's Workflows tab rather than a window"}
            }),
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
                Menu::Review,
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
                    let person = v.by_person();
                    args["agent"] = json!(!person);
                    let mut out = v.workflow(
                        &need(&args, "server")?,
                        &need(&args, "project")?,
                        "answer",
                        &args,
                    )?;
                    // In review mode a person's answer moves on, as a
                    // sign-off does: the next slide that needs them opens.
                    if person && v.in_work_mode() {
                        let slide = need(&args, "slide")?;
                        out["mode"] =
                            v.work_mode("after-done", &json!({ "slide": slide, "what": "Checked" }))?;
                    }
                    Ok(out)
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
