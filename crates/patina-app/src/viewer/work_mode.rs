//! The viewer's side of review mode ([`crate::review_mode`]): reading My
//! work from the library or a server, opening a case's slide in place (in
//! another project when it has to) and moving on after a sign-off.

use patina_api::{Value, Viewer, json};
use patina_core::PatinaError;
use patina_core::work::{MyWork, Role};

use super::State;
use crate::case_view::CaseView;
use crate::review_mode::{ReviewMode, case_done};

/// The mode's name for the library's cases, which have no workflow of
/// their own.
const LOCAL_NAME: &str = "PHI review on this computer";

fn opt<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// A slide with its case, for a line of text. A slide with no case of its
/// own has its name as the case too: say it once.
fn case_and_slide(case: &str, slide: &str) -> String {
    if case == slide {
        slide.to_owned()
    } else {
        format!("{case} {slide}")
    }
}

impl State {
    /// My work on one store, read again.
    fn fresh_work(&mut self, server: Option<&str>) -> Result<MyWork, String> {
        match server {
            None => {
                self.refresh_library();
                self.library
                    .as_ref()
                    .map(|l| l.work.clone())
                    .ok_or_else(|| "this computer has no slide library".to_owned())
            }
            Some(s) => self.servers.refresh_work(s),
        }
    }

    /// The open project and slide, as (project, slide).
    fn open_pair(&self) -> Option<(String, String)> {
        let p = self.project.as_ref()?;
        Some((p.id.clone(), p.open.as_ref()?.slide.clone()))
    }

    /// Open a slide of the mode's store without leaving the mode: in the
    /// open project when it is that one, else after opening the other. It
    /// `stays` when it is open already.
    fn open_in_place(&mut self, project: &str, slide: &str, stays: bool) -> Result<(), String> {
        let server = self.review_mode.as_ref().and_then(|m| m.server.clone());
        let same = self.project.as_ref().is_some_and(|p| {
            p.id == project && p.server_url.as_deref() == server.as_deref() && !p.library_view
        });
        if same {
            // Read the slides again: another reviewer, an agent or a
            // server job (a check run again) may have changed them.
            // Only this case's, as a large project takes seconds.
            let mut slides = vec![slide.to_owned()];
            if let Some(m) = &self.review_mode
                && let Some(i) = m.position(project, slide)
            {
                slides = m.cases[i]
                    .item
                    .case
                    .slides
                    .iter()
                    .map(|s| s.id.clone())
                    .collect();
            }
            self.slides_changed(&slides);
        } else {
            match server.as_deref() {
                Some(s) => self.open_server_project(s, project)?,
                None => self.open_project(project, None)?,
            };
        }
        // Already open, it stays as it is, with the part that is in view.
        if !stays {
            self.open_project_slide(slide)?;
        }
        if let Some(p) = &mut self.project {
            p.browser = false;
        }
        self.case_view = None;
        if let Some(m) = &mut self.review_mode {
            m.seen.insert((project.to_owned(), slide.to_owned()));
        }
        Ok(())
    }

    /// The case view is showing: in review mode, over the open project.
    pub(super) fn case_view_open(&self) -> bool {
        self.case_view.as_ref().is_some_and(|v| {
            self.review_mode
                .as_ref()
                .is_some_and(|m| m.entry(&v.project, &v.case).is_some())
                && self.project.as_ref().is_some_and(|p| p.id == v.project)
        })
    }

    /// Show the open slide's case, keeping the pictures `old` has.
    fn show_case_view(&mut self, old: Option<CaseView>) -> Result<(), String> {
        let (p, s) = self.open_pair().ok_or("no slide is open")?;
        // The tiles' boxes and answers are read from the store.
        self.save_open_annotations();
        let m = self.mode()?;
        let i = m
            .position(&p, &s)
            .ok_or("the open slide is not one of your cases")?;
        let project = self.project.as_ref().ok_or("no project is open")?;
        self.case_view = Some(CaseView::new(&m.cases[i], project, old));
        Ok(())
    }

    fn case_view_json(&self) -> Value {
        let e = |v: &CaseView| {
            let m = self.review_mode.as_ref()?;
            Some(v.to_json(m.entry(&v.project, &v.case)?))
        };
        self.case_view.as_ref().and_then(e).unwrap_or(Value::Null)
    }

    /// Sign off every slide of the open case, or none, and move on.
    fn approve_case(&mut self, args: &Value) -> Result<Value, String> {
        if !self.by_person() {
            return Err(
                "approving a case is a person's to do; agents may suggest answers and record triage"
                    .into(),
            );
        }
        let (p, s) = self.open_pair().ok_or("no slide is open")?;
        let m = self.mode()?;
        let i = m
            .position(&p, &s)
            .ok_or("the open slide is not one of your cases")?;
        let e = &m.cases[i];
        if e.key.role != Role::Review || !e.item.template.is_empty() {
            return Err("only a PHI review of your own can be approved as a case".into());
        }
        let case = e.key.case.clone();
        // Nobody certifies an image that was never on their screen.
        let unseen = m.unseen(e);
        if unseen > 0 {
            if self.case_view.is_none() {
                self.show_case_view(None)?;
            }
            return Err(format!(
                "case {case} was not approved: {unseen} slide{} not been on screen yet. Look over the case view, scrolling to the end, then approve",
                if unseen == 1 { " has" } else { "s have" }
            ));
        }
        // As the bar and the case view show them, so a slide added since
        // is refused rather than signed off unseen.
        let slides: Vec<String> = e.item.case.slides.iter().map(|s| s.id.clone()).collect();
        self.save_open_annotations();
        let store = self
            .project
            .as_ref()
            .map(|p| p.store.clone())
            .ok_or("no project is open")?;
        let note = opt(args, "note").map(str::to_owned);
        let mut out = crate::loader::block_on(store.approve_case_phi(&p, &case, &slides, note))
            .map_err(|e| match e {
                // The refusal names each slide and why: show it as it is.
                PatinaError::Backend(m) => m,
                e => e.to_string(),
            })?;
        self.slides_changed(&slides);
        let n = out["signed"].as_u64().unwrap_or(0);
        #[cfg(not(target_arch = "wasm32"))]
        if n > 0 {
            crate::review::signed(self, None);
        }
        let took = match out["accepted"].as_u64().unwrap_or(0) {
            0 => String::new(),
            1 => ", 1 suggestion accepted".to_owned(),
            k => format!(", {k} suggestions accepted"),
        };
        let text = format!(
            "Approved {case}: {n} slide{} signed off{took}",
            if n == 1 { "" } else { "s" }
        );
        out["mode"] = self.after_done(&json!({
            "slide": s, "said": text, "advance": args["advance"],
        }))?;
        Ok(out)
    }

    pub(super) fn mode_json(&self) -> Value {
        let Some(m) = &self.review_mode else {
            return json!({ "active": false });
        };
        let open = self.open_pair();
        m.to_json(
            open.as_ref().map(|(p, s)| (p.as_str(), s.as_str())),
            self.prefs.review_auto_advance(),
        )
    }

    fn mode(&self) -> Result<&ReviewMode, String> {
        self.review_mode
            .as_ref()
            .ok_or_else(|| "review mode is off; enter it from My work (work.enter)".to_owned())
    }

    /// Re-read the mode's cases from its store.
    fn refresh_mode(&mut self) -> Result<(), String> {
        let server = self.mode()?.server.clone();
        let w = self.fresh_work(server.as_deref())?;
        if let Some(m) = &mut self.review_mode {
            m.update(&w);
        }
        Ok(())
    }

    fn enter_mode(&mut self, args: &Value) -> Result<Value, String> {
        let server = opt(args, "server")
            .filter(|s| *s != "local")
            .map(|s| {
                self.servers
                    .find(s)
                    .map(|e| e.url.clone())
                    .ok_or_else(|| format!("no server {s}; sign in first"))
            })
            .transpose()?;
        let w = self.fresh_work(server.as_deref())?;
        let project = opt(args, "project");
        let case = opt(args, "case");
        // The workflow: as asked, else that of the case asked for on a
        // server; a library's cases are one PHI review across projects.
        let workflow = match (opt(args, "workflow"), &server) {
            (Some(x), _) => Some(x.to_owned()),
            (None, Some(_)) => case.and_then(|c| {
                w.items
                    .iter()
                    .find(|i| i.case.case == c && project.is_none_or(|p| i.project == p))
                    .map(|i| i.workflow.clone())
            }),
            (None, None) => None,
        }
        .filter(|x| !x.is_empty());
        let mut m = ReviewMode::new(server.as_deref(), workflow.as_deref(), &w, LOCAL_NAME);
        m.order(self.prefs.review_risk_first());
        if m.cases.is_empty() {
            if let Some(x) = &workflow {
                return Err(format!("no cases of workflow {x} are yours"));
            }
            // Nothing failed: there is just nothing to do.
            let none = "Nothing to review: no cases are waiting for you.";
            self.notify(none.to_owned());
            return Ok(json!({ "active": false, "message": none }));
        }
        let here = self.open_pair().filter(|_| {
            let project = self.project.as_ref();
            self.compare.pane_count() == 1
                && project.is_some_and(|p| p.server_url == server && !p.library_view)
        });
        // A tag queue and review mode would both move on after a decision.
        self.review = None;
        self.review_mode = Some(m);
        let target = self.target_of(args)?;
        if let Some((p, s)) = target {
            let stays = here == Some((p.clone(), s.clone()));
            self.open_in_place(&p, &s, stays)?;
        }
        if let Some(m) = &mut self.review_mode {
            m.message = Some(format!(
                "{} case{} in review mode",
                m.cases.len(),
                if m.cases.len() == 1 { "" } else { "s" }
            ));
        }
        Ok(self.mode_json())
    }

    /// The slide `args` ask for (`slide`, or `case` in `project`), else the
    /// first slide that needs the person, else the first case's.
    fn target_of(&self, args: &Value) -> Result<Option<(String, String)>, String> {
        let m = self.mode()?;
        let project = opt(args, "project");
        let role = args["role"].as_str().and_then(|r| match r {
            "second_check" => Some(Role::SecondCheck),
            "review" => Some(Role::Review),
            _ => None,
        });
        if let Some(s) = opt(args, "slide") {
            let owner = m.cases.iter().find(|e| {
                project.is_none_or(|p| e.key.project == p)
                    && e.item.case.slides.iter().any(|x| x.id == s || x.name == s)
            });
            let e = owner.ok_or_else(|| format!("slide {s} is not in one of your cases"))?;
            let id = e
                .item
                .case
                .slides
                .iter()
                .find(|x| x.id == s || x.name == s)
                .map(|x| x.id.clone())
                .unwrap_or_default();
            return Ok(Some((e.key.project.clone(), id)));
        }
        if let Some(c) = opt(args, "case") {
            let i = m
                .cases
                .iter()
                .position(|e| {
                    e.key.case == c
                        && project.is_none_or(|p| e.key.project == p)
                        && role.is_none_or(|r| e.key.role == r)
                })
                .ok_or_else(|| format!("case {c} is not one of yours here"))?;
            return Ok(m.case_target(i));
        }
        let first = m.cases.iter().position(|e| !case_done(e)).unwrap_or(0);
        Ok(m.case_target(first))
    }

    /// The case `d` places along from the open one, wrapping.
    fn step_case(&mut self, d: isize) -> Result<Value, String> {
        let m = self.mode()?;
        let n = m.cases.len() as isize;
        let here = self.open_pair().and_then(|(p, s)| m.position(&p, &s));
        let i = match here {
            Some(i) => (i as isize + d).rem_euclid(n) as usize,
            None => 0,
        };
        let (p, s) = m.case_target(i).ok_or("that case has no slides")?;
        self.go_to(&p, &s)
    }

    /// The slide `d` places along in the open case, wrapping.
    fn step_slide(&mut self, d: isize) -> Result<Value, String> {
        let (p, s) = self.open_pair().ok_or("no slide is open")?;
        let m = self.mode()?;
        let i = m
            .position(&p, &s)
            .ok_or("the open slide is not one of your cases")?;
        let slides = &m.cases[i].item.case.slides;
        let at = slides.iter().position(|x| x.id == s).unwrap_or(0) as isize;
        let next = slides[(at + d).rem_euclid(slides.len() as isize) as usize]
            .id
            .clone();
        self.go_to(&p, &next)
    }

    /// Open a slide from the bar: what moving on did is forgotten, and the
    /// cases are read again so the bar shows where they stand now.
    fn go_to(&mut self, project: &str, slide: &str) -> Result<Value, String> {
        self.open_in_place(project, slide, false)?;
        if let Err(e) = self.refresh_mode() {
            log::debug!("review mode: could not read the cases again: {e}");
        }
        if let Some(m) = &mut self.review_mode {
            m.say_nothing();
        }
        Ok(self.mode_json())
    }

    /// After a sign-off, a second look or a second check on `slide`: read
    /// the cases again and, unless moving on is off or `advance` is false,
    /// open the next slide that needs the person, or the summary when
    /// none does.
    fn after_done(&mut self, args: &Value) -> Result<Value, String> {
        let slide = opt(args, "slide").ok_or("slide is required")?.to_owned();
        let what = opt(args, "what").unwrap_or("Done with").to_owned();
        let project = self
            .project
            .as_ref()
            .map(|p| p.id.clone())
            .ok_or("no project is open")?;
        self.refresh_mode()?;
        let name = self
            .project
            .as_ref()
            .and_then(|p| p.slides.iter().find(|s| s.id == slide))
            .map_or_else(|| slide.clone(), |s| s.name.clone());
        let advance = args["advance"]
            .as_bool()
            .unwrap_or_else(|| self.prefs.review_auto_advance());
        let m = self.mode()?;
        let case = m
            .position(&project, &slide)
            .map(|i| m.cases[i].key.case.clone());
        let done = match &case {
            _ if opt(args, "said").is_some() => opt(args, "said").unwrap_or_default().to_owned(),
            Some(c) => format!("{what} {}", case_and_slide(c, &name)),
            None => format!("{what} {name}"),
        };
        // What the line says holds while these are signed off: the slide, or
        // every slide of a case approved at once.
        let about = match m.position(&project, &slide) {
            Some(i) if opt(args, "said").is_some() => {
                let slides = &m.cases[i].item.case.slides;
                slides.iter().map(|s| s.id.clone()).collect()
            }
            _ => vec![slide.clone()],
        };
        let next = m.next_after(&project, &slide);
        if let Some(m) = &mut self.review_mode {
            m.said_of(&project, &about);
        }
        if !advance {
            if let Some(m) = &mut self.review_mode {
                m.moved = None;
                m.message = Some(format!("{done} · moving on is off"));
            }
            return Ok(self.mode_json());
        }
        match next {
            Some((i, next)) => {
                let e = &self.mode()?.cases[i];
                let (to_project, to_case) = (e.key.project.clone(), e.key.case.clone());
                let to_name = e
                    .item
                    .case
                    .slides
                    .iter()
                    .find(|s| s.id == next)
                    .map_or_else(|| next.clone(), |s| s.name.clone());
                self.open_in_place(&to_project, &next, false)?;
                let text = if Some(&to_case) == case.as_ref() {
                    format!("{done} · opened {to_name}")
                } else {
                    format!("{done} · opened {}", case_and_slide(&to_case, &to_name))
                };
                if let Some(m) = &mut self.review_mode {
                    m.moved = Some(crate::review_mode::Moved {
                        text,
                        from: (project, slide, name),
                    });
                    m.message = None;
                }
            }
            None => {
                if let Some(m) = &mut self.review_mode {
                    m.moved = None;
                    m.message = Some(format!("{done} · nothing left for you"));
                    m.summary_open = m.finished();
                }
            }
        }
        Ok(self.mode_json())
    }

    /// Leave the mode: close the case, read My work again and show it.
    fn leave_mode(&mut self) -> Result<Value, String> {
        self.case_view = None;
        let server = self.review_mode.take().and_then(|m| m.server);
        self.close_project_quietly();
        self.start_source = server;
        self.my_work(true)
    }

    /// Go from the review to another task on the same slide, which stays
    /// open. What was answered is kept with the slide.
    pub(super) fn put_review_away(&mut self) {
        self.case_view = None;
        self.review_mode = None;
    }

    /// What Review starts with from the slide that is open: that slide, if
    /// it is in one of the person's cases, else the first that needs them.
    pub(super) fn review_from_here(&self) -> Value {
        let server = self.project.as_ref().and_then(|p| p.server_url.clone());
        let mut args = json!({ "server": server.as_deref().unwrap_or("local") });
        if self.open_work_item().is_some()
            && let Some((project, slide)) = self.open_pair()
        {
            args["project"] = project.into();
            args["slide"] = slide.into();
        }
        args
    }

    /// The guidance of the workflow the open slide is reviewed in, as
    /// (workflow name, protocol), from review mode or My work.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn open_guidance(&self) -> Option<(String, String)> {
        let i = self.open_work_item()?;
        (!i.protocol.trim().is_empty()).then_some((i.workflow_name, i.protocol))
    }

    /// How to check the open slide for PHI, the first time or again: on
    /// this computer `phi.check`, naming the slide so that slides selected
    /// in the project are not checked instead; on a server, its workflow's
    /// `check` step for this slide alone (`workflow.run`), since the server
    /// checks its own slides.
    /// `None` on a server slide in no workflow of the person's.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn recheck_command(&self) -> Option<(&'static str, Value)> {
        let p = self.project.as_ref()?;
        let slide = p.open.as_ref()?.slide.clone();
        let Some(server) = p.server_url.clone() else {
            return Some(("phi.check", json!({ "slides": [slide] })));
        };
        let i = self.open_work_item().filter(|i| !i.workflow.is_empty())?;
        Some((
            "workflow.run",
            json!({
                "server": server,
                "project": i.project,
                "workflow": i.workflow,
                "step": "check",
                "slides": [slide],
            }),
        ))
    }

    /// The My work item (review mode's first) holding the open slide.
    fn open_work_item(&self) -> Option<patina_core::work::WorkItem> {
        let (project, slide) = self.open_pair()?;
        let server = self.project.as_ref()?.server_url.clone();
        let has = |i: &patina_core::work::WorkItem| {
            i.project == project && i.case.slides.iter().any(|s| s.id == slide)
        };
        let from_mode = self
            .review_mode
            .as_ref()
            .filter(|m| m.server == server)
            .and_then(|m| m.cases.iter().map(|e| &e.item).find(|i| has(i)).cloned());
        let from_work = || match &server {
            Some(url) => self
                .servers
                .find(url)
                .and_then(|e| e.work.as_ref())
                .and_then(|w| w.items.iter().find(|i| has(i)).cloned()),
            None => self
                .library
                .as_ref()
                .and_then(|l| l.work.items.iter().find(|i| has(i)).cloned()),
        };
        from_mode.or_else(from_work)
    }

    /// `work.<op>` for review mode. While the case view shows, moving to
    /// another case (not to a slide by name) shows that case the same way.
    pub(super) fn work_mode_op(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let to_case = match op {
            "next-case" | "previous-case" | "approve-case" => true,
            "open-case" => opt(args, "slide").is_none(),
            _ => false,
        };
        let Some(old) = self.case_view.take_if(|_| to_case) else {
            return self.work_mode_step(op, args);
        };
        match self.work_mode_step(op, args) {
            Ok(r) => {
                self.show_case_view(Some(old))?;
                Ok(r)
            }
            Err(e) => {
                self.case_view = Some(old);
                Err(e)
            }
        }
    }

    fn work_mode_step(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        match op {
            "case-view" => {
                let show = args["show"].as_bool().unwrap_or(self.case_view.is_none());
                if !show {
                    self.case_view = None;
                } else if self.case_view.is_none() {
                    self.show_case_view(None)?;
                }
                if let (Some(v), Some(on)) = (&mut self.case_view, args["all_channels"].as_bool()) {
                    v.set_all_channels(on);
                }
                Ok(json!({ "showing": show, "view": self.case_view_json() }))
            }
            "approve-case" => self.approve_case(args),
            "enter" => self.enter_mode(args),
            "position" => {
                if self.review_mode.is_some() && args["refresh"].as_bool() == Some(true) {
                    self.refresh_mode()?;
                }
                Ok(self.mode_json())
            }
            "next-case" => self.step_case(1),
            "previous-case" => self.step_case(-1),
            "next-slide" => self.step_slide(1),
            "previous-slide" => self.step_slide(-1),
            "open-case" => {
                let (p, s) = self.target_of(args)?.ok_or("that case has no slides")?;
                self.go_to(&p, &s)
            }
            "stay" => {
                let from = self
                    .mode()?
                    .moved
                    .as_ref()
                    .map(|m| m.from.clone())
                    .ok_or("nothing to go back to")?;
                let r = self.go_to(&from.0, &from.1)?;
                if let Some(m) = &mut self.review_mode {
                    m.message = Some(format!("Back on {}", from.2));
                    m.summary_open = false;
                }
                Ok(json!({ "stayed": from.1, "position": r }))
            }
            "summary" => {
                let show = args["show"].as_bool();
                let m = self
                    .review_mode
                    .as_mut()
                    .ok_or("review mode is off; enter it from My work (work.enter)")?;
                if let Some(s) = show {
                    m.summary_open = s;
                }
                Ok(m.summary())
            }
            "auto-advance" => {
                let on = args["on"].as_bool().ok_or("on is true or false")?;
                self.prefs.set_review_auto_advance(on);
                Ok(json!({ "auto_advance": on }))
            }
            "risk-first" => {
                let on = args["on"].as_bool().ok_or("on is true or false")?;
                self.prefs.set_review_risk_first(on);
                if let Some(m) = &mut self.review_mode {
                    m.order(on);
                }
                Ok(json!({ "risk_first": on }))
            }
            "leave" => self.leave_mode(),
            "after-done" => {
                if self.review_mode.is_none() {
                    return Ok(json!({ "active": false }));
                }
                self.after_done(args)
            }
            _ => Err(format!("unknown review mode request {op}")),
        }
    }
}
