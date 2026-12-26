//! Slides that each person reads with their own Hugging Face account
//! (`[slides] own_accounts`).
//!
//! Many slide datasets there are given only to people who accepted their
//! terms. A project may hold such slides, and everyone in it sees that they
//! are there, but their pixels go only to those whose own account has access:
//! the server asks Hugging Face for each person, and again every few minutes.
//! Nobody's token reads a slide for anyone else.
//!
//! Everything that reads such a slide comes through [`Server::open_for`].
//! [`crate::server::open_uri`], which knows of no person, refuses them, and so
//! does all that would store what it read where the whole project sees it:
//! detection, figures, workflows, stored thumbnails, copies.
//!
//! A token is kept in the server's records, encrypted with a key that is not
//! in them ([`Seal`]). It is never sent back, logged, or shown to agents, who
//! cannot connect an account either.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use base64::Engine as _;
use patina_core::{SlideInfo, TileSource};
use patina_slide::hf::{self, Access, HfFile, Token};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use serde::{Deserialize, Serialize};

use crate::db::User;
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::limits::SlideSources;
use crate::server::{AGENT_HEADER, Caller, Config, Server, St, open_cached, p_id};
use crate::sync::Locked;

/// How long Hugging Face's yes counts, so how long a person who lost access,
/// or disconnected on another copy of the server, may go on.
const YES_LASTS: Duration = Duration::from_secs(5 * 60);
/// How long its no counts: a page of refused slides asks once.
const NO_LASTS: Duration = Duration::from_secs(10);

const KEY_FILE: &str = "account-tokens.key";
/// The record's name.
const SECRET: &str = "huggingface";

/// Encrypts tokens for the server's records, each bound to its owner.
struct Seal(LessSafeKey);

impl Seal {
    /// The key in `file`; made there first when `make`.
    fn open(file: &Path, make: bool) -> Result<Self, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
        if make && !file.exists() {
            let mut key = [0u8; 32];
            getrandom::fill(&mut key).map_err(|e| at(&e))?;
            let text = base64::engine::general_purpose::STANDARD.encode(key);
            patina_core::files::write_private(file, &text).map_err(|e| at(&e))?;
        }
        let text = std::fs::read_to_string(file).map_err(|e| at(&e))?;
        let key = base64::engine::general_purpose::STANDARD
            .decode(text.trim())
            .ok()
            .and_then(|k| UnboundKey::new(&CHACHA20_POLY1305, &k).ok())
            .ok_or_else(|| {
                at(&"not a key: it holds 32 random bytes in base64 (openssl rand -base64 32)")
            })?;
        Ok(Self(LessSafeKey::new(key)))
    }

    fn whose(user: i64) -> Aad<String> {
        Aad::from(format!("{SECRET} {user}"))
    }

    fn seal(&self, user: i64, text: &str) -> Result<String, String> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
        let mut bytes = text.as_bytes().to_vec();
        self.0
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Self::whose(user),
                &mut bytes,
            )
            .map_err(|_| "could not encrypt the token")?;
        let mut out = nonce.to_vec();
        out.append(&mut bytes);
        Ok(base64::engine::general_purpose::STANDARD.encode(out))
    }

    /// `None` when it was made with another key or for another person.
    fn read(&self, user: i64, sealed: &str) -> Option<String> {
        let all = base64::engine::general_purpose::STANDARD
            .decode(sealed)
            .ok()?;
        let (nonce, body) = all.split_at_checked(NONCE_LEN)?;
        let mut body = body.to_vec();
        let plain = self
            .0
            .open_in_place(
                Nonce::try_assume_unique_for_key(nonce).ok()?,
                Self::whose(user),
                &mut body,
            )
            .ok()?;
        String::from_utf8(plain.to_vec()).ok()
    }
}

/// One person's token as this server holds it now; the slides open for them
/// look here each time they ask Hugging Face for bytes.
type Held = Arc<Mutex<Option<Token>>>;

/// The accounts people connected, and what each may read.
pub(crate) struct Personal {
    seal: Seal,
    held: tokio::sync::Mutex<HashMap<i64, Held>>,
    /// What Hugging Face said, by person and dataset.
    said: moka::future::Cache<(i64, String), (Access, Instant)>,
    /// Small pictures of slides, for people with access alone.
    thumbs: moka::sync::Cache<String, Arc<Vec<u8>>>,
}

impl Personal {
    /// `None` unless `[slides] own_accounts` is on. `shared`: the records
    /// are in a database that other copies of the server use too.
    pub(crate) fn new(cfg: &Config, shared: bool) -> Result<Option<Self>, String> {
        if !cfg.slides.own_accounts {
            return Ok(None);
        }
        for (on, what) in [
            (
                cfg.slides.sources == SlideSources::Catalog,
                "[slides] sources = \"catalog\"",
            ),
            (cfg.slides.public_tiles, "[slides] public_tiles"),
            (cfg.guests.enabled, "[guests] enabled"),
        ] {
            if on {
                return Err(format!(
                    "[slides] own_accounts is for servers whose people have accounts, so not with {what}"
                ));
            }
        }
        let seal = match &cfg.slides.account_key_file {
            Some(f) => Seal::open(f, false)?,
            None if shared => {
                return Err("[slides] own_accounts with a shared [database] needs account_key_file, the same on every copy of the server".into());
            }
            None => Seal::open(&cfg.data_dir.join(KEY_FILE), true)?,
        };
        Ok(Some(Self {
            seal,
            held: tokio::sync::Mutex::default(),
            said: moka::future::Cache::builder()
                .max_capacity(100_000)
                .time_to_live(YES_LASTS)
                .build(),
            thumbs: moka::sync::Cache::builder()
                .weigher(|_, v: &Arc<Vec<u8>>| v.len().try_into().unwrap_or(u32::MAX))
                .max_capacity(64 << 20)
                .build(),
        }))
    }

    /// Forget what was said of `user`: their account changed.
    async fn forget(&self, user: i64) {
        let of: Vec<_> = self
            .said
            .iter()
            .map(|(k, _)| k)
            .filter(|k| k.0 == user)
            .collect();
        for k in of {
            self.said.invalidate(k.as_ref()).await;
        }
    }
}

fn no_access(why: &Access) -> ApiError {
    if let Access::Unknown(_) = why {
        return ApiError::new(StatusCode::BAD_GATEWAY, why.message());
    }
    ApiError {
        code: Some("needs_access"),
        ..ApiError::forbidden(match why {
            // The desktop app's words for it name a place this server lacks.
            Access::NoToken => {
                "This dataset needs your own Hugging Face account. Accept its terms on its page, then connect your account on this server's web page, from the menu under your name.".into()
            }
            why => why.message(),
        })
    }
}

/// The dataset an `hf://` address belongs to.
fn repo_of(uri: &str) -> ApiResult<String> {
    Ok(HfFile::parse(uri)?.repo)
}

impl Server {
    fn own_accounts(&self) -> ApiResult<&Personal> {
        self.personal.as_ref().ok_or_else(|| {
            ApiError::forbidden(
                "This server does not take slides that need each person's own account ([slides] own_accounts)",
            )
        })
    }

    /// Where `user`'s token is held, read afresh from the records.
    async fn held(&self, of: &Personal, user: i64) -> ApiResult<Held> {
        let mut all = of.held.lock().await;
        let sealed = self.db.user_secret(user, SECRET).await?;
        let token = sealed.as_deref().and_then(|s| {
            let t = of.seal.read(user, s).and_then(|t| Token::new(&t));
            if t.is_none() {
                log::warn!(
                    "a Hugging Face token was kept with another key; its owner has to connect again"
                );
            }
            t
        });
        let held = all.entry(user).or_default();
        *held.locked() = token;
        Ok(held.clone())
    }

    /// Whether `user`'s own account can read the dataset `repo`.
    async fn may_read(&self, user: i64, repo: &str) -> ApiResult<Access> {
        let of = self.own_accounts()?;
        let key = (user, repo.to_owned());
        if let Some((a, at)) = of.said.get(&key).await
            && a != Access::Granted
            && at.elapsed() > NO_LASTS
        {
            of.said.invalidate(&key).await;
        }
        let ask = async {
            let held = self.held(of, user).await?;
            let token = held.locked().clone();
            let repo = repo.to_owned();
            let access = tokio::task::spawn_blocking(move || match token {
                None => Access::NoToken,
                Some(t) => hf::check_access(&repo, Some(&t)),
            })
            .await
            .map_err(ApiError::internal)?;
            Ok::<_, ApiError>((access, Instant::now()))
        };
        // Tiles come by the dozen: they wait for one answer.
        let (access, _) = of.said.try_get_with(key, ask).await.map_err(|e| ApiError {
            code: e.code,
            ..ApiError::new(e.status, e.message.clone())
        })?;
        Ok(access)
    }

    /// Whether `user` may see the pixels of `uri`: an error for a slide their
    /// own account cannot read. Any other slide is not this rule's to refuse.
    pub(crate) async fn check_personal(&self, user: &User, uri: &str) -> ApiResult<()> {
        if !patina_slide::is_account_url(uri) {
            return Ok(());
        }
        match self.may_read(user.id, &repo_of(uri)?).await? {
            Access::Granted => Ok(()),
            why => Err(no_access(&why)),
        }
    }

    /// The pixels of `uri` for `user`, who may see a project that has it.
    pub(crate) async fn open_for(
        &self,
        user: &User,
        uri: String,
    ) -> ApiResult<(String, Arc<dyn TileSource>)> {
        if !patina_slide::is_account_url(&uri) {
            return open_cached(self, uri).await;
        }
        self.check_personal(user, &uri).await?;
        let of = self.own_accounts()?;
        let held = of.held.lock().await.get(&user.id).cloned();
        let held = held.ok_or_else(|| no_access(&Access::NoToken))?;
        // Disconnected while the question was on its way.
        if held.locked().is_none() {
            return Err(no_access(&Access::NoToken));
        }
        // Each person's own, read with their own token.
        let key = format!("{uri} for {}", user.id);
        if let Some(s) = self.sources.get(&key) {
            return Ok((uri, s));
        }
        let u = uri.clone();
        let source = tokio::task::spawn_blocking(move || {
            patina_slide::open_as(&u, Arc::new(move || held.locked().clone()))
        })
        .await
        .map_err(ApiError::internal)??;
        self.sources.insert(key, source.clone());
        Ok((uri, source))
    }

    /// [`Server::known_info`] for `user`, who has to have access themselves.
    pub(crate) async fn info_for(&self, user: &User, uri: &str) -> Result<SlideInfo, String> {
        if !patina_slide::is_account_url(uri) {
            return self.known_info(uri).await;
        }
        let of = self.check_personal(user, uri).await;
        of.map_err(|e| e.message)?;
        if let Ok(info) = self.known_info(uri).await {
            return Ok(info);
        }
        let (_, source) = self
            .open_for(user, uri.to_owned())
            .await
            .map_err(|e| e.message)?;
        let info = source.info().clone();
        if let Ok(j) = serde_json::to_string(&info) {
            let _ = self.db.set_image_info(uri, &j).await;
        }
        Ok(info)
    }

    /// A small picture kept in memory for those with access.
    pub(crate) fn personal_thumb(&self, uri: &str) -> Option<Arc<Vec<u8>>> {
        self.personal.as_ref()?.thumbs.get(uri)
    }

    pub(crate) fn keep_personal_thumb(&self, uri: &str, png: &[u8]) {
        if let Some(of) = &self.personal {
            of.thumbs.insert(uri.to_owned(), Arc::new(png.to_vec()));
        }
    }
}

/// Refuse to work on a slide for the whole project when only some of its
/// people may see it.
pub(crate) fn not_for_everyone(uri: &str) -> ApiResult<()> {
    crate::server::not_personal(uri).map_err(ApiError::forbidden)
}

// ---- the person's account ----

/// A dataset that needs the person's own account.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct DatasetAccess {
    /// `owner/name` on Hugging Face.
    repo: String,
    /// Where its terms are read and accepted.
    page: String,
    /// `granted`, `no-token`, `bad-token`, `token-too-narrow`, `needs-terms`,
    /// `waiting`, `refused`, `not-found` or `unknown`.
    access: String,
    /// The same for people.
    message: String,
}

/// The person's Hugging Face account, as this server has it.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Account {
    /// Whether this server takes slides that need one.
    enabled: bool,
    connected: bool,
    /// The account's name; absent when none is connected or Hugging Face
    /// did not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// Where to make a token that allows only what Patina needs.
    token_page: String,
    /// With `project`: the datasets among its slides that need an account.
    datasets: Vec<DatasetAccess>,
}

#[derive(Deserialize)]
pub(crate) struct AccountQuery {
    #[serde(default)]
    project: Option<String>,
    /// Ask Hugging Face again rather than go by its last answer.
    #[serde(default)]
    again: bool,
}

async fn account(st: &Server, user: &User, q: &AccountQuery) -> ApiResult<Account> {
    let mut out = Account {
        enabled: st.personal.is_some(),
        connected: false,
        name: None,
        token_page: hf::NEW_TOKEN_PAGE.into(),
        datasets: Vec::new(),
    };
    let Some(of) = &st.personal else {
        return Ok(out);
    };
    if q.again {
        of.forget(user.id).await;
    }
    let mut repos = BTreeSet::new();
    if let Some(p) = &q.project {
        let (_, _, h) = st.visible(user, p).await?;
        for s in h.store.list_slides(&p_id(&h)).await? {
            if patina_slide::is_account_url(&s.uri) {
                repos.insert(repo_of(&s.uri)?);
            }
        }
        if repos.is_empty() {
            // Nothing to ask Hugging Face: every project's page calls this.
            out.connected = st.db.user_secret(user.id, SECRET).await?.is_some();
            return Ok(out);
        }
    }
    for repo in repos {
        let a = st.may_read(user.id, &repo).await?;
        out.datasets.push(DatasetAccess {
            page: hf::dataset_page(&repo),
            repo,
            access: a.key().into(),
            message: match a {
                Access::Granted => a.message(),
                a => no_access(&a).message,
            },
        });
    }
    let token = st.held(of, user.id).await?.locked().clone();
    out.connected = token.is_some();
    if let Some(t) = token {
        out.name = tokio::task::spawn_blocking(move || hf::who(&t).ok())
            .await
            .map_err(ApiError::internal)?;
    }
    Ok(out)
}

/// The caller's Hugging Face account. Never the token.
#[utoipa::path(
    get,
    path = "/api/v1/me/hugging-face",
    tag = "users",
    summary = "Your Hugging Face account on this server, and which of a project's datasets it can read",
    params(("project" = Option<String>, Query, description = "Also say which datasets among this project's slides need an account, and whether yours can read them"), ("again" = Option<bool>, Query, description = "Ask Hugging Face again, rather than go by its answer of the last few minutes")),
    responses((status = 200, body = Account), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project", body = ErrorBody))
)]
pub(crate) async fn get_account(
    State(st): St,
    c: Caller,
    Query(q): Query<AccountQuery>,
) -> ApiResult<Json<Account>> {
    Ok(Json(account(&st, &c.user, &q).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Connect {
    /// An access token, made on Hugging Face, that may read public gated
    /// repositories.
    token: String,
}

fn by_a_person(headers: &HeaderMap) -> ApiResult<()> {
    if headers.contains_key(AGENT_HEADER) {
        return Err(ApiError::forbidden(
            "only a person connects or disconnects their account, in Patina itself",
        ));
    }
    Ok(())
}

/// Connect the caller's account.
#[utoipa::path(
    put,
    path = "/api/v1/me/hugging-face",
    tag = "users",
    summary = "Connect your own Hugging Face account, to see slides whose publisher asks each reader to accept terms",
    description = "The server keeps the token encrypted, uses it for you alone, and never sends it back.",
    request_body = Connect,
    responses((status = 200, body = Account), (status = 400, description = "Hugging Face does not accept the token", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not on this server, or asked by an agent", body = ErrorBody))
)]
pub(crate) async fn connect(
    State(st): St,
    c: Caller,
    headers: HeaderMap,
    Json(b): Json<Connect>,
) -> ApiResult<Json<Account>> {
    by_a_person(&headers)?;
    let of = st.own_accounts()?;
    let token = Token::new(&b.token).ok_or_else(|| ApiError::bad("That is not a token"))?;
    let t = token.clone();
    let name = tokio::task::spawn_blocking(move || hf::who(&t))
        .await
        .map_err(ApiError::internal)?
        .map_err(|why| match why {
            Access::Unknown(_) => no_access(&why),
            why => ApiError::bad(why.message()),
        })?;
    let sealed = of
        .seal
        .seal(c.user.id, token.secret())
        .map_err(ApiError::internal)?;
    {
        let mut all = of.held.lock().await;
        st.db
            .set_user_secret(c.user.id, SECRET, Some(&sealed))
            .await?;
        *all.entry(c.user.id).or_default().locked() = Some(token);
    }
    of.forget(c.user.id).await;
    st.audit_as(&c.user, "hugging_face_connect", serde_json::json!({}))
        .await;
    Ok(Json(Account {
        enabled: true,
        connected: true,
        name: Some(name),
        token_page: hf::NEW_TOKEN_PAGE.into(),
        datasets: Vec::new(),
    }))
}

/// Forget the caller's token.
#[utoipa::path(
    delete,
    path = "/api/v1/me/hugging-face",
    tag = "users",
    summary = "Disconnect your Hugging Face account: the server deletes the token",
    responses((status = 204, description = "Done"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not on this server, or asked by an agent", body = ErrorBody))
)]
pub(crate) async fn disconnect(
    State(st): St,
    c: Caller,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    by_a_person(&headers)?;
    let of = st.own_accounts()?;
    {
        let mut all = of.held.lock().await;
        st.db.set_user_secret(c.user.id, SECRET, None).await?;
        *all.entry(c.user.id).or_default().locked() = None;
    }
    of.forget(c.user.id).await;
    st.audit_as(&c.user, "hugging_face_disconnect", serde_json::json!({}))
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_token_opens_with_its_key_for_its_owner_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("k");
        let seal = Seal::open(&file, true).unwrap();
        let kept = seal.seal(1, "hf_secret").unwrap();
        assert!(!kept.contains("secret"));
        assert_ne!(kept, seal.seal(1, "hf_secret").unwrap());
        assert_eq!(seal.read(1, &kept).as_deref(), Some("hf_secret"));
        assert_eq!(seal.read(2, &kept), None);
        // After a restart.
        let again = Seal::open(&file, true).unwrap();
        assert_eq!(again.read(1, &kept).as_deref(), Some("hf_secret"));
        let other = Seal::open(&dir.path().join("other"), true).unwrap();
        assert_eq!(other.read(1, &kept), None);
        assert_eq!(seal.read(1, "x"), None);
        std::fs::write(&file, "short").unwrap();
        assert!(Seal::open(&file, true).is_err());
        assert!(Seal::open(&dir.path().join("none"), false).is_err());
    }
}
