//! Datasets whose publisher asks each person to accept terms first: the card
//! on the dataset's page where the person connects their own account, and
//! what the commands say while access is missing.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, channel};

use patina_api::{Value, json};
use patina_catalog::Entry;
use patina_slide::hf::{self, Access, Token};

use crate::hf_account::{self, From};

/// What a check found.
struct Found {
    access: Access,
    /// The account's name and where its token came from.
    account: Option<(String, From)>,
}

/// The person's account and what it can read.
#[derive(Default)]
pub struct AccessPanel {
    /// The token being pasted. Cleared as soon as it is sent.
    typed: String,
    /// The repository asked about, and the answer to come.
    asking: Option<(String, Receiver<Found>)>,
    /// What the last check of each repository found.
    known: BTreeMap<String, Access>,
    account: Option<(String, From)>,
}

/// What is said of a source that wants a sign-in Patina does not have.
const UNSUPPORTED: &str = "Its source asks for a sign-in that Patina does not support yet.";

/// Ask whether the person's token can read `repo`. Goes to the network.
fn look(repo: &str) -> Found {
    let Some((token, from)) = hf_account::current() else {
        return Found {
            access: Access::NoToken,
            account: None,
        };
    };
    match hf::who(&token) {
        Ok(name) => Found {
            access: hf::check_access(repo, Some(&token)),
            account: Some((name, from)),
        },
        Err(access) => Found {
            access,
            account: None,
        },
    }
}

impl AccessPanel {
    /// Whether the dataset's files can be read, as far as is known.
    pub fn granted(&self, e: &Entry) -> bool {
        !e.needs_account()
            || e.account_repo()
                .is_some_and(|r| self.known.get(r) == Some(&Access::Granted))
    }

    fn ask(&mut self, repo: &str, what: impl FnOnce(&str) -> Found + Send + 'static) {
        let (tx, rx) = channel();
        let of = repo.to_owned();
        std::thread::spawn(move || {
            let _ = tx.send(what(&of));
        });
        self.asking = Some((repo.to_owned(), rx));
    }

    fn poll(&mut self) {
        let Some((repo, rx)) = &self.asking else {
            return;
        };
        let found = match rx.try_recv() {
            Ok(f) => f,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Found {
                access: Access::Unknown("the check stopped".into()),
                account: None,
            },
        };
        self.known.insert(repo.clone(), found.access);
        self.account = found.account;
        self.asking = None;
    }

    /// Try the pasted token, and keep it only if Hugging Face knows it.
    fn connect(&mut self, repo: &str) {
        let typed = std::mem::take(&mut self.typed);
        let Some(token) = Token::new(&typed) else {
            return;
        };
        self.known.clear();
        self.ask(repo, move |repo| match hf::who(&token) {
            Ok(name) => {
                let access = hf::check_access(repo, Some(&token));
                Found {
                    access,
                    account: Some((name, hf_account::connect(token))),
                }
            }
            Err(access) => Found {
                access,
                account: None,
            },
        });
    }

    fn disconnect(&mut self, repo: &str) {
        self.known.clear();
        self.account = None;
        self.ask(repo, |repo| {
            hf_account::disconnect();
            look(repo)
        });
    }
}

/// The card on a dataset's page: whether the person has access, and the
/// steps to it.
pub fn card(ui: &mut egui::Ui, panel: &mut AccessPanel, e: &Entry) {
    let Some(repo) = e.account_repo() else {
        ui.label(UNSUPPORTED);
        return;
    };
    panel.poll();
    if panel.asking.is_none() && !panel.known.contains_key(repo) {
        panel.ask(repo, look);
    }
    if panel.asking.is_some() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Checking your access to this dataset…");
        });
        return;
    }
    let access = panel.known.get(repo).cloned().unwrap_or(Access::NoToken);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        if access == Access::Granted {
            ui.horizontal_wrapped(|ui| {
                ui.label(access.message());
                account_line(ui, panel, repo);
            });
            return;
        }
        ui.label(egui::RichText::new("Needs access").strong());
        ui.label(access.message());
        let connected = panel.account.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.hyperlink_to("Read and accept the terms", e.terms_url());
            if !connected || access == Access::TokenTooNarrow {
                ui.label("·");
                ui.hyperlink_to("Create a token", hf::NEW_TOKEN_PAGE);
            }
            if connected || matches!(access, Access::Unknown(_)) {
                if ui.button("Check again").clicked() {
                    panel.known.remove(repo);
                }
                account_line(ui, panel, repo);
            }
        });
        if !connected || access == Access::TokenTooNarrow {
            ui.horizontal_wrapped(|ui| {
                let l = ui.label("Access token");
                let field = ui
                    .add(
                        egui::TextEdit::singleline(&mut panel.typed)
                            .password(true)
                            .hint_text("hf_…")
                            .desired_width(280.0_f32.min(ui.available_width())),
                    )
                    .labelled_by(l.id);
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ready = !panel.typed.trim().is_empty();
                let pressed = ui
                    .add_enabled(ready, egui::Button::new("Connect"))
                    .clicked();
                if ready && (pressed || enter) {
                    panel.connect(repo);
                }
            });
        }
        ui.label(
            egui::RichText::new(
                "Hugging Face may give your username and email address to the dataset's owners when you accept. Patina sends the token only to Hugging Face, and keeps it in this computer's keychain, or until you close Patina if there is none.",
            )
            .small()
            .weak(),
        );
    });
}

/// "Connected as …" with Disconnect.
fn account_line(ui: &mut egui::Ui, panel: &mut AccessPanel, repo: &str) {
    let Some((name, from)) = panel.account.clone() else {
        return;
    };
    ui.label(
        egui::RichText::new(match from {
            From::Keychain => format!("Connected as {name}."),
            From::Session => format!("Connected as {name}, until you close Patina."),
            From::Environment => format!("Connected as {name}, with the token in HF_TOKEN."),
        })
        .weak(),
    );
    if from != From::Environment
        && ui
            .button("Disconnect")
            .on_hover_text(
                "Forget the token on this computer. To cancel it, delete it on Hugging Face.",
            )
            .clicked()
    {
        panel.disconnect(repo);
    }
}

/// `catalog.access`: whether the person can read the dataset. Says neither
/// who they are nor anything of the token.
pub fn access_json(e: &Entry) -> Value {
    if !e.needs_account() {
        return json!({"id": e.id, "needs_account": false, "access": "granted"});
    }
    let Some(repo) = e.account_repo() else {
        return json!({"id": e.id, "needs_account": true, "access": "unsupported", "message": UNSUPPORTED});
    };
    let access = look(repo).access;
    json!({
        "id": e.id,
        "needs_account": true,
        "access": access.key(),
        "message": access.message(),
        "terms_url": e.terms_url(),
        "next": (access != Access::Granted).then_some("The person does this themselves: they accept the terms on terms_url, then connect their account on the dataset's page in the Data catalog window (catalog.browse with this id). Do not accept terms for them, and do not ask for their token."),
    })
}

/// Nothing, or why the dataset's slides cannot be read or go where asked.
/// `refusing_server`: they are going to a server that does not take slides
/// each person needs their own account for.
pub fn need_access(e: &Entry, refusing_server: bool) -> Result<(), String> {
    if !e.needs_account() {
        return Ok(());
    }
    if refusing_server && let Some(why) = e.server_refusal() {
        return Err(why);
    }
    let Some(repo) = e.account_repo() else {
        return Err(format!("{}: {UNSUPPORTED}", e.id));
    };
    match look(repo).access {
        Access::Granted => Ok(()),
        a => Err(format!("{}: {} {}", e.id, a.message(), e.terms_url())),
    }
}
