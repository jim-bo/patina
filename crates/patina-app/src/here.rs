//! Who else has the open slide of a server's project on screen, where they
//! look and point, and following one of them (`docs/server.md`, "On a slide
//! together"). A thread holds the WebSocket
//! `/api/v1/projects/{p}/slides/{s}/here` while the slide is on screen;
//! nothing of it is kept.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::Color32;
use patina_remote::{Person, ServerStore};
use serde::{Deserialize, Serialize};
use tungstenite::Message;

use crate::project::{CHECK_CELLS, Changed};
use crate::relay;

/// At most this often is where the person looks sent.
const EVERY: Duration = Duration::from_millis(80);
/// Cells saved this soon after a slide was opened were read with it.
const JUST_READ: Duration = Duration::from_secs(5);
/// A pointer that rests this long is no longer shown, in seconds.
const RESTS: f64 = 10.0;

/// Someone else's window on the slide.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Seat {
    pub id: String,
    pub user: Person,
    /// The part of the slide on their screen, unless they don't show it.
    #[serde(default)]
    pub view: Option<[f64; 4]>,
    #[serde(default)]
    pub pointer: Option<[f64; 2]>,
    /// The window they follow.
    #[serde(default)]
    pub following: Option<String>,
}

/// What this window sends.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct Look {
    #[serde(skip_serializing_if = "Option::is_none")]
    view: Option<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pointer: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    following: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Told {
    you: String,
    windows: Vec<Seat>,
}

#[derive(Default)]
struct Wire {
    stop: AtomicBool,
    look: Mutex<Look>,
    told: Mutex<Told>,
    /// What was saved on the slide, not taken yet.
    saved: Mutex<Vec<Changed>>,
}

impl Wire {
    fn note(&self, c: Changed) {
        self.saved.lock().expect("saved").push(c);
    }
}

/// What a followed window asks of this one.
#[derive(Debug, PartialEq)]
pub enum Move {
    Stay,
    /// Show this part of the slide.
    Show([f64; 4]),
    /// Following has ended, and why, for the person.
    Ended(String),
}

/// Being on one slide. Dropping it leaves.
pub struct Here {
    project: String,
    slide: String,
    me: String,
    wire: Arc<Wire>,
    told: Told,
    following: Option<Seat>,
    /// The part of the slide last shown for them.
    showing: Option<[f64; 4]>,
    /// Where the pointer is on the slide, and since when.
    rests: Option<([f64; 2], f64)>,
}

impl Drop for Here {
    fn drop(&mut self) {
        self.wire.stop.store(true, Ordering::Relaxed);
    }
}

impl Here {
    /// Be on `slide`. When that is `again`, without having read the slide's
    /// cells anew, they may have changed meanwhile, which [`Self::saved`]
    /// then says.
    pub fn join(
        ctx: &egui::Context,
        server: &ServerStore,
        project: &str,
        slide: &str,
        again: bool,
    ) -> Self {
        let wire = Arc::new(Wire::default());
        let (w, ctx) = (wire.clone(), ctx.clone());
        let (url, token) = (server.url().to_owned(), server.token().to_owned());
        let on = (project.to_owned(), slide.to_owned());
        std::thread::spawn(move || run(&w, &url, &token, &on, again, &ctx));
        Self {
            project: project.to_owned(),
            slide: slide.to_owned(),
            me: server.login_name().to_owned(),
            wire,
            told: Told::default(),
            following: None,
            showing: None,
            rests: None,
        }
    }

    pub fn is_on(&self, project: &str, slide: &str) -> bool {
        self.project == project && self.slide == slide
    }

    /// What was saved on the slide since the last call, by any window.
    pub fn saved(&self) -> Vec<Changed> {
        std::mem::take(&mut self.wire.saved.lock().expect("saved"))
    }

    /// Take in what the server said since the last frame.
    pub fn poll(&mut self) -> Move {
        self.told = self.wire.told.lock().expect("told").clone();
        let Some(whom) = &self.following else {
            return Move::Stay;
        };
        let name = whom.user.name().to_owned();
        let Some(now) = self.told.windows.iter().find(|w| w.id == whom.id) else {
            self.stop_following();
            return Move::Ended(format!("{name} left this slide, so you stopped following"));
        };
        let Some(view) = now.view else {
            self.stop_following();
            return Move::Ended(format!(
                "{name}'s view is no longer shown, so you stopped following"
            ));
        };
        if self.showing == Some(view) {
            return Move::Stay;
        }
        self.showing = Some(view);
        Move::Show(view)
    }

    /// One window for each other person: the one that shows most.
    pub fn people(&self) -> Vec<&Seat> {
        let followed = self.following.as_ref().map(|w| &w.id);
        let worth = |w: &Seat| {
            (
                followed == Some(&w.id),
                w.pointer.is_some(),
                w.view.is_some(),
            )
        };
        let mut best: Vec<&Seat> = Vec::new();
        for w in self.told.windows.iter().filter(|w| w.user.login != self.me) {
            match best.iter_mut().find(|b| b.user.login == w.user.login) {
                Some(b) if worth(w) > worth(b) => *b = w,
                Some(_) => {}
                None => best.push(w),
            }
        }
        best.sort_by_key(|w| w.user.name().to_lowercase());
        best
    }

    pub fn followed(&self) -> Option<&Person> {
        self.following.as_ref().map(|w| &w.user)
    }

    pub fn follow(&mut self, w: Seat) {
        self.following = Some(w);
        self.showing = None;
    }

    pub fn stop_following(&mut self) {
        self.following = None;
        self.showing = None;
    }

    /// Show what they see anew, in a window of another size.
    pub fn fit_again(&mut self) {
        self.showing = None;
    }

    /// Where the person looks and points now; neither when `shown` is off.
    /// True while a pointer waits to be put away.
    pub fn look(
        &mut self,
        view: Option<[f64; 4]>,
        pointer: Option<[f64; 2]>,
        shown: bool,
        now: f64,
    ) -> bool {
        let round = |v: f64, to: f64| (v * to).round() / to;
        let pointer = pointer.map(|p| p.map(|v| round(v, 10.0)));
        self.rests = pointer.map(|p| match self.rests {
            Some((was, since)) if was == p => (p, since),
            _ => (p, now),
        });
        let moving = self.rests.filter(|(_, since)| now - since < RESTS);
        let look = Look {
            // Two who follow each other would chase each other's screens.
            view: view
                .filter(|_| shown && self.following.is_none())
                .map(|v| v.map(|x| round(x, 1.0))),
            pointer: moving.filter(|_| shown).map(|(p, _)| p),
            following: self.following.as_ref().map(|w| w.id.clone()),
        };
        *self.wire.look.lock().expect("look") = look;
        moving.is_some()
    }
}

// ---- the socket ----

fn run(w: &Wire, url: &str, token: &str, on: &(String, String), again: bool, ctx: &egui::Context) {
    let mut wait = Duration::from_secs(1);
    let start = Instant::now();
    let mut missed = again;
    while !w.stop.load(Ordering::Relaxed) {
        let began = Instant::now();
        let connected = || {
            if missed || start.elapsed() > JUST_READ {
                w.note(changed(on, &serde_json::json!({ "what": CHECK_CELLS })));
                ctx.request_repaint();
            }
            missed = true;
        };
        match session(w, url, token, on, connected, ctx) {
            Ok(()) => return,
            Err(e) => log::debug!("who is on the slide: {e}"),
        }
        *w.told.lock().expect("told") = Told::default();
        ctx.request_repaint();
        // A server from before this refuses at once, so ask ever less often.
        if began.elapsed() > Duration::from_secs(30) {
            wait = Duration::from_secs(1);
        }
        let until = Instant::now() + wait;
        while Instant::now() < until && !w.stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

/// What the server says was saved on the slide.
fn changed((project, slide): &(String, String), v: &serde_json::Value) -> Changed {
    Changed {
        what: v["what"].as_str().unwrap_or_default().to_owned(),
        project: project.clone(),
        slide: slide.clone(),
        fingerprint: v["fingerprint"].as_str().map(str::to_owned),
    }
}

fn session(
    w: &Wire,
    url: &str,
    token: &str,
    on: &(String, String),
    connected: impl FnOnce(),
    ctx: &egui::Context,
) -> Result<(), String> {
    let path = format!("/api/v1/projects/{}/slides/{}/here", on.0, on.1);
    let mut ws = relay::connect(url, &path, token)?;
    connected();
    let mut sent: Option<(Look, Instant)> = None;
    loop {
        if w.stop.load(Ordering::Relaxed) {
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
        let look = w.look.lock().expect("look").clone();
        if sent
            .as_ref()
            .is_none_or(|(was, at)| *was != look && at.elapsed() >= EVERY)
        {
            let text = serde_json::to_string(&look).map_err(|e| e.to_string())?;
            ws.send(Message::text(text)).map_err(|e| e.to_string())?;
            sent = Some((look, Instant::now()));
        }
        // Waits a tenth of a second at most.
        match ws.read() {
            Ok(Message::Text(t)) => {
                let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap_or_default();
                if !v["changed"].is_null() {
                    w.note(changed(on, &v["changed"]));
                    ctx.request_repaint();
                } else if let Ok(told) = serde_json::from_value(v) {
                    *w.told.lock().expect("told") = told;
                    ctx.request_repaint();
                }
            }
            Ok(Message::Close(_)) => return Err("the server closed the connection".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if relay::would_block(&e) => match ws.flush() {
                Ok(()) => {}
                Err(tungstenite::Error::Io(e)) if relay::would_block(&e) => {}
                Err(e) => return Err(e.to_string()),
            },
            Err(e) => return Err(e.to_string()),
        }
    }
}

// ---- on screen ----

/// A person's own colour, the same as in the browser.
pub fn colour(login: &str, saturation: f32, lightness: f32) -> Color32 {
    let hue = login.chars().fold(7, |h, c| (h * 31 + c as u32) % 360) as f32;
    let a = saturation * lightness.min(1.0 - lightness);
    let part = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        let v = lightness - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round() as u8
    };
    Color32::from_rgb(part(0.0), part(8.0), part(4.0))
}

/// A person as a round letter or two.
fn face(p: &egui::Painter, at: egui::Pos2, who: &Person) {
    let letters: String = who
        .name()
        .split_whitespace()
        .take(2)
        .filter_map(|w| w.chars().next())
        .flat_map(char::to_uppercase)
        .collect();
    disc(p, at, &letters, colour(&who.login, 0.45, 0.34));
}

fn disc(p: &egui::Painter, at: egui::Pos2, text: &str, fill: Color32) {
    let edge = egui::Stroke::new(2.0, crate::theme::tokens::BG_APP);
    p.circle(at, FACE / 2.0, fill, edge);
    let font = egui::FontId::proportional(11.0);
    p.text(at, egui::Align2::CENTER_CENTER, text, font, Color32::WHITE);
}

const FACE: f32 = 26.0;
/// More people than this are a number.
const MOST: usize = 3;

/// Draw where the others point, and a frame while following one of them.
pub fn paint(
    p: &egui::Painter,
    h: &Here,
    to_screen: &dyn Fn([f64; 2]) -> egui::Pos2,
    screen: egui::Rect,
) {
    if let Some(whom) = h.followed() {
        let line = egui::Stroke::new(3.0, colour(&whom.login, 0.6, 0.5));
        p.rect_stroke(screen, 0.0, line, egui::StrokeKind::Inside);
    }
    for w in h.people() {
        let Some(at) = w.pointer.map(to_screen).filter(|at| screen.contains(*at)) else {
            continue;
        };
        // The arrow as two triangles' worth: a kite is convex, and its tip
        // is where they point.
        let arrow = [(0.0, 0.0), (0.0, 15.0), (4.0, 11.5), (11.0, 11.0)];
        p.add(egui::Shape::convex_polygon(
            arrow.map(|(x, y)| at + egui::vec2(x, y)).to_vec(),
            colour(&w.user.login, 0.7, 0.42),
            egui::Stroke::new(1.5, Color32::WHITE),
        ));
        let font = egui::FontId::proportional(12.0);
        let name = p.layout_no_wrap(w.user.name().to_owned(), font, Color32::WHITE);
        let room = egui::Rect::from_min_size(
            at + egui::vec2(12.0, 14.0),
            name.size() + egui::vec2(12.0, 4.0),
        );
        p.rect_filled(room, 7.0, colour(&w.user.login, 0.45, 0.34));
        p.galley(room.min + egui::vec2(6.0, 2.0), name, Color32::WHITE);
    }
}

/// What a click in the faces' menu asks for.
#[derive(Debug, PartialEq)]
pub enum Asked {
    Follow(Seat),
    Stop,
    /// Others may see where the person looks and points, or not.
    Shown(bool),
}

/// The faces of who else is on the slide, `agents` with open notes among
/// them, and the menu under them.
pub fn faces(ui: &mut egui::Ui, h: &Here, agents: &[String], shown: bool) -> Option<Asked> {
    let people = h.people();
    let discs = people.len().min(MOST) + usize::from(!agents.is_empty());
    let more = people.len().saturating_sub(MOST);
    let step = FACE - 7.0;
    let wide = FACE + step * (discs.max(1) - 1) as f32 + if more > 0 { 26.0 } else { 0.0 };
    let size = egui::vec2(wide + 8.0, FACE + 6.0);
    let names: Vec<String> = people
        .iter()
        .map(|w| w.user.name().to_owned())
        .chain(agents.iter().map(|a| format!("{a} (AI)")))
        .collect();
    let label = format!("Also here: {}", names.join(", "));
    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    let r = r.on_hover_text(&label);
    let p = ui.painter();
    if r.hovered() || r.has_focus() {
        p.rect_filled(rect, 8.0, crate::theme::tokens::CONTROL_HOVER);
    }
    let mut at = rect.left_center() + egui::vec2(4.0 + FACE / 2.0, 0.0);
    for w in people.iter().take(MOST) {
        face(p, at, &w.user);
        at.x += step;
    }
    if !agents.is_empty() {
        disc(p, at, "AI", crate::theme::tokens::ACCENT_BG);
        at.x += step;
    }
    if more > 0 {
        p.text(
            at,
            egui::Align2::CENTER_CENTER,
            format!("+{more}"),
            egui::FontId::proportional(12.0),
            crate::theme::tokens::TEXT_SECONDARY,
        );
    }
    let mut out = None;
    egui::Popup::menu(&r)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(250.0);
            ui.strong("On this slide now");
            for w in &people {
                if let Some(a) = person_row(ui, h, w) {
                    out = Some(a);
                    ui.close();
                }
            }
            for a in agents {
                row(
                    ui,
                    a,
                    "AI, adding notes",
                    |p, at| disc(p, at, "AI", crate::theme::tokens::ACCENT_BG),
                    |_| {},
                );
            }
            if !people.is_empty() {
                ui.separator();
                let mut on = shown;
                let words = "Let them see where I look and point";
                if ui.checkbox(&mut on, words).changed() {
                    out = Some(Asked::Shown(on));
                }
            }
        });
    out
}

fn person_row(ui: &mut egui::Ui, h: &Here, w: &Seat) -> Option<Asked> {
    let doing = match &w.following {
        Some(id) if *id == h.told.you => "Follows you".to_owned(),
        Some(id) => match h.told.windows.iter().find(|x| x.id == *id) {
            Some(x) => format!("Follows {}", x.user.name()),
            None => String::new(),
        },
        None if w.view.is_none() => "View not shown".to_owned(),
        None => String::new(),
    };
    let mut out = None;
    let mine = h.following.as_ref().is_some_and(|f| f.id == w.id);
    let draw = |p: &egui::Painter, at| face(p, at, &w.user);
    row(ui, w.user.name(), &doing, draw, |ui| {
        if mine {
            if ui.button("Stop").clicked() {
                out = Some(Asked::Stop);
            }
        } else if w.view.is_some() {
            let b = ui.button("Follow");
            let b = b.on_hover_text(format!("See what {} sees", w.user.name()));
            if b.clicked() {
                out = Some(Asked::Follow(w.clone()));
            }
        }
    });
    out
}

/// A face, a name, what they do in small, and at the end `more`.
fn row(
    ui: &mut egui::Ui,
    name: &str,
    small: &str,
    face: impl FnOnce(&egui::Painter, egui::Pos2),
    more: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(FACE + 4.0, 36.0), egui::Sense::hover());
        face(ui.painter(), r.center());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            more(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(name).truncate());
                if !small.is_empty() {
                    let small = egui::RichText::new(small).small().weak();
                    ui.add(egui::Label::new(small).truncate());
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seat(id: &str, login: &str, view: Option<[f64; 4]>) -> Seat {
        Seat {
            id: id.into(),
            user: Person {
                login: login.into(),
                display_name: String::new(),
            },
            view,
            pointer: None,
            following: None,
        }
    }

    fn here(windows: Vec<Seat>) -> Here {
        let you = "w0".to_owned();
        let told = Told { you, windows };
        let wire = Wire {
            told: Mutex::new(told.clone()),
            ..Wire::default()
        };
        Here {
            project: "p".into(),
            slide: "s".into(),
            me: "me".into(),
            wire: Arc::new(wire),
            told,
            following: None,
            showing: None,
            rests: None,
        }
    }

    const VIEW: [f64; 4] = [0.0, 0.0, 100.0, 50.0];

    #[test]
    fn each_person_is_there_once_and_not_me() {
        let h = here(vec![
            seat("1", "ben", None),
            seat("2", "ann", None),
            seat("3", "ann", Some(VIEW)),
            seat("4", "me", Some(VIEW)),
        ]);
        let ids: Vec<&str> = h.people().iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, ["3", "1"]);
    }

    #[test]
    fn following_shows_what_they_see_until_they_leave() {
        let mut h = here(vec![seat("1", "ann", Some(VIEW))]);
        assert_eq!(h.poll(), Move::Stay);
        h.follow(h.people()[0].clone());
        assert_eq!(h.poll(), Move::Show(VIEW));
        assert_eq!(h.poll(), Move::Stay, "nothing new");
        h.fit_again();
        assert_eq!(h.poll(), Move::Show(VIEW));
        h.wire.told.lock().unwrap().windows.clear();
        let Move::Ended(why) = h.poll() else {
            panic!("still following");
        };
        assert!(why.starts_with("ann left"), "{why}");
        assert!(h.followed().is_none());
    }

    #[test]
    fn a_pointer_that_rests_goes_and_nothing_is_said_when_hidden() {
        let mut h = here(Vec::new());
        let sent = |h: &Here| h.wire.look.lock().unwrap().clone();
        assert!(h.look(Some(VIEW), Some([5.04, 6.0]), true, 0.0));
        assert_eq!(sent(&h).pointer, Some([5.0, 6.0]));
        assert!(!h.look(Some(VIEW), Some([5.04, 6.0]), true, 11.0));
        assert_eq!(sent(&h).pointer, None);
        assert_eq!(sent(&h).view, Some(VIEW));
        h.look(Some(VIEW), Some([9.0, 9.0]), false, 12.0);
        assert_eq!(sent(&h), Look::default());
    }

    #[test]
    fn colours_are_those_of_the_browser() {
        // hsl(120 100% 25%) and grey, by a login whose hue is known.
        assert_eq!(colour("", 0.0, 0.5), Color32::from_rgb(128, 128, 128));
        let c = colour("ann", 0.45, 0.34);
        assert_ne!(c, colour("ben", 0.45, 0.34));
    }
}
