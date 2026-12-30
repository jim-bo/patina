//! Who is on a slide now: their names, the part each one looks at, and
//! where they point.
//!
//! A window that shows a slide keeps a WebSocket to `.../slides/{s}/here`
//! open. It sends what it shows, and is sent everyone else's whenever that
//! changes. Nothing is stored, and nothing is left when the window goes.
//!
//! Messages, as JSON text frames:
//!
//! * window to server: `{view, pointer, following}`, each of which may be
//!   left out: the part of the slide on screen `[x0, y0, x1, y1]`, the
//!   pointer `[x, y]` (both in level-0 pixels), and the id of the window
//!   it follows.
//! * server to window: `{you, windows: [Seat]}`, at most
//!   [`EVERY`] apart, so a slow connection gets the newest and no backlog.
//! * server to window: `{changed: {what: "detections", fingerprint}}` when
//!   the slide's cells were saved, by whichever window or job. The
//!   fingerprint is that of the set stored now, null when there is none.
//!
//! In a project that is read independently ([`crate::reading`]), where
//! someone looks says what they are outlining: it is only shown once both
//! have finished the slide.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Extension;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::agents::Ai;
use crate::db::User;
use crate::docs::ShortTerm;
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::reading::{Sight, in_person};
use crate::server::{Caller, Server, St, p_id};
use crate::shares::Person;
use crate::sync::Locked;
use crate::viewers::same_origin;

/// The least time between two messages to one window.
pub const EVERY: Duration = Duration::from_millis(80);
/// Windows on one slide.
const MOST: usize = 60;
const PING_EVERY: Duration = Duration::from_secs(20);
/// A window that sends nothing (pongs included) for this long is gone.
const IDLE: Duration = Duration::from_secs(60);
/// How often a server with other copies looks for windows on those, how
/// often it repeats its own, and how long a copy that stopped is believed.
const AWAY_EVERY: Duration = Duration::from_secs(2);
const AWAY_AGAIN: Duration = Duration::from_secs(20);
const AWAY_LASTS: Duration = Duration::from_secs(45);

/// A window that shows the slide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Seat {
    pub id: String,
    pub user: Person,
    /// The part of the slide on their screen, unless they don't show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<[f64; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<[f64; 2]>,
    /// The window they follow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub following: Option<String>,
}

/// What a window sends.
#[derive(Debug, Default, Deserialize)]
struct Look {
    #[serde(default)]
    view: Option<[f64; 4]>,
    #[serde(default)]
    pointer: Option<[f64; 2]>,
    #[serde(default)]
    following: Option<String>,
}

type Key = (String, String);

struct Room {
    /// Windows connected to this copy of the server, by id.
    here: BTreeMap<String, Seat>,
    /// Those of other copies.
    away: BTreeMap<String, Seat>,
    /// The last change to the slide's cells.
    cells: Option<Changed>,
    /// Told of every change.
    news: watch::Sender<()>,
}

/// The slide's cells were saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Changed {
    /// Tells one save from the next.
    save: String,
    changed: serde_json::Value,
}

/// What copies of the server tell each other about a slide.
#[derive(Deserialize)]
#[serde(untagged)]
enum Away {
    Changed(Changed),
    Seat(Seat),
}

/// The id that a [`Changed`] is kept under, beside the windows' ids.
const CELLS: &str = "cells";

/// Every slide somebody has open.
pub struct Here {
    rooms: Mutex<HashMap<Key, Room>>,
    /// Goes up when what people may see of each other changes.
    rules: AtomicU64,
    /// Where copies of the server find each other's windows, if there are any.
    kept: Option<ShortTerm>,
}

impl Here {
    pub(crate) fn new(kept: ShortTerm) -> Self {
        Self {
            rooms: Mutex::default(),
            rules: AtomicU64::new(0),
            kept: (!kept.is_alone()).then_some(kept),
        }
    }

    fn join(&self, key: &Key, seat: Seat) -> Option<watch::Receiver<()>> {
        let mut rooms = self.rooms.locked();
        let room = rooms.entry(key.clone()).or_insert_with(|| Room {
            here: BTreeMap::new(),
            away: BTreeMap::new(),
            cells: None,
            news: watch::Sender::new(()),
        });
        if room.here.len() >= MOST {
            return None;
        }
        room.here.insert(seat.id.clone(), seat);
        room.news.send_replace(());
        Some(room.news.subscribe())
    }

    fn leave(&self, key: &Key, id: &str) {
        let mut rooms = self.rooms.locked();
        if let Some(room) = rooms.get_mut(key) {
            room.here.remove(id);
            room.news.send_replace(());
            if room.here.is_empty() {
                rooms.remove(key);
            }
        }
    }

    fn look(&self, key: &Key, id: &str, now: Look) {
        let mut rooms = self.rooms.locked();
        let Some(room) = rooms.get_mut(key) else {
            return;
        };
        let Some(seat) = room.here.get_mut(id) else {
            return;
        };
        let new = Seat {
            view: now
                .view
                .filter(|v| v.iter().all(|x| x.is_finite()) && v[0] < v[2] && v[1] < v[3]),
            pointer: now.pointer.filter(|p| p.iter().all(|x| x.is_finite())),
            following: now.following.filter(|f| f.len() <= 40),
            ..seat.clone()
        };
        if new != *seat {
            *seat = new;
            room.news.send_replace(());
        }
    }

    /// Everyone but the window `me`, as `sight` lets them be seen.
    fn others(&self, key: &Key, me: &str, sight: &Sight) -> Vec<Seat> {
        let rooms = self.rooms.locked();
        let all = rooms.get(key).into_iter();
        all.flat_map(|r| r.here.values().chain(r.away.values()))
            .filter(|s| s.id != me)
            .map(|s| {
                let mut s = s.clone();
                if !sight.shows_screen_of(&s.user.login) {
                    (s.view, s.pointer) = (None, None);
                }
                s
            })
            .collect()
    }

    /// The slide's cells were saved: tell every window on it, also those
    /// connected to other copies of the server.
    pub(crate) async fn cells_saved(&self, p: &str, s: &str, note: &serde_json::Value) {
        let key = (p.to_owned(), s.to_owned());
        let saved = Changed {
            save: crate::jobs::short_random(),
            changed: json!({ "what": note["what"], "fingerprint": note["fingerprint"] }),
        };
        self.set_cells(&key, saved.clone());
        if let Some(kept) = &self.kept
            && let Err(e) = kept.put(&sort(&key), CELLS, &saved, AWAY_LASTS).await
        {
            log::warn!("could not tell other copies of saved cells: {e}");
        }
    }

    fn set_cells(&self, key: &Key, saved: Changed) {
        if let Some(room) = self.rooms.locked().get_mut(key)
            && room.cells.as_ref() != Some(&saved)
        {
            room.cells = Some(saved);
            room.news.send_replace(());
        }
    }

    fn cells(&self, key: &Key) -> Option<Changed> {
        self.rooms.locked().get(key)?.cells.clone()
    }

    fn seat(&self, key: &Key, id: &str) -> Option<Seat> {
        self.rooms.locked().get(key)?.here.get(id).cloned()
    }

    fn set_away(&self, key: &Key, seats: Vec<Seat>) {
        if let Some(room) = self.rooms.locked().get_mut(key) {
            let away: BTreeMap<String, Seat> = seats
                .into_iter()
                .filter(|s| !room.here.contains_key(&s.id))
                .map(|s| (s.id.clone(), s))
                .collect();
            if away != room.away {
                room.away = away;
                room.news.send_replace(());
            }
        }
    }

    /// Someone finished a slide, or independent reading went on or off:
    /// every window asks anew what it may be sent.
    pub(crate) fn rules_changed(&self) {
        self.rules.fetch_add(1, Ordering::Relaxed);
        for room in self.rooms.locked().values() {
            room.news.send_replace(());
        }
    }
}

/// The sort of record another copy's windows on a slide are.
fn sort((p, s): &Key) -> String {
    format!("here {p} {s}")
}

/// `GET .../slides/{s}/here`: be seen on a slide, and see who else is.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/here",
    tag = "projects",
    summary = "Who is on this slide now, and where they look and point: a WebSocket",
    description = "Send `{view: [x0, y0, x1, y1], pointer: [x, y], following: id}` in level-0 pixels, each optional, whenever it changes. You get `{you: id, windows: [...]}` with everyone else's, and `{changed: {what: \"detections\", fingerprint}}` when the slide's cells were saved. Nothing is stored. For people only.",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses(
        (status = 101, description = "Switching to the WebSocket"),
        (status = 401, description = "Not signed in", body = ErrorBody),
        (status = 403, description = "A guest, an agent, or another site's page", body = ErrorBody),
        (status = 404, description = "Not found", body = ErrorBody)
    )
)]
pub(crate) async fn connect(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    headers: HeaderMap,
    ai: Option<Extension<Ai>>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    if !same_origin(&headers) {
        return Err(ApiError::forbidden(
            "another site's page may not ask who is on a slide",
        ));
    }
    in_person(&headers, ai)?;
    if st.db.is_guest(c.user.id).await? {
        return Err(ApiError::forbidden("guests don't see who else is here"));
    }
    let (_, _, h) = st.visible(&c.user, &p).await?;
    h.store.get_slide(&p_id(&h), &s).await?;
    let hash = c.token_hash().to_owned();
    Ok(ws
        .max_message_size(4096)
        .on_upgrade(move |sock| run(st, c.user, hash, (p, s), sock)))
}

/// What `user` may see of the others, or `None` once they may not see the
/// slide at all.
async fn sight(st: &Server, user: &User, (p, s): &Key) -> Option<Sight> {
    let (_, access, _) = st.visible(user, p).await.ok()?;
    st.sight(user, &access, p, s).await.ok()
}

async fn run(st: Arc<Server>, user: User, token: String, key: Key, mut sock: WebSocket) {
    let id = crate::jobs::short_random();
    let seat = Seat {
        id: id.clone(),
        user: Person {
            login: user.login.clone(),
            display_name: user.display_name.clone(),
        },
        view: None,
        pointer: None,
        following: None,
    };
    let mut rules = st.here.rules.load(Ordering::Relaxed);
    let Some(mut may) = sight(&st, &user, &key).await else {
        return;
    };
    let Some(mut news) = st.here.join(&key, seat) else {
        return;
    };
    news.mark_changed();
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut away = tokio::time::interval(AWAY_EVERY);
    let mut told: Option<(Seat, Instant)> = None;
    let (mut heard, mut sent) = (Instant::now(), Instant::now() - EVERY);
    let mut last = None;
    // The window read the cells just before it came.
    let mut cells = st.here.cells(&key);
    loop {
        tokio::select! {
            msg = sock.recv() => match msg {
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(m)) => {
                    heard = Instant::now();
                    if let Message::Text(t) = m
                        && let Ok(look) = serde_json::from_str(&t)
                    {
                        st.here.look(&key, &id, look);
                    }
                }
            },
            // Waits out the pause first, so what it sends is the newest.
            _ = async {
                let _ = news.changed().await;
                news.mark_changed();
                tokio::time::sleep_until(sent + EVERY).await;
            } => {
                news.mark_unchanged();
                let now = st.here.rules.load(Ordering::Relaxed);
                if now != rules {
                    rules = now;
                    match sight(&st, &user, &key).await {
                        Some(s) => may = s,
                        None => break,
                    }
                }
                let others = st.here.others(&key, &id, &may);
                if last.as_ref() != Some(&others) {
                    let text = json!({ "you": id, "windows": others }).to_string();
                    if sock.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                    last = Some(others);
                    sent = Instant::now();
                }
                let saved = st.here.cells(&key);
                if saved != cells {
                    if let Some(c) = &saved {
                        let text = json!({ "changed": c.changed }).to_string();
                        if sock.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                        sent = Instant::now();
                    }
                    cells = saved;
                }
            },
            _ = away.tick(), if st.here.kept.is_some() => {
                if let Err(e) = tell(&st, &key, &id, &mut told).await {
                    log::warn!("who is on a slide, from other copies: {e}");
                }
            },
            _ = ping.tick() => {
                // Signed out, or the project is no longer shared with them.
                let still = matches!(st.db.user_for_token(&token).await, Ok(Some(u)) if u.id == user.id);
                match sight(&st, &user, &key).await {
                    Some(s) if still && heard.elapsed() < IDLE => may = s,
                    _ => break,
                }
                if sock.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        }
    }
    st.here.leave(&key, &id);
    if let Some(kept) = &st.here.kept
        && let Err(e) = kept.remove(&sort(&key), &id).await
    {
        log::warn!("could not tell other copies that a window left: {e}");
    }
}

/// Tell the other copies of this window, and read theirs.
async fn tell(
    st: &Server,
    key: &Key,
    id: &str,
    told: &mut Option<(Seat, Instant)>,
) -> patina_core::Result<()> {
    let (Some(kept), Some(seat)) = (&st.here.kept, st.here.seat(key, id)) else {
        return Ok(());
    };
    let due = |(was, at): &(Seat, Instant)| *was != seat || at.elapsed() >= AWAY_AGAIN;
    if told.as_ref().is_none_or(due) {
        kept.put(&sort(key), id, &seat, AWAY_LASTS).await?;
        *told = Some((seat, Instant::now()));
    }
    let mut seats = Vec::new();
    for a in kept.all(&sort(key)).await? {
        match a {
            Away::Seat(s) => seats.push(s),
            Away::Changed(c) => st.here.set_cells(key, c),
        }
    }
    st.here.set_away(key, seats);
    Ok(())
}
