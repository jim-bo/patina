# My work and review workflows

A PHI review is a lot of slides and usually more than one person. A
**workflow** says who reviews which cases of a project; each person's
**My work** list, at the top of the start screen, shows the cases that are
theirs, how far each has got and what to open next. Opening a case's slide
opens its PHI decision sheet ([review.md](review.md#the-phi-decision-sheet)),
and signing slides off is what moves a case along.

![My work on the start screen](screenshots/my-work-start-screen.png)

## My work

My work lists cases, not slides. A **case** is the slides that share a
`Case` key-value pair (set when slides are registered with their case, or
by hand); a slide without one is a case of its own. Cases are the unit
people are handed because a case's slides share a label style and a patient,
and are released together.

At the top are counts: slides to review, second looks (someone answered
*Unsure*), slides still waiting for the PHI check, and slides signed off.
Then one row per case:

| Column | What it shows |
| --- | --- |
| Case | The case name |
| Project | The project, and the workflow's name on a server |
| Slides | One dot per slide coloured by stage (grey: waiting for the check, blue: to review, amber: second look, green: signed off), and signed off / total |
| Found | The PHI check's findings across the case |
| Stage | The case's stage: the earliest of its slides that is not signed off, and the due date |
| Continue | Opens the next slide to review (second looks first) with its decision sheet; a finished case has **Open** |

Open cases come first (second looks, then those with the most left to do);
signed-off cases are hidden behind **Show signed-off cases**. **Refresh**
reloads the list.

Progress is not stored separately: each slide's stage is read from the pairs
the PHI check and the decision sheet already write (`PHI check`/`PHI report`
under the `phi` source, `review.decision` and `review.outcome` under
`review`), so a slide signed off in the desktop viewer, on the server or by
another reviewer counts the same everywhere.

### On this computer

The slide library has no workflows to set up: each library project has one
implicit workflow with you as its only reviewer. Its cases on My work are
those with a slide the PHI check has seen or that is tagged `needs-review`,
with all their slides; a library of slides nobody has checked is not work.

### On a server

Under a server in **Sources**, My work lists the cases assigned to you in
that server's workflows, above the projects. A case drops off your list if
you lose access to its project.

## Setting up a workflow (server projects)

A project owner (anyone who may organise the project) clicks
**Set up review…** beside a project in the server's project list, or runs
`workflow.create`:

- **Name**, such as "PHI review, batch 1".
- **Reviewers**: logins of people who may annotate the project (answering
  the decision sheet is annotating). Anyone else is refused with the reason.
- **Due** date (optional) and **Guidance**: what reviewers should know, such
  as "Our IRB treats scanner serials as identifiers". It shows on hover in
  My work.
- **Hand the cases out evenly now**: each unassigned case goes to the
  reviewer with the fewest slides so far, biggest cases first, as CVAT's
  "distribute among users" does.

A workflow covers every case in the project, new ones included, unless it
lists its cases. Cases can be moved between reviewers or taken back at any
time (`workflow.assign`), and the unassigned ones handed out again
(`workflow.distribute`); the slides' answers and sign-offs stay with the
slides. Every change is in the audit log.

Agents may set up workflows and assign cases too, over the server's MCP
(`create_workflow`, `assign_cases`, `distribute_cases`, `workflow_status`,
`my_work`) or through the desktop app's commands. Only a person signs a
slide off.

## Stages

| Stage | Meaning |
| --- | --- |
| `check` | Waiting for Patina's PHI check |
| `review` | Checked; a person has to answer its decision sheet |
| `second_look` | Someone was unsure and sent it for a second look |
| `signed_off` | A person signed it off; its PHI status is `contains_phi` or `deidentified` |

## Commands

| Command | What it does |
| --- | --- |
| `work.list` | My work for this computer (`local`) and each signed-in server (`servers`); `refresh: true` reloads first |
| `work.open` | Open a case's slide: `project`, `slide`, and `server` for a server project |
| `workflow.status` | A server project's workflows with totals; with `workflow`, every case, its assignee and its slides' stages, and each reviewer's share |
| `workflow.create` | Set up a workflow: `name`, `reviewers`, `cases`, `protocol`, `due`, `distribute` |
| `workflow.assign` | Give `cases` to `assignee`, or take them back with `assignee: null` |
| `workflow.distribute` | Hand the unassigned cases to the workflow's reviewers |

## Server routes

| Route | MCP tool | What it does |
| --- | --- | --- |
| `GET /api/v1/my-work` | `my_work` | The caller's cases in every workflow, open ones first, with counts |
| `GET /api/v1/projects/{p}/workflows` | `workflow_status` | The project's workflows with their totals (`summary`) |
| `POST .../workflows` | `create_workflow` | Create one; needs the right to organise |
| `GET .../workflows/{w}` | `workflow_status` | One workflow: `case_rows` (each case with its slides' stages and assignee) and `reviewer_rows` |
| `PATCH .../workflows/{w}` | | Change the name, reviewers, protocol, due date or cases (`all_cases: true` covers every case again) |
| `DELETE .../workflows/{w}` | | Remove it; the slides' answers and sign-offs stay |
| `POST .../workflows/{w}/assign` | `assign_cases` | `{cases, assignee}`; at most 1000 cases per call |
| `POST .../workflows/{w}/distribute` | `distribute_cases` | Hand out the unassigned cases, optionally among other `reviewers` |

Workflows are kept in the server database (`workflow` and `workflow_case`
tables, added when the server starts); the rules live in
`patina_core::work`, so the desktop start screen and the server agree.

## Not yet

The owner's **Workflows** page with progress across cases and reviewers, a
second check on a sample of slides with send-back, and de-identified copies
from signed-off answers are the next steps; see the plan.
