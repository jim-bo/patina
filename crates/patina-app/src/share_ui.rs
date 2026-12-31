//! The Share dialog of a project on a server: who can open it and why,
//! sharing it with people and groups, answering who asked for access, and
//! reading it independently. The server decides everything here; the dialog
//! only offers what the person may do.

use std::collections::HashMap;
use std::sync::Arc;

use patina_core::{GroupRole, PermissionLevel};
use patina_remote::store::{Found, ProjectSharing, Share, Sharing, Who};
use patina_remote::{Person, Reading, ServerStore};
use serde_json::{Value, json};

use crate::loader::Job;
use crate::project::Session;

/// What a project can be shared for.
const LEVELS: [PermissionLevel; 3] = [
    PermissionLevel::ReadOnly,
    PermissionLevel::ReadAnnotate,
    PermissionLevel::ReadWrite,
];

fn can(l: PermissionLevel) -> &'static str {
    match l {
        PermissionLevel::Private => "No access",
        PermissionLevel::ReadOnly => "Can view",
        PermissionLevel::ReadAnnotate => "Can annotate",
        PermissionLevel::ReadWrite => "Can edit",
    }
}

fn named(w: &Who) -> String {
    match w {
        Who::Person(p) => p.name().to_owned(),
        Who::Group(g) => format!("the group {g}"),
    }
}

/// A change to who can open the project.
#[derive(Debug, Clone, PartialEq)]
enum Change {
    Give(Who, PermissionLevel),
    Stop(Who),
    /// Turn down who asked for access.
    TurnDown(Who),
    /// The person's own share.
    Leave(Who),
    ReadAlone(bool),
}

impl Change {
    /// What to say once it is made.
    fn said(&self) -> String {
        match self {
            Self::Give(w, l) => format!("{} {}", named(w), can(*l).to_lowercase()),
            Self::Stop(w) => format!("No longer shared with {}", named(w)),
            Self::TurnDown(w) => format!("Turned down {}. They can ask again.", named(w)),
            Self::Leave(_) => String::new(),
            Self::ReadAlone(true) => "Read independently from now on".into(),
            Self::ReadAlone(false) => "Everyone sees each other's outlines and notes again".into(),
        }
    }

    /// What puts back how `now` is, where that can be done.
    fn undo(&self, now: &ProjectSharing) -> Option<Change> {
        let (Self::Give(w, _) | Self::Stop(w)) = self else {
            return None;
        };
        let had = now.shares.iter().find(|s| s.who().as_ref() == Some(w));
        match had {
            Some(s) => Some(Self::Give(w.clone(), s.level)),
            None => Some(Self::Stop(w.clone())),
        }
    }

    fn make(&self, s: &ServerStore, project: &str) -> patina_core::Result<()> {
        match self {
            Self::Give(w, l) => s.share(project, w, *l).map(|_| ()),
            Self::Stop(w) | Self::TurnDown(w) | Self::Leave(w) => s.unshare(project, w),
            Self::ReadAlone(on) => s.read_independently(project, *on).map(|_| ()),
        }
    }
}

type State = (ProjectSharing, Option<Reading>);

/// What a job brought back: how things are now, unless the person left.
type Done = Result<Option<State>, String>;

fn read(s: &ServerStore, project: &str) -> Done {
    let now = s.sharing(project).map_err(|e| e.to_string())?;
    // An older server knows no independent reading.
    Ok(Some((now, s.reading(project).ok())))
}

#[derive(Default)]
pub struct ShareBox {
    state: Option<State>,
    job: Option<(Option<Change>, Job<Done>)>,
    error: Option<String>,
    /// What just happened, and what takes it back.
    said: Option<(String, Option<Change>)>,
    query: String,
    found: Option<Result<Found, String>>,
    find: Option<Job<Result<Found, String>>>,
    /// What `found` or `find` is for.
    asked: String,
    /// When the words last changed, to ask only once they rest.
    typed: f64,
    picked: Option<Who>,
    level: Option<PermissionLevel>,
    /// What those who asked are given, by login.
    given: HashMap<String, PermissionLevel>,
    /// Asking whether to stop reading independently.
    ending: bool,
    /// Asking whether to leave the project.
    leaving: bool,
}

/// Open the dialog, if the project is one that can be shared.
pub fn open(p: &mut Session, ctx: &egui::Context) -> Result<(), String> {
    let server = p.server.clone().filter(|s| !s.is_anonymous());
    let server = server.ok_or("only a project on a server can be shared")?;
    if server.single_user() {
        p.together.share = Some(ShareBox::default());
        return Ok(());
    }
    let id = p.id.clone();
    p.together.share = Some(ShareBox {
        job: Some((None, Job::spawn(ctx, move || read(&server, &id)))),
        ..Default::default()
    });
    Ok(())
}

/// The levels that give `w` more than it has from the project's group.
fn choices(now: &ProjectSharing, w: &Who) -> Vec<PermissionLevel> {
    let inside = match w {
        Who::Person(p) => now.members.iter().any(|m| m.login == p.login),
        Who::Group(g) => *g == now.group.name,
    };
    LEVELS
        .into_iter()
        .filter(|l| !inside || *l > now.group.level)
        .collect()
}

/// Why sharing with `w` would change nothing.
fn pointless(now: &ProjectSharing, w: &Who) -> Option<String> {
    let group = &now.group.name;
    if let Who::Person(p) = w {
        if p.login == now.owner.login {
            return Some(format!("{} owns this project.", p.name()));
        }
        let owner =
            |m: &patina_remote::store::Member| m.login == p.login && m.role == GroupRole::Owner;
        if now.members.iter().any(owner) {
            return Some(format!(
                "{} can do everything here already, as an owner of the group {group}.",
                p.name()
            ));
        }
    }
    choices(now, w)
        .is_empty()
        .then(|| format!("Everyone in {group} can edit this project already."))
}

fn level_box(
    ui: &mut egui::Ui,
    who: &str,
    level: &mut PermissionLevel,
    offered: &[PermissionLevel],
) -> bool {
    let was = *level;
    let r = egui::ComboBox::from_id_salt(("share-level", who))
        .selected_text(can(*level))
        .width(120.0)
        .show_ui(ui, |ui| {
            for l in offered {
                ui.selectable_value(level, *l, can(*l));
            }
        });
    r.response.accessible_name(format!("What {who} may do"));
    *level != was
}

/// A row: who, what is said of them in small, and at its end `more`.
fn row(ui: &mut egui::Ui, name: &str, small: &str, more: impl FnOnce(&mut egui::Ui)) {
    let size = egui::vec2(ui.available_width(), 32.0);
    let right = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(size, right, |ui| {
        more(ui);
        if small.is_empty() {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(name).truncate());
            });
            return;
        }
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add(egui::Label::new(name).truncate());
            ui.add(egui::Label::new(egui::RichText::new(small).small().weak()).truncate());
        });
    });
}

impl ShareBox {
    /// Take in what the jobs brought. True once the person left the project.
    fn take(&mut self) -> bool {
        if let Some(f) = self.find.as_mut().and_then(|j| j.take()) {
            self.find = None;
            self.found = Some(f);
        }
        let Some(done) = self.job.as_mut().and_then(|(_, j)| j.take()) else {
            return false;
        };
        let change = self.job.take().and_then(|(c, _)| c);
        match done {
            Ok(None) => return true,
            Ok(Some(state)) => {
                if let Some(c) = change {
                    let undo = self.state.as_ref().and_then(|(now, _)| c.undo(now));
                    self.said = Some((c.said(), undo));
                    self.picked = None;
                }
                self.state = Some(state);
                self.error = None;
            }
            Err(e) => {
                self.said = None;
                self.error = Some(e);
            }
        }
        false
    }

    /// Look for people once the words rest for a moment.
    fn look_for(&mut self, ctx: &egui::Context, server: &Arc<ServerStore>, project: &str) {
        const REST: f64 = 0.2;
        let words = self.query.trim().to_owned();
        if words == self.asked || self.find.is_some() {
            return;
        }
        let rested = ctx.input(|i| i.time) - self.typed;
        if rested < REST && !words.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(REST));
            return;
        }
        self.found = None;
        self.asked = words.clone();
        if words.is_empty() {
            return;
        }
        let (server, project) = (server.clone(), project.to_owned());
        self.find = Some(Job::spawn(ctx, move || {
            server
                .find_people(&project, &words)
                .map_err(|e| e.to_string())
        }));
    }

    /// Find someone to share with, then say what they may do.
    fn add(&mut self, ui: &mut egui::Ui, now: &ProjectSharing) -> Option<Change> {
        let Some(w) = self.picked.clone() else {
            self.search(ui, now);
            return None;
        };
        let mut out = None;
        let why = pointless(now, &w);
        row(ui, &named(&w), "", |ui| {
            if ui.button("Cancel").clicked() {
                self.picked = None;
            }
            if why.is_none() {
                let offered = choices(now, &w);
                let mut l = self.level.filter(|l| offered.contains(l)).unwrap_or(
                    match offered.contains(&PermissionLevel::ReadAnnotate) {
                        true => PermissionLevel::ReadAnnotate,
                        false => offered[0],
                    },
                );
                if ui.add(crate::theme::primary_button("Share")).clicked() {
                    out = Some(Change::Give(w.clone(), l));
                }
                level_box(ui, &named(&w), &mut l, &offered);
                self.level = Some(l);
            }
        });
        if let Some(why) = why {
            ui.weak(why);
        }
        out
    }

    fn search(&mut self, ui: &mut egui::Ui, now: &ProjectSharing) {
        let group = &now.group.name;
        let anyone = now.sharing == Sharing::Anyone;
        let label = match anyone {
            true => "Add a person or a group".to_owned(),
            false => format!("Add someone from the group {group}"),
        };
        ui.label(&label);
        let r = ui
            .add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Type a name")
                    .desired_width(f32::INFINITY),
            )
            .accessible_name(label);
        if r.changed() {
            self.typed = ui.input(|i| i.time);
        }
        if self.query.trim().is_empty() {
            return;
        }
        let found = match &self.found {
            None => {
                ui.weak("Looking…");
                return;
            }
            Some(Err(e)) => {
                ui.colored_label(crate::theme::tokens::ERROR, e);
                return;
            }
            Some(Ok(f)) => f,
        };
        let there = |p: &Person| {
            p.login == now.owner.login
                || now
                    .shares
                    .iter()
                    .any(|s| s.user.as_ref().is_some_and(|u| u.login == p.login))
        };
        let mut pick = None;
        let mut any = false;
        for p in found.people.iter().filter(|p| !there(p)) {
            any = true;
            let text = match p.name() == p.login {
                true => p.login.clone(),
                false => format!("{} ({})", p.name(), p.login),
            };
            if ui.selectable_label(false, text).clicked() {
                pick = Some(Who::Person(p.clone()));
            }
        }
        for g in &found.groups {
            any = true;
            let text = format!("Everyone in the group {g}");
            if ui.selectable_label(false, text).clicked() {
                pick = Some(Who::Group(g.clone()));
            }
        }
        if !any {
            ui.weak(if !found.people.is_empty() {
                "They are here already.".to_owned()
            } else if anyone {
                "Nobody by that name has an account here. An administrator makes accounts."
                    .to_owned()
            } else {
                format!("Nobody by that name is in {group}. On this server a project is shared only inside its group.")
            });
        }
        if pick.is_some() {
            self.picked = pick;
            self.level = None;
            self.query.clear();
            self.error = None;
        }
    }

    /// Those who asked for access.
    fn requests(&mut self, ui: &mut egui::Ui, now: &ProjectSharing) -> Option<Change> {
        if now.requests.is_empty() {
            return None;
        }
        let mut out = None;
        ui.add_space(8.0);
        ui.strong("Asked for access");
        for r in &now.requests {
            let w = Who::Person(r.user.clone());
            row(ui, r.user.name(), &r.user.login, |ui| {
                if ui.button("Turn down").clicked() {
                    out = Some(Change::TurnDown(w.clone()));
                }
                // To view, unless another is chosen.
                let l = self
                    .given
                    .entry(r.user.login.clone())
                    .or_insert(PermissionLevel::ReadOnly);
                if ui.add(crate::theme::primary_button("Share")).clicked() {
                    out = Some(Change::Give(w.clone(), *l));
                }
                level_box(ui, r.user.name(), l, &LEVELS);
            });
        }
        out
    }

    /// Someone the project is shared with.
    fn shared(
        &mut self,
        ui: &mut egui::Ui,
        now: &ProjectSharing,
        s: &Share,
        me: &str,
    ) -> Option<Change> {
        let w = s.who()?;
        let mine = s.user.as_ref().is_some_and(|u| u.login == me);
        let name = match &w {
            Who::Person(p) if mine => format!("{} (you)", p.name()),
            Who::Person(p) => p.name().to_owned(),
            Who::Group(g) => format!("Everyone in {g}"),
        };
        let small = match s.paused {
            true => "Can't open it: this server keeps projects inside their group",
            false => "",
        };
        let mut out = None;
        row(ui, &name, small, |ui| {
            if now.may_share {
                if ui
                    .button("Stop")
                    .on_hover_text("Stop sharing with them")
                    .clicked()
                {
                    out = Some(Change::Stop(w.clone()));
                }
                let mut l = s.level;
                if level_box(ui, &named(&w), &mut l, &LEVELS) {
                    out = Some(Change::Give(w.clone(), l));
                }
                return;
            }
            if mine && !self.leaving && ui.button("Leave…").clicked() {
                self.leaving = true;
            }
            ui.weak(can(s.level));
        });
        if mine && self.leaving {
            ui.label("Leave it? Only its owner can let you back in.");
            ui.horizontal(|ui| {
                if ui.button("Leave project").clicked() {
                    out = Some(Change::Leave(w.clone()));
                }
                if ui.button("Stay").clicked() {
                    self.leaving = false;
                }
            });
        }
        out
    }

    fn reading(&mut self, ui: &mut egui::Ui, r: &Reading) -> Option<Change> {
        if !r.may_change {
            return None;
        }
        let mut out = None;
        ui.add_space(8.0);
        ui.strong("Independent reading");
        if self.ending {
            ui.label("Show everyone's outlines and notes to everyone? Who has finished which slide is forgotten. This can't be undone.");
            ui.horizontal(|ui| {
                if ui.button("Turn it off").clicked() {
                    out = Some(Change::ReadAlone(false));
                    self.ending = false;
                }
                if ui.button("Keep it on").clicked() {
                    self.ending = false;
                }
            });
            return out;
        }
        let mut on = r.on;
        if ui
            .checkbox(&mut on, "People annotate without seeing each other's work")
            .changed()
        {
            match on {
                true => out = Some(Change::ReadAlone(true)),
                false => self.ending = true,
            }
        }
        ui.label(
            egui::RichText::new("On each slide, others' outlines and notes appear once you have both finished it. What is there now stays visible. People who can only view see everything.")
                .small()
                .weak(),
        );
        out
    }

    /// Everything once it is read. What the person asked for.
    fn body(&mut self, ui: &mut egui::Ui, state: &State, me: &str) -> Option<Change> {
        let (now, reading) = state;
        let mut out = None;
        if now.may_share {
            out = self.add(ui, now);
        } else if let Some(why) = &now.why_not {
            ui.weak(why);
        }
        out = out.or(self.requests(ui, now));
        if let Some(e) = &self.error {
            ui.colored_label(crate::theme::tokens::ERROR, e);
        }
        if let Some((text, undo)) = &self.said {
            row(ui, text, "", |ui| {
                if let Some(u) = undo
                    && ui.button("Undo").clicked()
                {
                    out = Some(u.clone());
                }
            });
        }
        ui.add_space(8.0);
        ui.strong("Who can open it");
        let you = if now.owner.login == me { " (you)" } else { "" };
        row(ui, &format!("{}{you}", now.owner.name()), "", |ui| {
            ui.weak("Owner");
        });
        for s in &now.shares {
            out = out.or(self.shared(ui, now, s, me));
        }
        let g = &now.group;
        let private = g.level == PermissionLevel::Private;
        let (name, small) = match private {
            true => (
                format!("Owners of the group {}", g.name),
                if now.sharing == Sharing::Off {
                    "Only group owners can open it".to_owned()
                } else {
                    "Other members can't, unless it is shared with them".to_owned()
                },
            ),
            false => (
                format!("The group {}", g.name),
                match now.group_size {
                    1 => "1 person".to_owned(),
                    n => format!("{n} people"),
                },
            ),
        };
        row(ui, &name, &small, |ui| {
            ui.weak(can(if private {
                PermissionLevel::ReadWrite
            } else {
                g.level
            }));
        });
        if let Some(r) = reading {
            out = out.or(self.reading(ui, r));
        }
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new("The administrators of this server can open every project.")
                .small()
                .weak(),
        );
        out
    }
}

pub fn dialog(ctx: &egui::Context, p: &mut Session, pending: &mut Vec<(&'static str, Value)>) {
    let (Some(server), Some(mut d)) = (p.server.clone(), p.together.share.take()) else {
        return;
    };
    let single_user = server.single_user();
    let me = server.login_name().to_owned();
    let read_before = d.job.is_some();
    if d.take() {
        pending.push(("project.close", json!({})));
        return;
    }
    if read_before
        && d.job.is_none()
        && let Some((now, reading)) = &d.state
    {
        p.together.learn(&me, now.people(), reading.clone());
    }
    if !single_user {
        d.look_for(ctx, &server, &p.id);
    }
    let mut close = crate::dialog::escape(ctx);
    let mut change = None;
    crate::dialog::window(format!("Share {}", p.info.name), ctx)
        .id(egui::Id::unique("share-project"))
        // Held at the top, so that nothing moves away from under the
        // pointer as the list grows.
        .pivot(egui::Align2::CENTER_TOP)
        .default_pos(crate::dialog::room(ctx).center_top() + egui::vec2(0.0, 60.0))
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_width(400.0);
            if single_user {
                ui.label("This server has one account and answers only on this computer, so projects on it can't be shared with other people.");
                ui.add_space(6.0);
                ui.weak("To work with others, sign in to a shared Patina server (File > Servers).");
                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    close |= ui.button("Close").clicked();
                });
                return;
            }
            let most = (crate::dialog::room(ctx).height() - 140.0).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(most)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match d.state.take() {
                        Some(s) => {
                            let busy = d.job.is_some();
                            ui.add_enabled_ui(!busy, |ui| change = d.body(ui, &s, &me));
                            d.state = Some(s);
                        }
                        None => match &d.error {
                            Some(e) => {
                                ui.colored_label(crate::theme::tokens::ERROR, e);
                            }
                            None => {
                                ui.weak("Loading…");
                            }
                        },
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                close |= ui.button("Close").clicked();
                let url = format!(
                    "{}/app/#/projects/{}",
                    server.url().trim_end_matches('/'),
                    p.id
                );
                if ui
                    .button("Copy link")
                    .on_hover_text(
                        "A link to the project in the browser. It opens only for the people above.",
                    )
                    .clicked()
                {
                    ctx.copy_text(url);
                    d.said = Some(("The link is copied.".into(), None));
                }
            });
        });
    if let Some(c) = change {
        let (id, made) = (p.id.clone(), c.clone());
        let job = Job::spawn(ctx, move || {
            made.make(&server, &id).map_err(|e| e.to_string())?;
            match made {
                Change::Leave(_) => Ok(None),
                _ => read(&server, &id),
            }
        });
        d.job = Some((Some(c), job));
    }
    if !close {
        p.together.share = Some(d);
    }
}
