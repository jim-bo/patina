//! Windows connected to another copy of the server.
//!
//! A window's WebSocket ends at one copy, but an agent's next request, or
//! someone else's change to the slide it shows, may reach another. So each
//! copy keeps a [`Card`] for each of its windows in the database, and the
//! copies write each other letters there ([`Letter`]). A copy looks for its
//! letters every second while it has a window or waits for an answer, and
//! not at all otherwise, so an idle server costs nothing.
//!
//! A letter lives for at most [`CALL_TIMEOUT`] and is removed when it is read.
//! It may hold what a window shows, as an answer to an agent.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use patina_core::{PatinaError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Notify, oneshot};

use crate::agents::Ai;
use crate::docs::{ShortTerm, now_ms};
use crate::server::Server;
use crate::sync::{Locked, runtime};
use crate::viewers::{CALL_TIMEOUT, CallError, Viewer};

/// The sort of record a card is.
const CARD: &str = "window";
/// How long a window is listed after its copy stopped, and how often a copy
/// says that it is still there.
const CARD_LASTS: Duration = Duration::from_secs(90);
const CARD_EVERY: Duration = Duration::from_secs(30);
/// How often a window's card follows what the window shows.
const STATE_EVERY: Duration = Duration::from_secs(3);

/// How often a copy looks for letters, and how often when it expects one.
const LOOK_EVERY: Duration = Duration::from_secs(1);
const LOOK_SOON: Duration = Duration::from_millis(200);
/// For this long after a letter, another one is expected.
const MORE_TO_COME: Duration = Duration::from_secs(20);

/// The longest text in one record, in bytes. Longer letters, such as those
/// with a picture, are kept in pieces.
const PIECE: usize = 400_000;

/// What other copies know of a window.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Card {
    /// The copy of the server it is connected to.
    copy: String,
    pub(crate) id: String,
    pub(crate) user: i64,
    pub(crate) name: String,
    pub(crate) server_url: String,
    pub(crate) since: String,
    pub(crate) summary: Value,
}

#[derive(Serialize, Deserialize)]
enum Letter {
    /// A slide changed: tell the windows of those who may see it.
    Changed {
        project: String,
        slide: String,
        note: Value,
    },
    /// Something for a window of `user`.
    Ask {
        /// The copy to answer.
        from: String,
        id: String,
        user: i64,
        window: String,
        what: Ask,
    },
    /// The answer to the `Ask` with this id.
    Answer {
        id: String,
        answer: std::result::Result<Value, CallError>,
    },
}

#[derive(Serialize, Deserialize)]
pub(crate) enum Ask {
    /// The tools it offers.
    Tools,
    Call {
        tool: String,
        arguments: Value,
        ai: Option<i64>,
    },
}

/// A letter, or its first piece.
#[derive(Serialize, Deserialize)]
struct Envelope {
    text: String,
    /// Where the other pieces are, in order.
    more: Vec<String>,
}

type Answer = std::result::Result<Value, CallError>;

/// How this copy reaches the others.
pub(crate) struct OtherCopies {
    kept: ShortTerm,
    /// This copy's name, new at every start.
    me: String,
    /// Who waits for an answer, by the letter's id.
    waiting: Mutex<HashMap<String, oneshot::Sender<Answer>>>,
    /// What the cards of this copy's windows say, and since when.
    written: Mutex<HashMap<String, (Value, Instant)>>,
    /// There is a reason to look for letters.
    wake: Arc<Notify>,
    started: Once,
}

/// Takes the wish for an answer back when nobody waits for it any more.
struct Waits<'a>(&'a OtherCopies, String);

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        self.0.waiting.locked().remove(&self.1);
    }
}

fn letters_to(copy: &str) -> String {
    format!("letter {copy}")
}

const MORE: &str = "letter piece";

impl OtherCopies {
    /// None if there can be no others.
    pub(crate) fn new(kept: ShortTerm) -> Option<Self> {
        (!kept.is_alone()).then(|| Self {
            kept,
            me: name(),
            waiting: Mutex::default(),
            written: Mutex::default(),
            wake: Arc::default(),
            started: Once::new(),
        })
    }

    /// Windows of other copies, of everyone.
    pub(crate) async fn windows(&self) -> Result<Vec<Card>> {
        let mut all: Vec<Card> = self.kept.all(CARD).await?;
        all.retain(|c| c.copy != self.me);
        Ok(all)
    }

    /// Start to look for letters, now that there may be some.
    pub(crate) fn look(&self, st: &Arc<Server>) {
        self.started.call_once(|| {
            let (st, wake) = (Arc::downgrade(st), self.wake.clone());
            runtime().spawn(async move {
                let mut last = None;
                while let Some(st) = st.upgrade() {
                    let Some(me) = &st.viewers.others else { return };
                    let waits = !me.waiting.locked().is_empty();
                    let windows = st.viewers.here();
                    if windows.is_empty() && !waits {
                        drop((windows, st));
                        // Not for good, to see when the server is gone.
                        let _ = tokio::time::timeout(CARD_LASTS, wake.notified()).await;
                        continue;
                    }
                    for v in &windows {
                        me.keep_card(&st, v, false).await;
                    }
                    drop(windows);
                    match me.read(&st).await {
                        Ok(true) => last = Some(Instant::now()),
                        Ok(false) => {}
                        Err(e) => log::warn!("letters from other copies: {e}"),
                    }
                    drop(st);
                    let soon = waits || last.is_some_and(|l| l.elapsed() < MORE_TO_COME);
                    tokio::time::sleep(if soon { LOOK_SOON } else { LOOK_EVERY }).await;
                }
            });
        });
        self.wake.notify_one();
    }

    /// Write a window's card if it is `new`, shows something else, or would
    /// run out.
    pub(crate) async fn keep_card(&self, st: &Server, v: &Viewer, new: bool) {
        let summary = v.summary();
        let due = match self.written.locked().get(&v.id) {
            Some((was, at)) => {
                at.elapsed() >= CARD_EVERY || (at.elapsed() >= STATE_EVERY && *was != summary)
            }
            None => true,
        };
        if !(due || new) {
            return;
        }
        let card = Card {
            copy: self.me.clone(),
            id: v.id.clone(),
            user: v.user,
            name: v.name.clone(),
            server_url: v.server_url.clone(),
            since: v.since.clone(),
            summary: summary.clone(),
        };
        if let Err(e) = self.kept.put(CARD, &v.id, &card, CARD_LASTS).await {
            log::warn!("could not tell other copies of the window {}: {e}", v.id);
            return;
        }
        let at = (summary, Instant::now());
        self.written.locked().insert(v.id.clone(), at);
        // It may have closed meanwhile.
        if !new && !st.viewers.here().iter().any(|w| w.id == v.id) {
            self.drop_card(&v.id).await;
        }
    }

    pub(crate) async fn drop_card(&self, id: &str) {
        self.written.locked().remove(id);
        if let Err(e) = self.kept.remove(CARD, id).await {
            log::warn!("could not tell other copies that {id} closed: {e}");
        }
    }

    /// Tell every other copy that has windows of a change, without waiting.
    pub(crate) fn changed(self: &Arc<Self>, project: &str, slide: &str, note: &Value) {
        let letter = Letter::Changed {
            project: project.to_owned(),
            slide: slide.to_owned(),
            note: note.clone(),
        };
        let me = self.clone();
        runtime().spawn(async move {
            let sent = async {
                let windows = me.windows().await?;
                let copies: BTreeSet<String> = windows.into_iter().map(|c| c.copy).collect();
                for copy in copies {
                    me.send(&copy, &letter).await?;
                }
                Ok::<(), PatinaError>(())
            };
            if let Err(e) = sent.await {
                log::warn!("could not tell other copies of a change: {e}");
            }
        });
    }

    /// Ask a window of another copy, and wait for its answer.
    pub(crate) async fn ask(&self, st: &Arc<Server>, card: &Card, what: Ask) -> Answer {
        let id = name();
        let (tx, mut answer) = oneshot::channel();
        self.waiting.locked().insert(id.clone(), tx);
        let waits = Waits(self, id);
        self.look(st);
        let letter = Letter::Ask {
            from: self.me.clone(),
            id: waits.1.clone(),
            user: card.user,
            window: card.id.clone(),
            what,
        };
        if let Err(e) = self.send(&card.copy, &letter).await {
            log::warn!("could not reach the window {}: {e}", card.id);
            return Err(CallError::Disconnected);
        }
        let until = Instant::now() + CALL_TIMEOUT;
        while Instant::now() < until {
            match tokio::time::timeout(Duration::from_secs(5), &mut answer).await {
                Ok(Ok(a)) => return a,
                Ok(Err(_)) => return Err(CallError::Disconnected),
                // Its copy may have stopped, and will never answer.
                Err(_) => {
                    if let Ok(None) = self.kept.get::<Card>(CARD, &card.id).await {
                        return Err(CallError::Disconnected);
                    }
                }
            }
        }
        Err(CallError::Timeout)
    }

    async fn send(&self, copy: &str, letter: &Letter) -> Result<()> {
        let all = serde_json::to_string(letter).map_err(|e| PatinaError::Backend(e.to_string()))?;
        let id = name();
        let mut pieces = in_pieces(&all, PIECE);
        let text = pieces.next().unwrap_or_default().to_owned();
        let mut more = Vec::new();
        for (i, piece) in pieces.enumerate() {
            let at = format!("{id}-{i}");
            self.kept.put(MORE, &at, &piece, CALL_TIMEOUT).await?;
            more.push(at);
        }
        let envelope = Envelope { text, more };
        self.kept
            .put(&letters_to(copy), &id, &envelope, CALL_TIMEOUT)
            .await
    }

    /// Read the letters to this copy. Whether there were any.
    async fn read(&self, st: &Arc<Server>) -> Result<bool> {
        let new: Vec<Envelope> = self.kept.take_all(&letters_to(&self.me)).await?;
        let any = !new.is_empty();
        for e in new {
            let mut text = e.text;
            for at in &e.more {
                let piece: Option<String> = self.kept.take(MORE, at).await?;
                text += &piece.unwrap_or_default();
            }
            match serde_json::from_str(&text) {
                Ok(letter) => self.act_on(st, letter).await,
                Err(e) => log::warn!("a letter from another copy: {e}"),
            }
        }
        Ok(any)
    }

    async fn act_on(&self, st: &Arc<Server>, letter: Letter) {
        match letter {
            Letter::Changed {
                project,
                slide,
                note,
            } => st.notify_here(&project, &slide, note).await,
            Letter::Answer { id, answer } => {
                if let Some(tx) = self.waiting.locked().remove(&id) {
                    let _ = tx.send(answer);
                }
            }
            Letter::Ask {
                from,
                id,
                user,
                window,
                what,
            } => {
                let viewer = st.viewers.of(user).into_iter().find(|v| v.id == window);
                let st = st.clone();
                // It may take a while, and other letters wait.
                runtime().spawn(async move {
                    let answer = match (viewer, what) {
                        (None, _) => Err(CallError::Disconnected),
                        (Some(v), Ask::Tools) => Ok(Value::Array(v.tools.clone())),
                        (
                            Some(v),
                            Ask::Call {
                                tool,
                                arguments,
                                ai,
                            },
                        ) => v.call(&tool, arguments, ai.map(Ai)).await,
                    };
                    let Some(me) = &st.viewers.others else { return };
                    if let Err(e) = me.send(&from, &Letter::Answer { id, answer }).await {
                        log::warn!("could not answer another copy: {e}");
                    }
                });
            }
        }
    }
}

/// A new name that nothing else has; later ones sort after.
fn name() -> String {
    format!("{:013}-{:016x}", now_ms(), rand_u64())
}

fn rand_u64() -> u64 {
    let mut b = [0; 8];
    if getrandom::fill(&mut b).is_err() {
        // The time in it still tells names apart.
        log::warn!("the system gave no random numbers");
    }
    u64::from_ne_bytes(b)
}

/// `text` cut into pieces of at most `most` bytes, never inside a character.
fn in_pieces(mut text: &str, most: usize) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let (piece, rest) = text.split_at(text.floor_char_boundary(most));
        text = rest;
        Some(piece)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_in_pieces_is_whole_again() {
        let text = "aé€😀".repeat(50);
        let pieces: Vec<&str> = in_pieces(&text, 7).collect();
        assert!(pieces.iter().all(|p| !p.is_empty() && p.len() <= 7));
        assert_eq!(pieces.concat(), text);
        assert_eq!(in_pieces("", 7).count(), 0);
    }
}
