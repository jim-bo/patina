//! Phase 7 commands: panes and layouts, links, registrations, the
//! registered overlay and the lens. Each forwards to the viewer's
//! [`patina_api::Compare`] so the menus, scripts and agents (over MCP)
//! share one path and one action log.

use patina_api::{Command, CommandResult, Extension, Menu, Registry, Value, Viewer, json};

pub struct CompareCommands;

fn op(v: &mut dyn Viewer, name: &str, args: &Value) -> CommandResult {
    match v.compare() {
        Some(c) => c.compare_op(name, args),
        None => Err("comparing slides is not available here".into()),
    }
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

fn point() -> Value {
    json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2})
}

/// A menu entry that runs `name` with fixed arguments.
fn preset(
    id: &'static str,
    label: &'static str,
    menu: Menu,
    name: &'static str,
    args: Value,
    description: &'static str,
) -> Command {
    Command::new(id, label, menu, move |v: &mut dyn Viewer| {
        if let Err(e) = op(v, name, &args) {
            v.notify_error(e);
        }
    })
    .needs_slide()
    .describe(description)
}

/// A hidden command with arguments that runs `name`.
fn with_args(
    id: &'static str,
    label: &'static str,
    menu: Menu,
    name: &'static str,
    params: Value,
    description: &'static str,
) -> Command {
    Command::with_args(id, label, menu, params, move |v, args| op(v, name, args))
        .describe(description)
        .hidden()
}

impl Extension for CompareCommands {
    fn name(&self) -> &'static str {
        "compare"
    }

    fn register(&self, r: &mut Registry) {
        // ---- Layouts and panes ----
        r.add(preset(
            "compare.layout-1x1",
            "Single pane",
            Menu::Compare,
            "layout",
            json!({"rows": 1, "cols": 1}),
            "Show only the main slide (pane 0).",
        ));
        r.add(preset(
            "compare.layout-1x2",
            "Two panes side by side",
            Menu::Compare,
            "layout",
            json!({"rows": 1, "cols": 2}),
            "Split the canvas into two panes; the main slide is pane 0.",
        ));
        r.add(preset(
            "compare.layout-2x2",
            "Four panes (2 × 2)",
            Menu::Compare,
            "layout",
            json!({"rows": 2, "cols": 2}),
            "Split the canvas into a 2 × 2 grid of panes.",
        ));
        r.add(
            with_args(
                "compare.layout",
                "Pane layout",
                Menu::Compare,
                "layout",
                obj(
                    json!({"rows": {"type": "integer", "minimum": 1, "maximum": 4},
                           "cols": {"type": "integer", "minimum": 1, "maximum": 4}}),
                    &["rows", "cols"],
                ),
                "Arrange the canvas as rows × cols panes. Pane 0 is the main slide; commands act on it unless they take a pane.",
            ),
        );
        r.add(with_args(
            "compare.open",
            "Open slide in pane",
            Menu::Compare,
            "open",
            obj(
                json!({"pane": {"type": "integer", "minimum": 0, "description": "Pane number; 0 replaces the main slide. Default 1."},
                       "slide": {"type": "string", "description": "Project slide id or name, or a slide file path"}}),
                &["slide"],
            ),
            "Show a slide in a pane, growing the layout if needed. Links and registrations apply at once.",
        ));
        r.add(
            with_args(
                "compare.select-pane",
                "Make a pane the active one",
                Menu::Compare,
                "select-pane",
                obj(
                    json!({"pane": {"type": "integer", "minimum": 0}}),
                    &["pane"],
                ),
                "Make a pane the active one, as pressing it does: the person's display keys and menu commands then act on its slide.",
            )
            .hidden(),
        );
        r.add(with_args(
            "compare.close",
            "Close pane",
            Menu::Compare,
            "close",
            obj(
                json!({"pane": {"type": "integer", "minimum": 1}}),
                &["pane"],
            ),
            "Empty a pane (1 and up).",
        ));
        r.add(
            with_args(
                "compare.view",
                "Set a pane's view",
                Menu::Compare,
                "view",
                obj(
                    json!({"pane": {"type": "integer", "minimum": 0},
                           "center_px": point(), "center_um": point(),
                           "zoom": {"type": "number", "description": "Screen points per level-0 pixel"}}),
                    &[],
                ),
                "Move one pane (level-0 pixels or microns) and zoom it; linked panes follow.",
            ),
        );
        r.add(
            Command::with_args("compare.state", "Compare state", Menu::Compare, obj(json!({}), &[]), |v, _| {
                v.compare_ref()
                    .map(|c| c.compare_state())
                    .ok_or_else(|| "comparing slides is not available here".into())
            })
            .read_only()
            .hidden()
            .describe("Layout, panes with their views and displays (channels, ranges, brightness), link mode, overlay, lens, registrations and the running registration. Change a pane's display with image.set-channel, image.adjust and the other display commands and `pane`."),
        );

        // ---- Links ----
        for (id, label, mode, desc) in [
            (
                "compare.link-off",
                "Unlink panes",
                "off",
                "Panes move independently.",
            ),
            (
                "compare.link-screen",
                "Link panes: same screen movement",
                "screen",
                "Every pane pans and zooms by the same screen amount (QuPath's synchronise).",
            ),
            (
                "compare.link-physical",
                "Link panes: same position in microns",
                "physical",
                "Panes show the same position and field of view in microns.",
            ),
            (
                "compare.link-offset",
                "Link panes: keep current offsets",
                "offset",
                "Panes keep their hand-set offsets (nudge a pane, then move them together).",
            ),
            (
                "compare.link-registered",
                "Link panes through registrations",
                "registered",
                "Panes follow each other through the project's registrations; unregistered pairs link physically.",
            ),
        ] {
            r.add(preset(
                id,
                label,
                Menu::Compare,
                "link",
                json!({"mode": mode}),
                desc,
            ));
        }
        r.add(preset(
            "compare.shared-cursor",
            "Shared cursor in linked panes",
            Menu::Compare,
            "link",
            json!({"cursor": true}),
            "Draw the pointer's matching position in every other pane.",
        ));
        r.add(with_args(
            "compare.link",
            "Link panes",
            Menu::Compare,
            "link",
            obj(
                json!({"mode": {"type": "string", "enum": ["off", "screen", "physical", "offset", "registered"]},
                       "cursor": {"type": "boolean", "description": "Shared cursor"}}),
                &[],
            ),
            "Choose how panes follow the pane being moved, and turn the shared cursor on or off.",
        ));
        r.add(with_args(
            "compare.nudge",
            "Nudge pane",
            Menu::Compare,
            "nudge",
            obj(
                json!({"pane": {"type": "integer", "minimum": 0},
                       "dx_um": {"type": "number"}, "dy_um": {"type": "number"},
                       "reset": {"type": "boolean"}}),
                &["pane"],
            ),
            "Shift a pane's offset in microns (offset link, or a correction on top of a registration).",
        ));

        r.add(
            with_args(
                "compare.map-point",
                "Map a point to another slide",
                Menu::Compare,
                "map-point",
                obj(
                    json!({"from": {"type": "string", "description": "Slide the point is on; default pane 0"},
                           "to": {"type": "string", "description": "Default pane 1"},
                           "point_px": point()}),
                    &["point_px"],
                ),
                "Where a point (level-0 pixels) on one slide lies on another, through the registration in use, with how far to trust it. Fails when the two are not registered.",
            )
            .read_only(),
        );

        // ---- Registrations ----
        r.add(preset(
            "registration.run-similarity",
            "Register panes (rigid)",
            Menu::Compare,
            "run",
            json!({"method": "similarity"}),
            "Register pane 1's slide onto pane 0's: features, RANSAC and a similarity transform (VALIS's rigid step).",
        ));
        r.add(preset(
            "registration.run-non-rigid",
            "Register panes (deformable)",
            Menu::Compare,
            "run",
            json!({"method": "non_rigid"}),
            "Register pane 1's slide onto pane 0's, then add a smooth deformable (non-rigid) field (after VALIS).",
        ));
        r.add(with_args(
            "registration.run",
            "Register slides",
            Menu::Compare,
            "run",
            obj(
                json!({"fixed": {"type": "string", "description": "Slide id, name or path; default pane 0"},
                       "moving": {"type": "string", "description": "Default pane 1, or the overlay slide"},
                       "method": {"type": "string", "enum": ["rigid", "similarity", "affine", "non_rigid"]},
                       "non_rigid_dim": {"type": "integer", "description": "Longest side for the deformable field (default 2048)"},
                       "continue_anyway": {"type": "boolean", "description": "Run the deformable step even when the slides could not be matched. Off by default: it can warp tissue into a convincing wrong answer"}}),
                &[],
            ),
            "Start an automatic registration in the background; poll registration.status. The result is saved in the project with a status: verified (with its error), not_verified or failed.",
        ));
        r.add(
            Command::with_args("registration.status", "Registration status", Menu::Compare, obj(json!({}), &[]), |v, a| op(v, "status", a))
                .read_only()
                .hidden()
                .describe("The running or last registration: state (running, with fraction and message; done, failed or cancelled), registration id, status (verified, not_verified, failed) and, only when verified, the error in microns that half (error_um) and 90% (error_p90_um) of the tissue is within, as upper limits held with 95% confidence. fit_residual_um is how closely the fit follows its own points, not an error."),
        );
        r.add(
            Command::with_args("registration.cancel", "Cancel registration", Menu::Compare, obj(json!({}), &[]), |v, a| op(v, "cancel", a))
                .hidden()
                .describe("Stop the running registration. Nothing is saved, and the slides' other registrations stay as they were."),
        );
        r.add(
            Command::with_args("registration.list", "Registrations", Menu::Compare, obj(json!({}), &[]), |v, a| op(v, "list", a))
                .read_only()
                .hidden()
                .describe("Every registration in the project with its slides, method, kind, status and, only when verified, its error in microns."),
        );
        r.add(with_args(
            "registration.delete",
            "Delete registration",
            Menu::Compare,
            "delete",
            obj(
                json!({"registration": {"type": "string"}}),
                &["registration"],
            ),
            "Delete a registration from the project.",
        ));
        r.add(preset(
            "registration.landmark-mode",
            "Place landmarks",
            Menu::Compare,
            "landmark-mode",
            json!({}),
            "Toggle landmark mode: click a point in pane 0, then the same point in another pane, to add a pair. The registration is fitted to them.",
        ));
        r.add(preset(
            "registration.check-mode",
            "Place check points",
            Menu::Compare,
            "landmark-mode",
            json!({"check": true}),
            "Toggle placing check points: click a point in pane 0, then the same point in another pane. They measure every registration of the two slides, and none is ever fitted to them.",
        ));
        r.add(with_args(
            "registration.add-check-point",
            "Add check point",
            Menu::Compare,
            "check-add",
            obj(
                json!({"fixed": {"type": "string", "description": "Default pane 0"},
                       "moving": {"type": "string", "description": "Default pane 1, or the overlay slide"},
                       "fixed_px": point(), "moving_px": point()}),
                &["fixed_px", "moving_px"],
            ),
            "Add one matching point (level-0 pixels) that only checks registrations. No transform changes. With 5 or more, every registration between the two slides, deformable ones too, gets its error measured there. Choose points by looking at the tissue, not by mapping one slide's point through the registration being checked.",
        ));
        r.add(with_args(
            "registration.remove-check-point",
            "Remove check point",
            Menu::Compare,
            "check-remove",
            obj(
                json!({"fixed": {"type": "string"}, "moving": {"type": "string"},
                       "index": {"type": "integer", "minimum": 0, "description": "Counted from 0, in the order placed"}}),
                &["index"],
            ),
            "Remove a check point between two slides.",
        ));
        r.add(
            with_args(
                "registration.check-points",
                "Check points",
                Menu::Compare,
                "check-list",
                obj(
                    json!({"fixed": {"type": "string"}, "moving": {"type": "string"}}),
                    &[],
                ),
                "The check points between two slides, and how far off each registration of the two is at every one, in microns.",
            )
            .read_only(),
        );
        r.add(with_args(
            "registration.add-landmark",
            "Add landmark pair",
            Menu::Compare,
            "landmark-add",
            obj(
                json!({"fixed": {"type": "string"}, "moving": {"type": "string"},
                       "registration": {"type": "string"},
                       "fixed_px": point(), "moving_px": point()}),
                &["fixed_px", "moving_px"],
            ),
            "Add a landmark pair (level-0 pixels) and refit: translation for 1 pair, similarity for 2, affine for 3+. Returns residuals in microns: how closely the fit follows these points, not its error elsewhere.",
        ));
        r.add(with_args(
            "registration.remove-landmark",
            "Remove landmark pair",
            Menu::Compare,
            "landmark-remove",
            obj(
                json!({"registration": {"type": "string"}, "index": {"type": "integer", "minimum": 0}}),
                &["registration", "index"],
            ),
            "Remove a landmark pair by index and refit.",
        ));
        r.add(with_args(
            "registration.import",
            "Import registration",
            Menu::Compare,
            "import",
            obj(
                json!({"path": {"type": "string"},
                       "format": {"type": "string", "enum": ["csv", "json"]},
                       "check": {"type": "boolean", "description": "Read the CSV's points as check points: measured against, never fitted to"},
                       "fixed": {"type": "string"}, "moving": {"type": "string"}}),
                &["path"],
            ),
            "Import landmarks (CSV: moving_x,moving_y,fixed_x,fixed_y) or a Patina transform or registration (JSON).",
        ));
        r.add(with_args(
            "registration.use",
            "Use a registration made elsewhere",
            Menu::Compare,
            "use",
            obj(
                json!({"record": {"type": "object", "description": "A registration as registration.export writes it, with fixed and moving naming two slides of the project"}}),
                &["record"],
            ),
            "Use a registration made elsewhere for two of the project's slides, until Patina closes. Nothing is saved, so it works on projects that can only be looked at. registration.delete puts it away.",
        ));
        r.add(with_args(
            "registration.export",
            "Export registration",
            Menu::Compare,
            "export",
            obj(
                json!({"registration": {"type": "string"}, "path": {"type": "string"}}),
                &["registration", "path"],
            ),
            "Write a registration (transform, landmarks, error) as JSON.",
        ));

        r.add(
            Command::new("registration.review", "Check registrations…", Menu::Compare, |v: &mut dyn Viewer| {
                if let Err(e) = op(v, "review", &json!({})) {
                    v.notify_error(e);
                }
            })
            .needs_project()
            .describe("Go through the project's registrations in one window: failed and unverified pairs first, with a picture of each to judge it by."),
        );
        r.add(
            Command::with_args(
                "registration.worklist",
                "Registrations to check",
                Menu::Compare,
                obj(json!({"status": {"type": "string", "enum": ["failed", "not_verified", "verified"], "description": "Only these"}}), &[]),
                |v, a| op(v, "worklist", a),
            )
            .needs_project()
            .read_only()
            .hidden()
            .describe("Every pair of slides that has been registered, once each with the registration in use, in the order to check them: failed, then not verified, then verified: those with part of the tissue unmatched, then the largest error first. Counts say how many of each there are. See one with registration.picture."),
        );
        r.add(
            with_args(
                "registration.picture",
                "Picture of a registration",
                Menu::Compare,
                "picture",
                obj(
                    json!({"registration": {"type": "string"},
                           "path": {"type": "string", "description": "PNG file to write"}}),
                    &["registration", "path"],
                ),
                "Write one picture to judge a registration by: the whole tissue with the nuclei of the fixed slide in magenta and of the moved slide in green (white where they agree), each slide alone, and four places up close, the one furthest off first. Drawn in the background: while state is drawing, wait and call again; written gives the file once it is there, with each place's position and how far off it is. A place counts in places_matched however far off its match is: go by within_5_um, within_30_um (beyond 5 µm) and further_off, which are null for slides with no pixel size.",
            )
            .needs_project(),
        );
        r.add(
            with_args(
                "registration.show",
                "Show a registration",
                Menu::Compare,
                "show",
                obj(
                    json!({"registration": {"type": "string"},
                           "at": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "Go to this place on the fixed slide, level-0 pixels"}}),
                    &["registration"],
                ),
                "Open a registration's two slides side by side, linked through the registration.",
            )
            .needs_project(),
        );

        // ---- Overlay and lens ----
        r.add(with_args(
            "compare.overlay",
            "Registered overlay",
            Menu::Compare,
            "overlay",
            obj(
                json!({"slide": {"type": "string", "description": "Slide to draw over pane 0"},
                       "registration": {"type": "string", "description": "Default: the best registration between the two"},
                       "opacity": {"type": "number", "minimum": 0, "maximum": 1},
                       "visible": {"type": "boolean"},
                       "remove": {"type": "boolean"}}),
                &[],
            ),
            "Draw another slide over pane 0 through a registration (warped for deformable), with an opacity.",
        ));
        r.add(preset(
            "compare.lens-registered",
            "Lens: registered slide",
            Menu::Compare,
            "lens",
            json!({"mode": "registered"}),
            "A circular lens at the pointer, over any pane: over the main slide it shows the second slide, over another pane the main one, with how far to trust the registration on its rim.",
        ));
        r.add(preset(
            "compare.lens-split",
            "Lens: split",
            Menu::Compare,
            "lens",
            json!({"mode": "split"}),
            "A split lens: the other slide in the right half, the pane's own in the left.",
        ));
        r.add(preset(
            "compare.lens-off",
            "Lens off (compare)",
            Menu::Compare,
            "lens",
            json!({"off": true}),
            "Hide the registered-image lens.",
        ));
        r.add(with_args(
            "compare.lens",
            "Registered-image lens",
            Menu::Compare,
            "lens",
            obj(
                json!({"mode": {"type": "string", "enum": ["registered", "split", "magnifier"]},
                       "radius": {"type": "number", "description": "Screen points"},
                       "magnification": {"type": "number"},
                       "at": {"description": "Pin at level-0 [x, y] of the slide in `pane`; null follows the pointer over any pane", "oneOf": [point(), {"type": "null"}]},
                       "pane": {"type": "integer", "minimum": 0, "description": "The pane `at` is in; default 0"},
                       "off": {"type": "boolean"}}),
                &[],
            ),
            "Show a lens over the pane under the pointer: the other slide (the second one over the main slide, the main one over any other pane), a split view, or a magnifier. Pin it with `at` and `pane` for screenshots.",
        ));
    }
}
