//! What the server asks of its database: accounts, groups, sign-in tokens,
//! where projects are, annotation history, reviews, figures and the audit
//! log, as one storage interface.
//!
//! Everything goes through [`Records`], so the server does not know which
//! database it runs on. Today there is one, SQLite ([`crate::db::SqliteDb`]).
//! Another is a type with the same methods that passes the same tests
//! (`tests/records.rs`), chosen in [`Db::open`].
//!
//! What a database has to keep to, whatever it is:
//!
//! - **Each method happens whole or not at all**, also when two copies of
//!   the server call it at once.
//! - **A method that takes a revision or says "refused if" decides that in
//!   the database**, never by reading first and writing after.
//! - **Logins and group names ignore upper and lower case** when compared,
//!   and keep the case they were given.
//! - **Removing something removes what hangs on it**, as each method says.
//! - **The audit log only grows.**
//! - Times are RFC 3339 in UTC, set here and not by the caller, unless a
//!   method takes one.
//!
//! Three more kinds of data are interfaces of their own, because each may be
//! kept apart from the rest: the projects' contents ([`ProjectContents`]:
//! slides, datasets, annotations), the job list ([`JobRecords`]) and the
//! access log ([`AccessRecords`]).

use std::collections::HashMap;
use std::ops::Deref;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use patina_core::study::{Read, ReadSummary, Study};
use patina_core::work::{Assignment, Workflow};
use patina_core::{GroupRole, PermissionLevel, ProjectStore, Result, RevisionInfo};

use crate::access_log::{AccessEntry, Filter};
use crate::db::*;
use crate::job_db::JobRow;

/// The whole interface. A type that has every part has this one too.
pub trait Records:
    Accounts
    + AiRecords
    + DicomRecords
    + FigureRecords
    + FindingRecords
    + GuestRecords
    + ImageRecords
    + NewsRecords
    + ReadingRecords
    + ShareRecords
    + StudyRecords
    + ViewRecords
    + WorkflowRecords
{
}

impl<T> Records for T where
    T: Accounts
        + AiRecords
        + DicomRecords
        + FigureRecords
        + FindingRecords
        + GuestRecords
        + ImageRecords
        + NewsRecords
        + ReadingRecords
        + ShareRecords
        + StudyRecords
        + ViewRecords
        + WorkflowRecords
{
}

/// The server's database, whichever one it is. Cheap to clone.
#[derive(Clone)]
pub struct Db(Arc<dyn Records>);

impl Db {
    pub fn new(records: impl Records + 'static) -> Self {
        Self(Arc::new(records))
    }

    /// Open the database of the data folder `dir`, creating it if needed.
    pub fn open(dir: &Path) -> Result<Self> {
        Ok(Self::new(SqliteDb::open(dir)?))
    }

    /// An empty database that is gone when dropped, for tests.
    pub fn in_memory() -> Result<Self> {
        Ok(Self::new(SqliteDb::in_memory()?))
    }
}

impl Deref for Db {
    type Target = dyn Records;

    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}

/// People, groups, sign-in tokens, projects, annotation history and the audit log.
#[async_trait]
pub trait Accounts: Send + Sync {
    // ---- users ----

    async fn user_count(&self) -> Result<i64>;

    async fn create_user(
        &self,
        login: &str,
        display_name: &str,
        password_hash: Option<&str>,
        admin: bool,
    ) -> Result<User>;

    async fn user_by_id(&self, id: i64) -> Result<User>;

    async fn user_by_login(&self, login: &str) -> Result<User>;

    async fn list_users(&self) -> Result<Vec<User>>;

    async fn password_hash(&self, login: &str) -> Result<Option<(User, Option<String>)>>;

    /// Change a password and end every sign-in of the account but `keep`
    /// (a token hash).
    async fn set_password_hash(&self, user: i64, hash: &str, keep: Option<&str>) -> Result<()>;

    /// End the sign-ins that would never end by themselves; how many.
    async fn end_endless_tokens(&self) -> Result<usize>;

    async fn set_disabled(&self, user: i64, disabled: bool) -> Result<()>;

    // ---- single sign-on ----

    /// The user signed in through `issuer` as `subject`, if any.
    async fn user_by_oidc(&self, issuer: &str, subject: &str) -> Result<Option<User>>;

    /// Is this login taken?
    async fn login_exists(&self, login: &str) -> Result<bool>;

    /// Tie a user to a single sign-on identity. Refused if another user
    /// already has it.
    async fn link_oidc(&self, user: i64, issuer: &str, subject: &str) -> Result<()>;

    async fn set_display_name(&self, user: i64, name: &str) -> Result<()>;

    /// Who made the user an administrator: `None` by hand (or not an
    /// administrator), `Some(provider)` through that provider's mapping.
    async fn admin_managed_by(&self, user: i64) -> Result<Option<String>>;

    /// Make the user an administrator or not, recording which provider's
    /// mapping did it (`None`: by hand).
    async fn set_admin(&self, user: i64, admin: bool, managed_by: Option<&str>) -> Result<()>;

    /// The membership's role and whether a provider manages it.
    async fn membership(
        &self,
        group: i64,
        user: i64,
    ) -> Result<Option<(GroupRole, Option<String>)>>;

    /// Add or change a membership on behalf of a provider's mapping.
    async fn set_managed_member(
        &self,
        group: i64,
        user: i64,
        role: GroupRole,
        provider: &str,
    ) -> Result<()>;

    /// The groups whose membership `provider` manages for `user`.
    async fn managed_groups(&self, user: i64, provider: &str) -> Result<Vec<i64>>;

    // ---- tokens ----

    async fn add_token(&self, user: i64, hash: &str, name: &str) -> Result<()>;

    /// A token that ends at `expires_at` (RFC 3339), or after `idle_secs`
    /// unused, such as a browser session.
    async fn add_session(
        &self,
        user: i64,
        hash: &str,
        name: &str,
        expires_at: Option<&str>,
        idle_secs: Option<u64>,
    ) -> Result<()>;

    /// Whether a token with this hash was ever issued and not yet removed,
    /// expired or not: tells a wrong token from an expired one.
    async fn token_known(&self, hash: &str) -> Result<bool>;

    /// The user a token hash belongs to, if the token is valid. Records that
    /// the token was used.
    async fn user_for_token(&self, hash: &str) -> Result<Option<User>>;

    async fn revoke_token(&self, hash: &str) -> Result<()>;

    // ---- groups ----

    async fn create_group(
        &self,
        name: &str,
        description: &str,
        level: PermissionLevel,
    ) -> Result<Group>;

    async fn group(&self, id: i64) -> Result<Group>;

    async fn group_by_name(&self, name: &str) -> Result<Group>;

    async fn list_groups(&self) -> Result<Vec<Group>>;

    async fn update_group(
        &self,
        id: i64,
        name: Option<&str>,
        description: Option<&str>,
        level: Option<PermissionLevel>,
    ) -> Result<Group>;

    async fn set_member(&self, group: i64, user: i64, role: GroupRole) -> Result<()>;

    async fn remove_member(&self, group: i64, user: i64) -> Result<bool>;

    async fn members(&self, group: i64) -> Result<Vec<Member>>;

    async fn memberships(&self, user: i64) -> Result<Vec<Membership>>;

    async fn role(&self, group: i64, user: i64) -> Result<Option<GroupRole>>;

    // ---- projects ----

    async fn add_project(&self, uuid: &str, group: i64, owner: i64, file: &str) -> Result<()>;

    /// When `user` accepted `version` of the terms of use, if they have.
    async fn terms_accepted(&self, user: i64, version: &str) -> Result<Option<String>>;

    /// `user` accepts `version` of the terms of use now. Returns when (the
    /// first time, if they had already).
    async fn accept_terms(&self, user: i64, version: &str) -> Result<String>;

    /// `user` opened `slide` of `project` now. Keeps the newest
    /// [`RECENT_KEPT`] per person.
    async fn record_open(&self, user: i64, project: &str, slide: &str) -> Result<()>;

    /// `(project, slide, at)` that `user` opened, newest first.
    async fn recent_opens(&self, user: i64) -> Result<Vec<(String, String, String)>>;

    async fn remove_project(&self, uuid: &str) -> Result<()>;

    async fn move_project(&self, uuid: &str, group: i64) -> Result<()>;

    async fn project(&self, uuid: &str) -> Result<Option<ProjectRow>>;

    async fn projects(&self) -> Result<Vec<ProjectRow>>;

    // ---- annotation history ----

    #[allow(clippy::too_many_arguments)]
    async fn add_revision(
        &self,
        project: &str,
        slide: &str,
        revision: u64,
        saved_by: &str,
        via: Option<&str>,
        features: usize,
        geojson: &str,
    ) -> Result<()>;

    /// Keep only the newest `keep` saved versions of a slide's annotations.
    async fn prune_revisions(&self, project: &str, slide: &str, keep: usize) -> Result<()>;

    async fn revisions(&self, project: &str, slide: &str) -> Result<Vec<RevisionInfo>>;

    async fn revision(&self, project: &str, slide: &str, revision: u64) -> Result<Option<String>>;

    // ---- slide flags ----

    /// A slide's PHI status: its image's, once the slide is linked to one
    /// (`image_db`), else what was recorded for the slide; `unknown` until
    /// someone sets it.
    async fn phi(&self, project: &str, slide: &str) -> Result<String>;

    /// Every PHI status recorded in a project, by slide id. Slides with no
    /// row are `unknown`.
    async fn phi_states(&self, project: &str) -> Result<HashMap<String, PhiFlag>>;

    /// Set slides' PHI status, returning each slide's previous state. A
    /// slide linked to an image sets the image's status, which every
    /// project using that image shares.
    async fn set_phi(
        &self,
        project: &str,
        slides: &[String],
        state: &str,
        by: &str,
    ) -> Result<Vec<String>>;

    // ---- audit ----

    async fn audit(
        &self,
        actor: &str,
        action: &str,
        project: Option<&str>,
        target: Option<&str>,
        detail: serde_json::Value,
    ) -> Result<()>;

    /// Entries after `id`, oldest first, for copying the log elsewhere.
    async fn audit_after(&self, id: i64, limit: usize) -> Result<Vec<AuditEntry>>;

    /// Newest first. `project` narrows to one project; `before` pages back.
    async fn audit_log(
        &self,
        project: Option<&str>,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<AuditEntry>>;
}

/// AI connections approved for patient data, and their tokens.
#[async_trait]
pub trait AiRecords: Send + Sync {
    async fn add_ai_connection(&self, c: &NewAiConnection, by: &str) -> Result<AiConnection>;

    async fn ai_connection(&self, id: i64) -> Result<AiConnection>;

    /// Every connection ever approved, newest first, with its tokens.
    async fn ai_connections(&self) -> Result<Vec<AiConnection>>;

    /// End an approval: its tokens stop working at once.
    async fn end_ai_connection(&self, id: i64, by: &str) -> Result<()>;

    /// A token with which this connection acts for `user`.
    async fn add_ai_token(
        &self,
        connection: i64,
        user: i64,
        hash: &str,
        name: &str,
        expires_at: &str,
    ) -> Result<()>;

    /// The connection a token belongs to, and whether it is still approved.
    async fn ai_of_token(&self, hash: &str) -> Result<Option<(i64, bool)>>;
}

/// Which project holds which DICOM study.
#[async_trait]
pub trait DicomRecords: Send + Sync {
    /// Let `project` store instances of `study`: it may if it already
    /// holds the study, or if no project does (then it holds it from now
    /// on). One transaction, so two projects cannot both claim a new study.
    async fn claim_dicom_study(&self, project: &str, study: &str, login: &str) -> Result<Claim>;

    /// Does `project` hold `study`?
    async fn holds_dicom_study(&self, project: &str, study: &str) -> Result<bool>;

    /// Whether a project other than `project` holds `study`.
    async fn dicom_study_holder_other(&self, project: &str, study: &str) -> Result<bool>;

    /// The studies `project` holds, oldest first.
    async fn dicom_studies(&self, project: &str) -> Result<Vec<String>>;

    /// Let go of every study `project` holds. Returns the studies no
    /// project holds any more, for the caller to delete from the archive.
    async fn release_project_dicom(&self, project: &str) -> Result<Vec<String>>;

    /// Note that `study` came from a public source (`source`, such as
    /// `idc`), so `[dicom] keep_public_studies` may keep its files.
    async fn mark_dicom_public(&self, study: &str, source: &str) -> Result<()>;

    /// Did `study` come from a public source?
    async fn dicom_study_is_public(&self, study: &str) -> Result<bool>;

    /// Forget that `study` came from a public source: its files are gone.
    async fn forget_dicom_public(&self, study: &str) -> Result<()>;

    /// Take `study` out of `project`. Returns whether any project still
    /// holds it, so the caller knows when to delete it from the archive.
    async fn release_dicom_study(&self, project: &str, study: &str) -> Result<bool>;
}

/// Figures made from a project's slides.
#[async_trait]
pub trait FigureRecords: Send + Sync {
    async fn insert_figure(
        &self,
        id: &str,
        project: &str,
        name: &str,
        owner: &str,
        definition: &str,
    ) -> Result<()>;

    /// Replace a figure if it is still at `revision`; returns the new
    /// revision, or `None` when someone changed it first.
    async fn update_figure(
        &self,
        id: &str,
        revision: u64,
        name: &str,
        definition: &str,
    ) -> Result<Option<u64>>;

    async fn figure(&self, project: &str, id: &str) -> Result<Option<FigureRow>>;

    /// The project's figures, oldest first.
    async fn figures(&self, project: &str) -> Result<Vec<FigureRow>>;

    async fn delete_figure(&self, id: &str) -> Result<()>;

    /// Remove a deleted project's figures.
    async fn delete_project_figures(&self, project: &str) -> Result<()>;
}

/// Findings shared by the slides and scans of a case.
#[async_trait]
pub trait FindingRecords: Send + Sync {
    async fn insert_finding(&self, id: &str, project: &str, owner: &str, body: &str) -> Result<()>;

    /// Replace a finding if it is still at `revision`; false when someone
    /// changed it first.
    async fn update_finding(&self, id: &str, revision: u64, body: &str) -> Result<bool>;

    async fn finding(&self, project: &str, id: &str) -> Result<Option<FindingRow>>;

    /// The project's findings, oldest first.
    async fn findings(&self, project: &str) -> Result<Vec<FindingRow>>;

    async fn delete_finding(&self, id: &str) -> Result<()>;

    /// Remove a deleted project's findings.
    async fn delete_project_findings(&self, project: &str) -> Result<()>;
}

/// One record per image file, however many projects show it.
#[async_trait]
pub trait ImageRecords: Send + Sync {
    /// True when this start created the image tables, so projects made
    /// before them still need linking.
    async fn images_are_new(&self) -> bool;

    /// Make a project's links match its slides: `(slide id, uri)` for every
    /// slide it holds now. Links to slides it no longer holds go.
    async fn sync_image_links(&self, project: &str, slides: &[(String, String)]) -> Result<()>;

    /// Link slides just added to a project, leaving its other links alone:
    /// unlike [`Self::sync_image_links`], no slower in a large project.
    async fn link_images(&self, project: &str, slides: &[(String, String)]) -> Result<()>;

    /// The image for a URI, if the server has one.
    async fn image_by_uri(&self, uri: &str) -> Result<Option<ImageRow>>;

    async fn image(&self, id: &str) -> Result<Option<ImageRow>>;

    /// Keep an image's info (JSON) once the server has opened it.
    async fn set_image_info(&self, uri: &str, info: &str) -> Result<()>;

    /// The image each of a project's slides links to, by slide id.
    async fn image_links(&self, project: &str) -> Result<HashMap<String, String>>;

    /// The image one project slide links to.
    async fn image_of(&self, project: &str, slide: &str) -> Result<Option<String>>;

    /// Every `(project, slide)` that links to an image.
    async fn image_users(&self, image: &str) -> Result<Vec<(String, String)>>;
}

/// Guests, personal groups and the limits on a public server.
#[async_trait]
pub trait GuestRecords: Send + Sync {
    /// Record that `user` is a guest.
    async fn add_guest(&self, user: i64) -> Result<()>;

    async fn is_guest(&self, user: i64) -> Result<bool>;

    /// Guests still enabled whose every sign-in has ended (expired, or
    /// signed out) and who were made before `before`.
    async fn finished_guests(&self, before: &str) -> Result<Vec<i64>>;

    /// Note that someone used `project` now.
    async fn touch_project(&self, project: &str) -> Result<()>;

    /// When `project` was last used (or made, if never since).
    async fn last_activity(&self, project: &str) -> Result<Option<String>>;

    /// Projects in personal groups last used before `cutoff` (RFC 3339).
    async fn idle_personal_projects(&self, cutoff: &str) -> Result<Vec<String>>;

    /// Whether `group` is someone's own.
    async fn is_personal_group(&self, group: i64) -> Result<bool>;

    /// The person's own group, if they have one.
    async fn personal_group(&self, user: i64) -> Result<Option<Group>>;

    /// Record `group` as `user`'s own.
    async fn set_personal_group(&self, group: i64, user: i64) -> Result<()>;

    /// Projects `login` owns.
    async fn owned_projects(&self, owner_id: i64) -> Result<usize>;

    /// Record the size of `login`'s annotations on one slide, and return
    /// their total on the whole server.
    async fn set_annotation_usage(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        bytes: u64,
    ) -> Result<u64>;

    /// `login`'s annotations on the whole server, leaving out one slide.
    async fn annotation_usage_except(&self, login: &str, project: &str, slide: &str)
    -> Result<u64>;
}

/// Who projects are shared with besides their groups, and who asked to be.
#[async_trait]
pub trait ShareRecords: Send + Sync {
    /// Share `project` with a person or a group at `level`, in place of the
    /// level they had or the request they made.
    async fn set_share(
        &self,
        project: &str,
        to: ShareTo,
        level: PermissionLevel,
        by: &str,
    ) -> Result<()>;

    /// Record that `user` asks for access. False when they asked before or
    /// have it.
    async fn ask_access(&self, project: &str, user: i64) -> Result<bool>;

    /// Stop sharing, or drop a request; whether there was one.
    async fn remove_share(&self, project: &str, to: ShareTo) -> Result<bool>;

    /// Everyone a project is shared with and every request, oldest first.
    async fn shares(&self, project: &str) -> Result<Vec<ShareRow>>;

    /// The highest level `project` is shared at with `user`, by name or
    /// through a group they are in.
    async fn shared_level(&self, project: &str, user: i64) -> Result<Option<PermissionLevel>>;

    /// How many requests each project has open; projects with none are left
    /// out.
    async fn access_requests(&self) -> Result<HashMap<String, usize>>;
}

/// Who changed what on each slide, and when each person last had it open.
#[async_trait]
pub trait NewsRecords: Send + Sync {
    /// `user`, or an agent acting for them, changed something on a slide now.
    async fn slide_changed(
        &self,
        project: &str,
        slide: &str,
        user: i64,
        what: Changed,
    ) -> Result<()>;

    /// `user` opened a slide now. Returns when they last had it open
    /// before; `None` the first time.
    async fn slide_opened(&self, user: i64, project: &str, slide: &str) -> Result<Option<String>>;

    /// `user` has a slide they opened no longer in front of them.
    async fn slide_left(&self, user: i64, project: &str, slide: &str) -> Result<()>;

    /// By project, others' changes since `user` last had each slide open,
    /// the latest first; only in projects where they have opened a slide.
    async fn news(&self, user: i64) -> Result<HashMap<String, Vec<NewsRow>>>;
}

/// Projects read independently, and who has finished which slide.
#[async_trait]
pub trait ReadingRecords: Send + Sync {
    /// Since when a project is read independently; `None` when it isn't.
    async fn independent(&self, project: &str) -> Result<Option<Independent>>;

    /// Turn it on, by `by`, from now unless it is on already; or off, which
    /// forgets who finished what.
    async fn set_independent(&self, project: &str, by: Option<&str>) -> Result<()>;

    /// `user` finished a slide now. False when they had before.
    async fn finish_reading(&self, project: &str, slide: &str, user: i64) -> Result<bool>;

    /// Who finished a slide, or each slide of the project, oldest first.
    async fn finished_reading(&self, project: &str, slide: Option<&str>) -> Result<Vec<DoneRow>>;
}

/// Reader studies and their reads.
#[async_trait]
pub trait StudyRecords: Send + Sync {
    async fn save_study(&self, s: &Study) -> Result<()>;

    async fn study(&self, id: &str) -> Result<Option<Study>>;

    async fn studies(&self) -> Result<Vec<Study>>;

    async fn delete_study(&self, id: &str) -> Result<()>;

    async fn study_read(
        &self,
        study: &str,
        reader: &str,
        arm: &str,
        case: &str,
        seeded: bool,
    ) -> Result<Option<Read>>;

    /// Store a read. A read that was already submitted is copied to the
    /// revision table first, so nothing submitted is ever lost.
    async fn put_study_read(&self, study: &str, r: &Read) -> Result<()>;

    /// Every read of a study, AI and reference reads included.
    async fn study_reads(&self, study: &str) -> Result<Vec<Read>>;

    async fn study_read_summaries(&self, study: &str) -> Result<Vec<ReadSummary>>;
}

/// Which parts of a slide were looked at.
#[async_trait]
pub trait ViewRecords: Send + Sync {
    /// Record a view; `at` is set here.
    async fn add_view(&self, project: &str, slide: &str, v: &ViewRow) -> Result<()>;

    /// Every view of a slide, oldest first.
    async fn views(&self, project: &str, slide: &str) -> Result<Vec<ViewRow>>;
}

/// Review workflows and who has which case.
#[async_trait]
pub trait WorkflowRecords: Send + Sync {
    async fn save_workflow(&self, w: &Workflow) -> Result<()>;

    async fn workflow(&self, id: &str) -> Result<Option<Workflow>>;

    /// The project's workflows, oldest first.
    async fn workflows(&self, project: &str) -> Result<Vec<Workflow>>;

    /// Workflows with a case assigned to `login`, whose second checks may
    /// fall to them, or (other than PHI review) that name them a reviewer,
    /// oldest first.
    async fn workflows_for(&self, login: &str) -> Result<Vec<Workflow>>;

    async fn delete_workflow(&self, id: &str) -> Result<()>;

    /// Remove a deleted project's workflows.
    async fn delete_project_workflows(&self, project: &str) -> Result<()>;

    async fn assignments(&self, workflow: &str) -> Result<Vec<Assignment>>;

    /// Give `cases` to `assignee`, or take them back from whoever has them
    /// when `assignee` is `None`. Returns how many rows changed.
    async fn assign(
        &self,
        workflow: &str,
        cases: &[String],
        assignee: Option<&str>,
        by: &str,
    ) -> Result<usize>;
}

/// The job list, so that it outlives a restart. The server works from a copy
/// in memory and writes each change here. Several servers on one list use
/// [`SharedJobs`] instead, for all but removing jobs.
#[async_trait]
pub trait JobRecords: Send + Sync {
    async fn add_job(&self, job: &JobRow) -> Result<()>;

    /// Keep how far a job got and how it ended. What it is (`spec`, `seq`,
    /// `created`) stays as added. A job that was removed stays removed, and
    /// one that is done, failed or cancelled stays as it ended.
    async fn save_job(&self, job: &JobRow) -> Result<()>;

    async fn remove_jobs(&self, ids: &[String]) -> Result<()>;

    /// Remove all finished jobs but the `keep` newest.
    async fn forget_finished_jobs(&self, keep: usize) -> Result<()>;

    /// Every job, oldest first.
    async fn jobs(&self) -> Result<Vec<JobRow>>;

    /// The list as several servers share it, if they may.
    fn shared(&self) -> Option<Arc<dyn SharedJobs>> {
        None
    }
}

/// A job on a list that several servers share.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SharedJob {
    pub row: JobRow,
    /// Goes up by one with every change.
    pub version: u64,
    /// The server that runs it, for a job no worker does.
    pub server: Option<String>,
    /// When the server or worker that has it loses it unless it reports, in
    /// milliseconds since 1970.
    pub lease: Option<i64>,
}

/// The job list of several servers. Each change says which version of the job
/// it rests on, so of two servers that give one job away only one does.
#[async_trait]
pub trait SharedJobs: Send + Sync {
    /// A number for a new job, above every one before.
    async fn new_number(&self) -> Result<u64>;

    /// Add a job, as version 1.
    async fn add(&self, job: &SharedJob) -> Result<()>;

    /// Change a job that is still at `job.version`, which makes it the next
    /// one. False, and no change, if it is not or was removed.
    async fn change(&self, job: &SharedJob) -> Result<bool>;

    async fn job(&self, id: &str) -> Result<Option<SharedJob>>;

    /// Every job that has not finished, and those that finished since `ms`
    /// (milliseconds since 1970), oldest first.
    async fn since(&self, ms: i64) -> Result<Vec<SharedJob>>;
}

/// The access log: who looked at what. It only grows, and there is no way
/// here to change or remove an entry.
#[async_trait]
pub trait AccessRecords: Send + Sync {
    /// Write an entry and return it with its id, time and hash, which are
    /// set here. Ids go up by one from 1, and each entry's hash is
    /// [`AccessEntry::hash_after`] the one before it, also when several
    /// copies of the server write at once.
    async fn append(&self, entry: AccessEntry) -> Result<AccessEntry>;

    /// Matching entries, newest first.
    async fn newest(&self, f: &Filter, limit: usize) -> Result<Vec<AccessEntry>>;

    /// Matching entries with an id above `id`, oldest first.
    async fn after(&self, f: &Filter, id: i64, limit: usize) -> Result<Vec<AccessEntry>>;

    /// The last entry of `log` (`access` or `audit`) copied to
    /// `[access_log] export_dir`, 0 for none.
    async fn shipped(&self, log: &str) -> Result<i64>;

    async fn set_shipped(&self, log: &str, id: i64) -> Result<()>;
}

/// What [`ProjectContents::create`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewProject {
    /// The project's id.
    pub id: String,
    /// Where its contents are, for [`ProjectContents::open`]. The accounts
    /// database keeps it with the project ([`Accounts::add_project`]).
    pub place: String,
}

/// Where the contents of projects are kept. What can be done with one
/// project's is [`ProjectStore`], which the desktop app uses too.
///
/// A slide's, dataset's or registration's id is a string this gives out; only
/// it knows what the string means.
#[async_trait]
pub trait ProjectContents: Send + Sync {
    /// Make an empty project. `id`, when the caller chooses it, is a
    /// lower-case UUID that no project has yet.
    async fn create(
        &self,
        id: Option<&str>,
        name: &str,
        description: &str,
        by: &str,
    ) -> Result<NewProject>;

    /// The contents at `place`, for the person `by`: changes made through
    /// what this returns are recorded as theirs, whoever else is changing
    /// the project. Cheap enough to call for each request.
    async fn open(&self, place: &str, by: &str) -> Result<Arc<dyn ProjectStore>>;

    /// Set a deleted project's contents aside, where an administrator can
    /// still get at them.
    async fn trash(&self, place: &str) -> Result<()>;
}
