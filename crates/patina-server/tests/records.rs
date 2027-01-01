//! What every database behind `patina_server::records` must do.
//!
//! Each function below takes something empty (the database, the projects'
//! contents, the job list or the access log) and knows nothing else about it.
//! A new database gets all of them by adding a module at the end of this file,
//! and may be offered as a setting only when all of them pass. The projects'
//! contents have a macro of their own, because a database may gain them later.

use std::sync::Arc;

use patina_core::notes::{Author, NoteSet, Op, Post};
use patina_core::project::{
    CheckPoints, DisplaySettings, NewSlide, RegistrationRecord, Restored, SlideId, SlideUpdate,
};
use patina_core::study::{Read, ReadStatus, Study};
use patina_core::work::Workflow;
use patina_core::{GroupRole, PatinaError, PermissionLevel, ProjectStore};
use patina_server::access_db::SqliteAccess;
use patina_server::access_log::{AccessEntry, Filter as AccessFilter};
use patina_server::db::{Claim, Db, Group, NewAiConnection, ShareTo, User, ViewRow, image_id};
use patina_server::job_db::{JobRow, SqliteJobs};
use patina_server::jobs::JobSpec;
use patina_server::project_db::SqliteProjects;
use patina_server::records::{AccessRecords, JobRecords, ProjectContents};
use serde_json::{Value, json};

const PAST: &str = "2000-01-01T00:00:00Z";
const FUTURE: &str = "2999-01-01T00:00:00Z";

async fn person(db: &Db, login: &str) -> User {
    db.create_user(login, login, None, false).await.unwrap()
}

async fn group(db: &Db, name: &str) -> Group {
    db.create_group(name, "", PermissionLevel::ReadAnnotate)
        .await
        .unwrap()
}

/// A project `p1` of alice's in the group `lab`.
async fn project(db: &Db) -> (User, Group) {
    let (u, g) = (person(db, "alice").await, group(db, "lab").await);
    db.add_project("p1", g.id, u.id, "projects/p1.db")
        .await
        .unwrap();
    (u, g)
}

fn is_not_found<T>(r: patina_core::Result<T>) -> bool {
    matches!(r, Err(PatinaError::NotFound(_)))
}

/// Ask for the same thing `n` times at once and return the answers.
async fn at_once<T, F>(n: usize, f: impl Fn(usize) -> F) -> Vec<T>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let start = Arc::new(tokio::sync::Barrier::new(n));
    let all: Vec<_> = (0..n)
        .map(|i| {
            let (f, start) = (f(i), start.clone());
            tokio::spawn(async move {
                start.wait().await;
                f.await
            })
        })
        .collect();
    let mut out = Vec::new();
    for t in all {
        out.push(t.await.unwrap());
    }
    out
}

// ---- people ----

async fn users_are_found_by_id_and_by_login_in_any_case(db: Db) {
    assert_eq!(db.user_count().await.unwrap(), 0);
    let u = db
        .create_user(" Alice ", "Alice A.", Some("hash"), true)
        .await
        .unwrap();
    assert_eq!(
        (u.login.as_str(), u.admin, u.disabled),
        ("Alice", true, false)
    );
    assert_eq!(db.user_by_id(u.id).await.unwrap(), u);
    assert_eq!(db.user_by_login("aLICE").await.unwrap(), u);
    assert!(db.login_exists("ALICE").await.unwrap());
    assert!(!db.login_exists("bob").await.unwrap());
    assert!(is_not_found(db.user_by_login("bob").await));
    assert!(is_not_found(db.user_by_id(u.id + 1).await));
    person(&db, "bob").await;
    person(&db, "Aaron").await;
    let all: Vec<String> = db
        .list_users()
        .await
        .unwrap()
        .into_iter()
        .map(|u| u.login)
        .collect();
    assert_eq!(all, ["Aaron", "Alice", "bob"]);
    assert_eq!(db.user_count().await.unwrap(), 3);
}

async fn a_login_is_taken_once_and_must_be_plain(db: Db) {
    person(&db, "alice").await;
    let e = db.create_user("ALICE", "", None, false).await.unwrap_err();
    assert!(e.to_string().contains("already exists"), "{e}");
    for bad in ["", "bad login", "a/b"] {
        assert!(db.create_user(bad, "", None, false).await.is_err(), "{bad}");
    }
    assert_eq!(db.user_count().await.unwrap(), 1);
}

async fn only_one_of_many_gets_a_new_login(db: Db) {
    let won = at_once(8, |_| {
        let db = db.clone();
        async move { db.create_user("alice", "", None, false).await.is_ok() }
    })
    .await;
    assert_eq!(won.iter().filter(|w| **w).count(), 1);
    assert_eq!(db.user_count().await.unwrap(), 1);
}

async fn a_new_password_ends_the_other_sign_ins(db: Db) {
    let u = person(&db, "alice").await;
    assert_eq!(db.password_hash("alice").await.unwrap().unwrap().1, None);
    assert!(db.password_hash("bob").await.unwrap().is_none());
    db.add_token(u.id, "here", "browser").await.unwrap();
    db.add_token(u.id, "there", "phone").await.unwrap();
    db.set_password_hash(u.id, "new", Some("here"))
        .await
        .unwrap();
    let (who, hash) = db.password_hash("Alice").await.unwrap().unwrap();
    assert_eq!((who.id, hash.as_deref()), (u.id, Some("new")));
    assert!(db.user_for_token("here").await.unwrap().is_some());
    assert!(db.user_for_token("there").await.unwrap().is_none());
}

async fn a_single_sign_on_identity_belongs_to_one_person(db: Db) {
    let (a, b) = (person(&db, "alice").await, person(&db, "bob").await);
    db.link_oidc(a.id, "https://idp", "1").await.unwrap();
    assert!(db.link_oidc(b.id, "https://idp", "1").await.is_err());
    db.link_oidc(b.id, "https://other", "1").await.unwrap();
    let who = db.user_by_oidc("https://idp", "1").await.unwrap();
    assert_eq!(who.unwrap().id, a.id);
    assert!(db.user_by_oidc("https://idp", "2").await.unwrap().is_none());

    db.set_display_name(a.id, "Dr A").await.unwrap();
    db.set_admin(a.id, true, Some("idp")).await.unwrap();
    let a = db.user_by_id(a.id).await.unwrap();
    assert_eq!((a.display_name.as_str(), a.admin), ("Dr A", true));
    let by = db.admin_managed_by(a.id).await.unwrap();
    assert_eq!(by.as_deref(), Some("idp"));
    db.set_admin(a.id, false, None).await.unwrap();
    assert_eq!(db.admin_managed_by(a.id).await.unwrap(), None);
}

// ---- sign-ins ----

async fn a_token_works_until_it_ends(db: Db) {
    let u = person(&db, "alice").await;
    db.add_token(u.id, "forever", "").await.unwrap();
    db.add_session(u.id, "later", "", Some(FUTURE), Some(3600))
        .await
        .unwrap();
    db.add_session(u.id, "over", "", Some(PAST), None)
        .await
        .unwrap();
    db.add_session(u.id, "unused", "", None, Some(0))
        .await
        .unwrap();
    for (hash, works) in [
        ("forever", true),
        ("later", true),
        ("over", false),
        ("unused", false),
    ] {
        let who = db.user_for_token(hash).await.unwrap();
        assert_eq!(who.is_some(), works, "{hash}");
        // An ended token is still told apart from a wrong one.
        assert!(db.token_known(hash).await.unwrap(), "{hash}");
    }
    assert!(!db.token_known("wrong").await.unwrap());
    assert!(db.user_for_token("wrong").await.unwrap().is_none());

    db.set_disabled(u.id, true).await.unwrap();
    assert!(db.user_for_token("later").await.unwrap().is_none());
    db.set_disabled(u.id, false).await.unwrap();

    db.revoke_token("later").await.unwrap();
    assert!(!db.token_known("later").await.unwrap());
    db.end_endless_tokens().await.unwrap();
    assert!(db.user_for_token("forever").await.unwrap().is_none());
}

// ---- groups ----

async fn groups_and_who_is_in_them(db: Db) {
    let (a, b) = (person(&db, "alice").await, person(&db, "bob").await);
    let lab = group(&db, "Lab").await;
    assert_eq!(db.group_by_name("lab").await.unwrap(), lab);
    assert!(
        db.create_group("LAB", "", PermissionLevel::Private)
            .await
            .is_err()
    );
    assert!(is_not_found(db.group_by_name("other").await));
    assert!(is_not_found(db.group(lab.id + 1).await));

    db.set_member(lab.id, a.id, GroupRole::Member)
        .await
        .unwrap();
    db.set_member(lab.id, a.id, GroupRole::Owner).await.unwrap();
    db.set_member(lab.id, b.id, GroupRole::Member)
        .await
        .unwrap();
    assert_eq!(db.role(lab.id, a.id).await.unwrap(), Some(GroupRole::Owner));
    let members = db.members(lab.id).await.unwrap();
    let logins: Vec<&str> = members.iter().map(|m| m.login.as_str()).collect();
    assert_eq!(logins, ["alice", "bob"]);

    let before = group(&db, "a first one").await;
    db.set_member(before.id, a.id, GroupRole::Member)
        .await
        .unwrap();
    let mine = db.memberships(a.id).await.unwrap();
    let names: Vec<&str> = mine.iter().map(|m| m.group.name.as_str()).collect();
    assert_eq!(names, ["a first one", "Lab"]);

    assert!(db.remove_member(lab.id, b.id).await.unwrap());
    assert!(!db.remove_member(lab.id, b.id).await.unwrap());
    assert_eq!(db.role(lab.id, b.id).await.unwrap(), None);

    let g = db
        .update_group(lab.id, None, Some("ours"), Some(PermissionLevel::Private))
        .await
        .unwrap();
    assert_eq!(
        (g.name.as_str(), g.description.as_str(), g.level),
        ("Lab", "ours", PermissionLevel::Private)
    );
    assert_eq!(db.list_groups().await.unwrap().len(), 2);
}

async fn a_provider_manages_only_the_memberships_it_made(db: Db) {
    let u = person(&db, "alice").await;
    let (g, h) = (group(&db, "g").await, group(&db, "h").await);
    db.set_managed_member(g.id, u.id, GroupRole::Member, "idp")
        .await
        .unwrap();
    db.set_member(h.id, u.id, GroupRole::Owner).await.unwrap();
    assert_eq!(db.managed_groups(u.id, "idp").await.unwrap(), [g.id]);
    assert_eq!(
        db.membership(g.id, u.id).await.unwrap(),
        Some((GroupRole::Member, Some("idp".into())))
    );
    // Set by hand, it is no longer the provider's.
    db.set_member(g.id, u.id, GroupRole::Owner).await.unwrap();
    assert!(db.managed_groups(u.id, "idp").await.unwrap().is_empty());
    assert_eq!(
        db.membership(g.id, u.id).await.unwrap(),
        Some((GroupRole::Owner, None))
    );
}

// ---- projects ----

async fn a_removed_project_takes_what_hangs_on_it(db: Db) {
    let (u, g) = project(&db).await;
    let row = db.project("p1").await.unwrap().unwrap();
    assert_eq!((row.owner.as_str(), &row.group), ("alice", &g));
    assert!(db.project("p2").await.unwrap().is_none());
    assert!(
        db.add_project("p1", g.id, u.id, "again").await.is_err(),
        "an id is used once"
    );
    let other = group(&db, "other").await;
    db.move_project("p1", other.id).await.unwrap();
    assert_eq!(db.projects().await.unwrap()[0].group.id, other.id);
    assert_eq!(db.owned_projects(u.id).await.unwrap(), 1);

    db.record_open(u.id, "p1", "s1").await.unwrap();
    db.link_images("p1", &[("s1".into(), "/a.svs".into())])
        .await
        .unwrap();
    db.set_annotation_usage("alice", "p1", "s1", 10)
        .await
        .unwrap();
    db.remove_project("p1").await.unwrap();
    assert!(db.project("p1").await.unwrap().is_none());
    assert!(db.recent_opens(u.id).await.unwrap().is_empty());
    assert!(db.image_links("p1").await.unwrap().is_empty());
    let used = db.annotation_usage_except("alice", "", "").await.unwrap();
    assert_eq!(used, 0);
    // The image itself stays: its PHI status must outlive the project.
    assert!(db.image_by_uri("/a.svs").await.unwrap().is_some());
}

async fn who_finished_reading_which_slide(db: Db) {
    let (alice, _) = project(&db).await;
    let bob = person(&db, "bob").await;
    assert_eq!(db.independent("p1").await.unwrap(), None);
    db.set_independent("p1", Some("alice")).await.unwrap();
    let on = db.independent("p1").await.unwrap().unwrap();
    assert_eq!(on.by, "alice");
    db.set_independent("p1", Some("bob")).await.unwrap();
    let still = db.independent("p1").await.unwrap().unwrap();
    assert_eq!(still, on, "it was on already");

    assert!(db.finish_reading("p1", "s1", alice.id).await.unwrap());
    assert!(!db.finish_reading("p1", "s1", alice.id).await.unwrap());
    assert!(db.finish_reading("p1", "s1", bob.id).await.unwrap());
    assert!(db.finish_reading("p1", "s2", bob.id).await.unwrap());
    let who = |rows: Vec<patina_server::db::DoneRow>| {
        let mut l: Vec<_> = rows.into_iter().map(|d| (d.slide, d.login)).collect();
        l.sort();
        l
    };
    let pair = |s: &str, l: &str| (s.to_owned(), l.to_owned());
    let one = who(db.finished_reading("p1", Some("s1")).await.unwrap());
    assert_eq!(one, [pair("s1", "alice"), pair("s1", "bob")]);
    let all = who(db.finished_reading("p1", None).await.unwrap());
    assert_eq!(all.len(), 3);
    assert!(db.finished_reading("p2", None).await.unwrap().is_empty());

    db.set_independent("p1", None).await.unwrap();
    assert_eq!(db.independent("p1").await.unwrap(), None);
    assert!(db.finished_reading("p1", None).await.unwrap().is_empty());
}

async fn what_others_did_is_new_until_seen(db: Db) {
    use patina_server::db::Changed::{Annotation, Note};
    let (alice, _) = project(&db).await;
    let bob = person(&db, "bob").await;
    // The times are whole seconds.
    let later = || tokio::time::sleep(std::time::Duration::from_millis(1100));

    db.slide_changed("p1", "s1", alice.id, Note).await.unwrap();
    assert!(db.news(bob.id).await.unwrap().is_empty(), "never there");
    later().await;
    // On the first visit there was none before it.
    assert_eq!(db.slide_opened(bob.id, "p1", "s1").await.unwrap(), None);
    assert!(db.news(bob.id).await.unwrap().is_empty(), "seen");

    later().await;
    for (slide, what) in [("s1", Note), ("s1", Annotation), ("s2", Annotation)] {
        db.slide_changed("p1", slide, alice.id, what).await.unwrap();
    }
    db.slide_changed("p1", "s2", bob.id, Note).await.unwrap();
    let new = &db.news(bob.id).await.unwrap()["p1"];
    let all: Vec<_> = new
        .iter()
        .map(|n| (&*n.slide, &*n.login, &*n.what))
        .collect();
    let mut sorted = all.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        [
            ("s1", "alice", "annotation"),
            ("s1", "alice", "note"),
            ("s2", "alice", "annotation"),
        ],
        "not one's own"
    );
    assert!(db.news(alice.id).await.unwrap().is_empty(), "never there");

    // Seen while it was open.
    later().await;
    db.slide_left(bob.id, "p1", "s1").await.unwrap();
    let new = db.news(bob.id).await.unwrap();
    assert!(new["p1"].iter().all(|n| n.slide == "s2"), "{new:?}");
    let last = db.slide_opened(bob.id, "p1", "s1").await.unwrap();
    assert!(last.unwrap() >= new["p1"][0].at, "when it was left");
    // Leaving a slide never opened is no visit.
    db.slide_left(alice.id, "p1", "s2").await.unwrap();
    assert!(db.news(alice.id).await.unwrap().is_empty());

    db.remove_project("p1").await.unwrap();
    assert!(db.news(bob.id).await.unwrap().is_empty());
}

async fn a_project_is_shared_with_people_and_groups(db: Db) {
    use PermissionLevel::{ReadAnnotate, ReadOnly, ReadWrite};
    project(&db).await;
    let (bob, carol) = (person(&db, "bob").await, person(&db, "carol").await);
    let clinic = group(&db, "clinic").await;
    db.set_member(clinic.id, bob.id, GroupRole::Member)
        .await
        .unwrap();
    let level = async |u: &User| db.shared_level("p1", u.id).await.unwrap();
    assert_eq!(level(&bob).await, None);

    let with_bob = ShareTo::User(bob.id);
    db.set_share("p1", with_bob, ReadAnnotate, "alice")
        .await
        .unwrap();
    db.set_share("p1", ShareTo::Group(clinic.id), ReadOnly, "alice")
        .await
        .unwrap();
    assert_eq!(level(&bob).await, Some(ReadAnnotate), "the higher of two");
    assert_eq!(level(&carol).await, None);
    assert_eq!(db.shared_level("p2", bob.id).await.unwrap(), None);
    // A group shares what it has with whoever joins it.
    db.set_member(clinic.id, carol.id, GroupRole::Member)
        .await
        .unwrap();
    assert_eq!(level(&carol).await, Some(ReadOnly));

    db.set_share("p1", with_bob, ReadWrite, "carol")
        .await
        .unwrap();
    let mut all = db.shares("p1").await.unwrap();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    let said: Vec<_> = all
        .iter()
        .map(|s| (s.name.as_str(), s.level, s.by.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            ("bob", Some(ReadWrite), "carol"),
            ("clinic", Some(ReadOnly), "alice")
        ]
    );
    assert!(db.remove_share("p1", with_bob).await.unwrap());
    assert!(!db.remove_share("p1", with_bob).await.unwrap());
    assert_eq!(level(&bob).await, Some(ReadOnly), "still through the group");

    db.remove_project("p1").await.unwrap();
    assert!(db.shares("p1").await.unwrap().is_empty());
    assert_eq!(level(&bob).await, None);
}

async fn a_request_for_access_waits_for_an_answer(db: Db) {
    project(&db).await;
    let bob = person(&db, "bob").await;
    assert!(db.ask_access("p1", bob.id).await.unwrap());
    assert!(!db.ask_access("p1", bob.id).await.unwrap(), "asked once");
    assert_eq!(db.shared_level("p1", bob.id).await.unwrap(), None);
    assert_eq!(db.access_requests().await.unwrap()["p1"], 1);
    let asked = &db.shares("p1").await.unwrap()[0];
    assert_eq!((asked.name.as_str(), asked.level), ("bob", None));

    let to = ShareTo::User(bob.id);
    db.set_share("p1", to, PermissionLevel::ReadOnly, "alice")
        .await
        .unwrap();
    assert!(db.access_requests().await.unwrap().is_empty());
    assert!(!db.ask_access("p1", bob.id).await.unwrap(), "has it");
    let level = db.shared_level("p1", bob.id).await.unwrap();
    assert_eq!(
        level,
        Some(PermissionLevel::ReadOnly),
        "asking takes nothing"
    );
}

async fn the_newest_opened_slides_are_kept(db: Db) {
    let (u, _) = project(&db).await;
    let kept = patina_server::db::RECENT_KEPT;
    for i in 0..kept + 3 {
        db.record_open(u.id, "p1", &format!("s{i}")).await.unwrap();
    }
    let opened = db.recent_opens(u.id).await.unwrap();
    assert_eq!(opened.len(), kept);
    assert_eq!(opened[0].1, format!("s{}", kept + 2));
}

async fn terms_keep_the_first_time_they_were_accepted(db: Db) {
    let u = person(&db, "alice").await;
    assert_eq!(db.terms_accepted(u.id, "1").await.unwrap(), None);
    let at = db.accept_terms(u.id, "1").await.unwrap();
    assert_eq!(db.accept_terms(u.id, "1").await.unwrap(), at);
    assert_eq!(db.terms_accepted(u.id, "1").await.unwrap(), Some(at));
    assert_eq!(db.terms_accepted(u.id, "2").await.unwrap(), None);
}

async fn annotation_versions_newest_first(db: Db) {
    for r in 1..=4u64 {
        let text = format!("v{r}");
        db.add_revision("p1", "s1", r, "alice", Some("api"), r as usize, &text)
            .await
            .unwrap();
    }
    db.add_revision("p1", "s2", 1, "bob", None, 0, "other")
        .await
        .unwrap();
    db.prune_revisions("p1", "s1", 2).await.unwrap();
    let left = db.revisions("p1", "s1").await.unwrap();
    let left: Vec<(u64, usize)> = left.iter().map(|r| (r.revision, r.features)).collect();
    assert_eq!(left, [(4, 4), (3, 3)]);
    assert_eq!(
        db.revision("p1", "s1", 4).await.unwrap().as_deref(),
        Some("v4")
    );
    assert_eq!(db.revision("p1", "s1", 1).await.unwrap(), None);
    assert_eq!(db.revisions("p1", "s2").await.unwrap().len(), 1);
}

async fn a_large_annotation_version_is_kept_whole(db: Db) {
    // More than one document may hold in some databases (1 to 16 MB).
    let text = "x".repeat(20 << 20);
    db.add_revision("p1", "s1", 1, "alice", None, 1, &text)
        .await
        .unwrap();
    let back = db.revision("p1", "s1", 1).await.unwrap().unwrap();
    assert!(back == text, "{} bytes came back", back.len());
}

// ---- images and PHI ----

async fn a_phi_status_is_the_files_wherever_it_is_shown(db: Db) {
    let one = |s: &str| vec![(s.to_owned(), "/a.svs".to_owned())];
    db.sync_image_links("p1", &one("s1")).await.unwrap();
    db.sync_image_links("p2", &one("t1")).await.unwrap();
    assert_eq!(db.phi("p1", "s1").await.unwrap(), "unknown");
    let was = db
        .set_phi("p1", &["s1".into()], "flagged", "alice")
        .await
        .unwrap();
    assert_eq!(was, ["unknown"]);
    assert_eq!(db.phi("p2", "t1").await.unwrap(), "flagged");
    let (state, by, at) = db.phi_states("p2").await.unwrap()["t1"].clone();
    assert_eq!((state.as_str(), by.as_deref()), ("flagged", Some("alice")));
    assert!(at.is_some());
    let id = image_id("/a.svs");
    assert_eq!(db.image(&id).await.unwrap().unwrap().phi, "flagged");
    assert_eq!(
        db.image_users(&id).await.unwrap(),
        [("p1".into(), "s1".into()), ("p2".into(), "t1".into())]
    );
}

async fn the_more_careful_phi_status_wins_when_a_slide_is_linked(db: Db) {
    let link = |s: &str, uri: &str| vec![(s.to_owned(), uri.to_owned())];
    // Recorded for the slides before either was linked to the file.
    db.set_phi("p1", &["s1".into()], "contains_phi", "a")
        .await
        .unwrap();
    db.set_phi("p2", &["t1".into()], "no_findings", "b")
        .await
        .unwrap();
    db.link_images("p1", &link("s1", "/a.svs")).await.unwrap();
    db.link_images("p2", &link("t1", "/a.svs")).await.unwrap();
    assert_eq!(db.phi("p2", "t1").await.unwrap(), "contains_phi");
    // A slide whose file moved keeps its status.
    db.link_images("p1", &link("s1", "/moved.svs"))
        .await
        .unwrap();
    assert_eq!(db.phi("p1", "s1").await.unwrap(), "contains_phi");
}

/// A status must not be lost between a slide's own and its file's.
async fn a_phi_status_set_while_a_slide_is_linked_is_kept(db: Db) {
    for i in 0..20 {
        let (slide, uri) = (format!("s{i}"), format!("/{i}.svs"));
        at_once(2, |n| {
            let (db, slide, uri) = (db.clone(), slide.clone(), uri.clone());
            async move {
                if n == 0 {
                    db.link_images("p1", &[(slide, uri)]).await.unwrap();
                } else {
                    db.set_phi("p1", &[slide], "contains_phi", "alice")
                        .await
                        .unwrap();
                }
            }
        })
        .await;
        assert_eq!(db.phi("p1", &slide).await.unwrap(), "contains_phi");
    }
}

async fn image_links_follow_the_projects_slides(db: Db) {
    let l = |s: &str, u: &str| (s.to_owned(), u.to_owned());
    db.sync_image_links("p1", &[l("s1", "/a.svs"), l("s2", "/b.svs")])
        .await
        .unwrap();
    db.link_images("p1", &[l("s3", "/c.svs")]).await.unwrap();
    assert_eq!(db.image_links("p1").await.unwrap().len(), 3);
    db.sync_image_links("p1", &[l("s2", "/b.svs")])
        .await
        .unwrap();
    assert_eq!(db.image_of("p1", "s1").await.unwrap(), None);
    assert_eq!(
        db.image_of("p1", "s2").await.unwrap(),
        Some(image_id("/b.svs"))
    );
    db.set_image_info("/b.svs", "{}").await.unwrap();
    let row = db.image_by_uri("/b.svs").await.unwrap().unwrap();
    assert_eq!(
        (row.uri.as_str(), row.info.as_deref()),
        ("/b.svs", Some("{}"))
    );
}

// ---- the audit log ----

async fn the_audit_log_pages_both_ways(db: Db) {
    for i in 0..5 {
        let p = if i % 2 == 0 { "p1" } else { "p2" };
        db.audit("alice", "did", Some(p), None, json!({ "n": i }))
            .await
            .unwrap();
    }
    let all = db.audit_log(None, None, 3).await.unwrap();
    let n = |e: &patina_server::db::AuditEntry| e.detail["n"].as_i64().unwrap();
    assert_eq!(all.iter().map(n).collect::<Vec<_>>(), [4, 3, 2]);
    let older = db.audit_log(None, Some(all[2].id), 10).await.unwrap();
    assert_eq!(older.iter().map(n).collect::<Vec<_>>(), [1, 0]);
    let of_p2 = db.audit_log(Some("p2"), None, 10).await.unwrap();
    assert_eq!(of_p2.iter().map(n).collect::<Vec<_>>(), [3, 1]);
    // For copying the log elsewhere: oldest first, going on after an id.
    let first = db.audit_after(0, 2).await.unwrap();
    assert_eq!(first.iter().map(n).collect::<Vec<_>>(), [0, 1]);
    let rest = db.audit_after(first[1].id, 10).await.unwrap();
    assert_eq!(rest.iter().map(n).collect::<Vec<_>>(), [2, 3, 4]);
}

async fn no_audit_entry_is_lost_when_many_write_at_once(db: Db) {
    at_once(20, |i| {
        let db = db.clone();
        async move {
            db.audit("alice", "did", None, None, json!({ "n": i }))
                .await
                .unwrap();
        }
    })
    .await;
    let mut ids: Vec<i64> = db
        .audit_after(0, 100)
        .await
        .unwrap()
        .iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(ids.len(), 20);
    ids.dedup();
    assert_eq!(ids.len(), 20, "every entry has an id of its own");
}

// ---- agents ----

async fn ending_an_ai_approval_ends_its_tokens(db: Db) {
    let u = person(&db, "alice").await;
    let new = NewAiConnection {
        name: "assistant".into(),
        ..Default::default()
    };
    let a = db.add_ai_connection(&new, "admin").await.unwrap();
    assert!(a.active && a.tokens.is_empty());
    db.add_ai_token(a.id, u.id, "hash", "assistant", FUTURE)
        .await
        .unwrap();
    db.add_token(u.id, "mine", "browser").await.unwrap();
    assert_eq!(db.ai_of_token("hash").await.unwrap(), Some((a.id, true)));
    assert_eq!(db.ai_of_token("mine").await.unwrap(), None);
    let tokens = db.ai_connection(a.id).await.unwrap().tokens;
    assert_eq!((tokens.len(), tokens[0].login.as_str()), (1, "alice"));

    db.end_ai_connection(a.id, "admin").await.unwrap();
    assert!(db.user_for_token("hash").await.unwrap().is_none());
    assert!(!db.token_known("hash").await.unwrap());
    assert!(db.user_for_token("mine").await.unwrap().is_some());
    let a = db.ai_connection(a.id).await.unwrap();
    assert_eq!((a.active, a.ended_by.as_deref()), (false, Some("admin")));
    assert!(is_not_found(db.ai_connection(a.id + 1).await));

    let old = NewAiConnection {
        expires_at: Some(PAST.into()),
        ..new
    };
    let b = db.add_ai_connection(&old, "admin").await.unwrap();
    assert!(!b.active);
    // An approval that ran out still says whose token it is.
    db.add_ai_token(b.id, u.id, "late", "assistant", FUTURE)
        .await
        .unwrap();
    assert_eq!(db.ai_of_token("late").await.unwrap(), Some((b.id, false)));
    let all = db.ai_connections().await.unwrap();
    assert_eq!(all.iter().map(|c| c.id).collect::<Vec<_>>(), [b.id, a.id]);
}

// ---- DICOM ----

async fn a_dicom_study_has_one_first_holder(db: Db) {
    let claims = at_once(8, |i| {
        let db = db.clone();
        async move {
            let p = format!("p{i}");
            db.claim_dicom_study(&p, "1.2.3", "alice").await.unwrap()
        }
    })
    .await;
    assert_eq!(claims.iter().filter(|c| **c == Claim::New).count(), 1);
    assert_eq!(claims.iter().filter(|c| **c == Claim::Taken).count(), 7);
    let p = format!("p{}", claims.iter().position(|c| *c == Claim::New).unwrap());
    let again = db.claim_dicom_study(&p, "1.2.3", "alice").await.unwrap();
    assert_eq!(again, Claim::Held);
    assert!(db.holds_dicom_study(&p, "1.2.3").await.unwrap());
    assert!(db.dicom_study_holder_other("px", "1.2.3").await.unwrap());
    assert!(!db.dicom_study_holder_other(&p, "1.2.3").await.unwrap());

    db.claim_dicom_study(&p, "1.2.4", "alice").await.unwrap();
    assert_eq!(db.dicom_studies(&p).await.unwrap(), ["1.2.3", "1.2.4"]);
    assert!(!db.release_dicom_study(&p, "1.2.3").await.unwrap());
    assert_eq!(db.release_project_dicom(&p).await.unwrap(), ["1.2.4"]);
    assert!(db.dicom_studies(&p).await.unwrap().is_empty());
}

async fn a_public_dicom_study_is_remembered(db: Db) {
    assert!(!db.dicom_study_is_public("1.2.3").await.unwrap());
    db.mark_dicom_public("1.2.3", "idc").await.unwrap();
    db.mark_dicom_public("1.2.3", "idc").await.unwrap();
    assert!(db.dicom_study_is_public("1.2.3").await.unwrap());
    db.forget_dicom_public("1.2.3").await.unwrap();
    assert!(!db.dicom_study_is_public("1.2.3").await.unwrap());
}

// ---- figures and findings ----

async fn a_stale_figure_is_refused(db: Db) {
    db.insert_figure("f1", "p", "Figure 1", "alice", "{}")
        .await
        .unwrap();
    assert_eq!(db.update_figure("f1", 1, "F", "{}").await.unwrap(), Some(2));
    assert_eq!(db.update_figure("f1", 1, "G", "{}").await.unwrap(), None);
    assert_eq!(db.figure("p", "f1").await.unwrap().unwrap().name, "F");
    assert!(db.figure("q", "f1").await.unwrap().is_none());
    // Of several saves from the same revision, one is kept.
    let saved = at_once(8, |i| {
        let db = db.clone();
        async move {
            let name = format!("n{i}");
            db.update_figure("f1", 2, &name, "{}").await.unwrap()
        }
    })
    .await;
    assert_eq!(saved.iter().filter(|r| **r == Some(3)).count(), 1);
    assert_eq!(saved.iter().filter(|r| r.is_none()).count(), 7);

    db.insert_figure("f2", "p", "Figure 2", "alice", "{}")
        .await
        .unwrap();
    let ids = |v: Vec<patina_server::db::FigureRow>| -> Vec<String> {
        v.into_iter().map(|f| f.id).collect()
    };
    assert_eq!(ids(db.figures("p").await.unwrap()), ["f1", "f2"]);
    db.delete_figure("f1").await.unwrap();
    assert_eq!(ids(db.figures("p").await.unwrap()), ["f2"]);
    db.delete_project_figures("p").await.unwrap();
    assert!(db.figures("p").await.unwrap().is_empty());
}

async fn a_stale_finding_is_refused(db: Db) {
    db.insert_finding("f1", "p", "alice", "one").await.unwrap();
    assert!(db.update_finding("f1", 1, "two").await.unwrap());
    assert!(!db.update_finding("f1", 1, "three").await.unwrap());
    let row = db.finding("p", "f1").await.unwrap().unwrap();
    assert_eq!((row.body.as_str(), row.revision), ("two", 2));
    assert!(db.finding("q", "f1").await.unwrap().is_none());
    db.insert_finding("f2", "p", "alice", "x").await.unwrap();
    db.delete_finding("f1").await.unwrap();
    assert_eq!(db.findings("p").await.unwrap().len(), 1);
    db.delete_project_findings("p").await.unwrap();
    assert!(db.findings("p").await.unwrap().is_empty());
}

// ---- guests and limits ----

async fn guests_are_finished_when_no_sign_in_is_left(db: Db) {
    let (g, h) = (person(&db, "g1").await, person(&db, "g2").await);
    let member = person(&db, "alice").await;
    for u in [&g, &h] {
        db.add_guest(u.id).await.unwrap();
    }
    assert!(db.is_guest(g.id).await.unwrap());
    assert!(!db.is_guest(member.id).await.unwrap());
    db.add_session(g.id, "g", "", Some(FUTURE), None)
        .await
        .unwrap();
    db.add_session(h.id, "h", "", Some(PAST), None)
        .await
        .unwrap();
    assert_eq!(db.finished_guests(FUTURE).await.unwrap(), [h.id]);
    assert!(db.finished_guests(PAST).await.unwrap().is_empty());
    db.set_disabled(h.id, true).await.unwrap();
    assert!(db.finished_guests(FUTURE).await.unwrap().is_empty());
}

async fn only_personal_projects_expire(db: Db) {
    let (u, _) = project(&db).await;
    let own = group(&db, "alice's own").await;
    db.set_personal_group(own.id, u.id).await.unwrap();
    assert!(db.is_personal_group(own.id).await.unwrap());
    assert_eq!(db.personal_group(u.id).await.unwrap(), Some(own.clone()));
    db.add_project("p2", own.id, u.id, "projects/p2.db")
        .await
        .unwrap();
    db.touch_project("p2").await.unwrap();
    assert!(db.last_activity("p1").await.unwrap().is_some());
    assert!(db.last_activity("p2").await.unwrap().is_some());
    assert!(db.last_activity("p3").await.unwrap().is_none());
    assert_eq!(db.idle_personal_projects(FUTURE).await.unwrap(), ["p2"]);
    assert!(db.idle_personal_projects(PAST).await.unwrap().is_empty());
}

async fn annotation_sizes_add_up_per_person(db: Db) {
    let set = async |who: &str, slide: &str, n: u64| {
        db.set_annotation_usage(who, "p1", slide, n).await.unwrap()
    };
    assert_eq!(set("alice", "s1", 10).await, 10);
    assert_eq!(set("alice", "s2", 5).await, 15);
    assert_eq!(set("alice", "s1", 1).await, 6);
    assert_eq!(set("bob", "s1", 100).await, 100);
    let others = db.annotation_usage_except("alice", "p1", "s1").await;
    assert_eq!(others.unwrap(), 5);
}

// ---- studies, views and workflows ----

fn study(id: &str) -> Study {
    serde_json::from_value(json!({ "id": id, "title": "T", "project": "p1" })).unwrap()
}

fn read(status: &str, revision: u32) -> Read {
    serde_json::from_value(json!({
        "reader": "bob", "arm": "a", "case": "c1", "status": status,
        "revision": revision, "answers": { "q": revision },
    }))
    .unwrap()
}

async fn studies_and_their_reads(db: Db) {
    db.save_study(&study("st1")).await.unwrap();
    db.save_study(&study("st2")).await.unwrap();
    let mut changed = study("st1");
    changed.title = "New".into();
    db.save_study(&changed).await.unwrap();
    assert_eq!(db.study("st1").await.unwrap().unwrap().title, "New");
    let ids: Vec<String> = db
        .studies()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, ["st1", "st2"]);

    for (status, revision) in [("draft", 0), ("submitted", 0), ("submitted", 1)] {
        db.put_study_read("st1", &read(status, revision))
            .await
            .unwrap();
    }
    let mut seeded = read("draft", 0);
    seeded.seeded = true;
    db.put_study_read("st1", &seeded).await.unwrap();
    let one = async |seeded| {
        db.study_read("st1", "bob", "a", "c1", seeded)
            .await
            .unwrap()
            .unwrap()
    };
    let r = one(false).await;
    assert_eq!((r.status, r.revision), (ReadStatus::Submitted, 1));
    assert_eq!(one(true).await.status, ReadStatus::Draft);
    assert!(
        db.study_read("st1", "bob", "a", "c2", false)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(db.study_reads("st1").await.unwrap().len(), 2);
    assert_eq!(db.study_read_summaries("st1").await.unwrap().len(), 2);

    db.delete_study("st1").await.unwrap();
    assert!(db.study("st1").await.unwrap().is_none());
    assert!(db.study_reads("st1").await.unwrap().is_empty());
}

async fn views_come_back_oldest_first(db: Db) {
    let view = |x: f64| ViewRow {
        at: String::new(),
        by: "alice".into(),
        agent: x > 1.0,
        region: [x, 2.0, 30.5, 40.0],
        downsample: 4.0,
        channels: if x > 1.0 { json!([1, 2]) } else { Value::Null },
        via: "tile".into(),
    };
    for x in [1.0, 2.0] {
        db.add_view("p1", "s1", &view(x)).await.unwrap();
    }
    let mut back = db.views("p1", "s1").await.unwrap();
    for v in &mut back {
        assert!(!std::mem::take(&mut v.at).is_empty(), "the time is set");
    }
    assert_eq!(back, [view(1.0), view(2.0)]);
    assert!(db.views("p1", "s2").await.unwrap().is_empty());
}

fn workflow(id: &str, project: &str, reviewers: &[&str]) -> Workflow {
    serde_json::from_value(json!({
        "id": id, "project": project, "name": id, "reviewers": reviewers,
    }))
    .unwrap()
}

async fn workflows_and_who_has_which_case(db: Db) {
    db.save_workflow(&workflow("w1", "p1", &["bob"]))
        .await
        .unwrap();
    db.save_workflow(&workflow("w2", "p2", &[])).await.unwrap();
    let cases = ["c1".to_owned(), "c2".to_owned()];
    let give = async |to| db.assign("w1", &cases, to, "alice").await.unwrap();
    assert_eq!(give(Some("bob")).await, 2);
    assert_eq!(give(Some("bob")).await, 0, "nothing changed");
    let a = db.assignments("w1").await.unwrap();
    assert_eq!(
        (a[0].case.as_str(), a[0].assignee.as_str(), a.len()),
        ("c1", "bob", 2)
    );
    let ids = |v: Vec<Workflow>| -> Vec<String> { v.into_iter().map(|w| w.id).collect() };
    assert_eq!(ids(db.workflows_for("bob").await.unwrap()), ["w1"]);
    assert!(db.workflows_for("carol").await.unwrap().is_empty());
    assert_eq!(give(None).await, 2);
    // In a PHI review a case is someone's only once it is given to them.
    assert!(db.workflows_for("bob").await.unwrap().is_empty());

    give(Some("bob")).await;
    db.delete_project_workflows("p1").await.unwrap();
    assert!(db.workflow("w1").await.unwrap().is_none());
    assert!(db.assignments("w1").await.unwrap().is_empty());
    assert_eq!(ids(db.workflows("p2").await.unwrap()), ["w2"]);
    db.delete_workflow("w2").await.unwrap();
    assert!(db.workflow("w2").await.unwrap().is_none());
}

// ---- the projects' contents ----

type Contents = Arc<dyn ProjectContents>;

/// A project made by alice, as she and as bob see it.
async fn shared(all: &Contents) -> (String, Arc<dyn ProjectStore>, Arc<dyn ProjectStore>) {
    let p = all.create(None, "Study", "", "alice").await.unwrap();
    let alice = all.open(&p.place, "alice").await.unwrap();
    let bob = all.open(&p.place, "bob").await.unwrap();
    (p.id, alice, bob)
}

fn slide(name: &str) -> NewSlide {
    NewSlide {
        name: name.into(),
        uri: format!("s3://bucket/{name}.svs"),
        ..NewSlide::default()
    }
}

fn geojson(n: usize) -> Value {
    let one = json!({
        "type": "Feature",
        "geometry": { "type": "Point", "coordinates": [1, 2] },
        "properties": { "classification": { "name": "Tumor", "color": [200, 0, 0] } }
    });
    json!({ "type": "FeatureCollection", "features": vec![one; n] })
}

async fn a_project_is_made_opened_and_set_aside(all: Contents) {
    let id = "0b0e7a52-6a0e-4c7b-9d0a-3f5f0c1d2e3f";
    let p = all
        .create(Some(id), "Study", "Ten cases", "alice")
        .await
        .unwrap();
    assert_eq!(p.id, id);
    let other = all.create(None, "Study", "", "bob").await.unwrap();
    assert!(other.id != p.id && other.place != p.place);
    assert!(all.create(Some("no id"), "x", "", "alice").await.is_err());

    let s = all.open(&p.place, "bob").await.unwrap();
    let infos = s.list_projects().await.unwrap();
    assert_eq!(infos.len(), 1);
    assert_eq!(
        (&*infos[0].id, &*infos[0].name, &*infos[0].description),
        (id, "Study", "Ten cases")
    );
    assert_eq!(infos[0].details.created_by, "alice");
    assert_eq!(s.count_slides(&p.id).await.unwrap(), 0);
    assert!(is_not_found(s.list_slides(&other.id).await));

    all.trash(&p.place).await.unwrap();
    assert!(is_not_found(all.open(&p.place, "alice").await));
    all.open(&other.place, "alice").await.unwrap();
}

/// Two people work on one project at once: nothing is recorded as the other's.
async fn a_change_is_recorded_as_made_by_who_made_it(all: Contents) {
    let (p, alice, bob) = shared(&all).await;
    let stores = [alice.clone(), bob];
    let made = at_once(20, |i| {
        let (s, p) = (stores[i % 2].clone(), p.clone());
        async move {
            let id = s.add_slide(&p, slide(&format!("s{i}"))).await.unwrap();
            let d = s.create_dataset(&p, &format!("d{i}"), "").await.unwrap();
            (i, id, d.id)
        }
    })
    .await;
    let who = |i: usize| ["alice", "bob"][i % 2];
    let datasets = alice.list_datasets(&p).await.unwrap();
    for (i, id, d) in made {
        let s = alice.get_slide(&p, &id).await.unwrap();
        assert_eq!((s.name, &*s.details.created_by), (format!("s{i}"), who(i)));
        let d = datasets.iter().find(|x| x.id == d).unwrap();
        assert_eq!(d.details.created_by, who(i));
    }
    assert_eq!(alice.count_slides(&p).await.unwrap(), 20);
}

async fn slides_keep_what_was_said_about_them(all: Contents) {
    let (p, s, _) = shared(&all).await;
    let a = s.add_slide(&p, slide("a")).await.unwrap();
    let b = s.add_slide(&p, slide("b")).await.unwrap();
    let listed = s.list_slides(&p).await.unwrap();
    assert_eq!(
        listed.iter().map(|x| &x.id).collect::<Vec<_>>(),
        [&a, &b],
        "in the order they were added"
    );
    assert_eq!(listed[0].uri, "s3://bucket/a.svs");

    let d = s.create_dataset(&p, "Batch 1", "").await.unwrap();
    let both = [a.clone(), b.clone()];
    assert_eq!(s.link_slides(&p, &d.id, &both).await.unwrap(), 2);
    assert_eq!(s.link_slides(&p, &d.id, &both).await.unwrap(), 0);
    assert_eq!(s.unlink_slides(&p, &d.id, &both[1..]).await.unwrap(), 1);
    s.tag_slides(&p, &both, &["Good".into()], &[])
        .await
        .unwrap();
    s.tag_slides(&p, &both[1..], &[], &["GOOD".into()])
        .await
        .unwrap();
    let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    s.set_metadata(&p, &both, "user", &[pair("stain", "H&E")])
        .await
        .unwrap();
    s.set_metadata(&p, &both[..1], "user", &[pair("stain", "IHC")])
        .await
        .unwrap();
    s.replace_metadata_source(&p, "csv", &[(b.clone(), vec![pair("case", "7")])])
        .await
        .unwrap();

    let x = s.get_slide(&p, &a).await.unwrap();
    assert_eq!((x.datasets, x.tags), (vec![d.id], vec!["Good".to_owned()]));
    assert_eq!(x.metadata.len(), 1);
    assert_eq!(x.metadata[0].value, "IHC");
    let y = s.get_slide(&p, &b).await.unwrap();
    assert!(y.datasets.is_empty() && y.tags.is_empty());
    let value = |k: &str| y.metadata.iter().find(|m| m.key == k).map(|m| &*m.value);
    assert_eq!((value("stain"), value("case")), (Some("H&E"), Some("7")));
    assert_eq!(
        s.query_slides(&p, &Default::default()).await.unwrap().len(),
        2
    );
}

async fn stale_annotations_are_refused(all: Contents) {
    let (p, alice, bob) = shared(&all).await;
    let id = alice.add_slide(&p, slide("a")).await.unwrap();
    assert_eq!(alice.load_annotations(&p, &id).await.unwrap().revision, 0);
    // Of many who start from the same version, one is kept.
    let stores = [alice.clone(), bob.clone()];
    let saved = at_once(10, |i| {
        let (s, p, id) = (stores[i % 2].clone(), p.clone(), id.clone());
        async move { s.save_annotations(&p, &id, geojson(i + 1), 0).await }
    })
    .await;
    let kept: Vec<usize> = (0..10).filter(|&i| saved[i].is_ok()).collect();
    assert_eq!(kept.len(), 1, "{saved:?}");
    for r in saved.iter().filter(|r| r.is_err()) {
        assert!(matches!(r, Err(PatinaError::Conflict { actual: 1, .. })));
    }
    let now = bob.load_annotations(&p, &id).await.unwrap();
    assert_eq!(now.revision, 1);
    assert_eq!(now.features, geojson(kept[0] + 1));
    let next = bob.save_annotations(&p, &id, geojson(2), 1).await;
    assert_eq!(next.unwrap(), 2);
}

/// Some databases limit a record to 1 MB or 16 MB. A slide's cells are more.
async fn a_large_set_of_detections_is_kept_whole(all: Contents) {
    let (p, s, _) = shared(&all).await;
    let id = s.add_slide(&p, slide("a")).await.unwrap();
    assert_eq!(s.load_detections(&p, &id).await.unwrap(), None);
    let big: Vec<u8> = (0..20_000_000u32).map(|i| (i % 251) as u8).collect();
    s.save_detections(&p, &id, Some(big.clone())).await.unwrap();
    assert!(s.load_detections(&p, &id).await.unwrap() == Some(big));
    s.save_detections(&p, &id, None).await.unwrap();
    assert_eq!(s.load_detections(&p, &id).await.unwrap(), None);
    s.set_thumbnail(&p, &id, b"\x89PNG").await.unwrap();
    let png = s.thumbnail(&p, &id).await.unwrap();
    assert_eq!(png.as_deref(), Some(&b"\x89PNG"[..]));
}

async fn a_removed_slide_goes_to_the_trash_with_its_annotations(all: Contents) {
    let (p, alice, bob) = shared(&all).await;
    let a = alice.add_slide(&p, slide("a")).await.unwrap();
    let b = alice.add_slide(&p, slide("b")).await.unwrap();
    alice.save_annotations(&p, &a, geojson(3), 0).await.unwrap();
    let gone = bob.remove_slides(&p, std::slice::from_ref(&a)).await;
    assert_eq!(gone.unwrap(), 1);
    assert!(is_not_found(alice.get_slide(&p, &a).await));
    assert!(is_not_found(alice.load_annotations(&p, &a).await));
    assert_eq!(alice.count_slides(&p).await.unwrap(), 1);
    alice.get_slide(&p, &b).await.unwrap();
    let trash = alice.list_trash(&p).await.unwrap();
    assert_eq!(trash.len(), 1);
    assert_eq!(
        (&*trash[0].kind, &*trash[0].name, &*trash[0].deleted_by),
        ("slide", "a", "bob")
    );
    assert!(trash[0].payload.to_string().contains("Tumor"));
}

async fn a_removed_prediction_layer_goes_to_the_trash(all: Contents) {
    use patina_core::PredictionLayer;
    use patina_core::project::TrashedPrediction;
    let (p, alice, bob) = shared(&all).await;
    let a = alice.add_slide(&p, slide("a")).await.unwrap();
    let layer = |name: &str, by: &str| {
        let mut l = PredictionLayer::from_json(
            &json!({ "id": "score", "name": name, "tiles": [[0, 0, 9, 9]], "values": [0.5] }),
            None,
        )
        .unwrap();
        l.provenance.created_by = by.into();
        l
    };
    let score = layer("Score", "alice");
    let save = |l: Option<&PredictionLayer>| {
        let bytes = l.map(PredictionLayer::encode);
        let (bob, p, a) = (bob.clone(), p.clone(), a.clone());
        async move { bob.save_prediction(&p, &a, "score", bytes).await.unwrap() }
    };
    let load = async || alice.load_prediction(&p, &a, "score").await.unwrap();
    // The name that Undo finds it under.
    let entry = TrashedPrediction::of(&a, &score.summary()).entry_id();
    assert!(is_not_found(alice.restore(&p, &entry).await));
    save(Some(&score)).await;
    save(None).await;
    assert_eq!(load().await, None);
    let trash = alice.list_trash(&p).await.unwrap();
    assert_eq!(
        (&*trash[0].kind, &*trash[0].name, &*trash[0].deleted_by),
        ("prediction", "Score on a", "bob")
    );
    let back = alice.restore(&p, &entry).await.unwrap();
    assert_eq!((&*back.kind, &back.id), ("prediction", &a));
    assert_eq!(load().await, Some(score.encode()));
    assert!(alice.list_trash(&p).await.unwrap().is_empty());

    // Another in its place is not overwritten, and neither gets lost.
    save(None).await;
    let other = layer("Other", "bob");
    save(Some(&other)).await;
    let e = alice.restore(&p, &entry).await.unwrap_err();
    assert!(e.to_string().contains("\"Other\""), "{e}");
    assert_eq!(load().await, Some(other.encode()));
    save(None).await;
    put_back(&alice, &p, "Score on a").await;
    assert_eq!(load().await, Some(score.encode()));

    // A layer without its slide waits for the slide.
    save(None).await;
    let gone = alice.remove_slides(&p, std::slice::from_ref(&a)).await;
    assert_eq!(gone.unwrap(), 1);
    let e = alice.restore(&p, &entry).await.unwrap_err();
    assert!(e.to_string().contains("put the slide back first"), "{e}");
    put_back(&alice, &p, "a").await;
    alice.restore(&p, &entry).await.unwrap();
    assert_eq!(load().await, Some(score.encode()));
}

/// The one entry of the trash, put back.
async fn put_back(s: &Arc<dyn ProjectStore>, p: &String, name: &str) -> Restored {
    let trash = s.list_trash(p).await.unwrap();
    let e = trash.iter().rfind(|e| e.name == name).unwrap();
    s.restore(p, &e.id).await.unwrap()
}

async fn a_removed_slide_comes_back_whole(all: Contents) {
    let (p, alice, bob) = shared(&all).await;
    let a = alice
        .add_slide(
            &p,
            NewSlide {
                pixel_size: Some([0.5, 0.5]),
                channel_names: vec!["DAPI".into(), "CD8".into()],
                ..slide("a")
            },
        )
        .await
        .unwrap();
    let b = alice.add_slide(&p, slide("b")).await.unwrap();
    let one = std::slice::from_ref(&a);
    let set = alice.create_dataset(&p, "Batch 1", "").await.unwrap();
    alice.link_slides(&p, &set.id, one).await.unwrap();
    alice
        .tag_slides(&p, one, &["Rescan".into()], &[])
        .await
        .unwrap();
    let pairs = [("z".into(), "1".into()), ("age".into(), "60".into())];
    alice.set_metadata(&p, one, "user", &pairs).await.unwrap();
    let sized = SlideUpdate {
        pixel_size: Some(Some([0.25, 0.25])),
        ..SlideUpdate::default()
    };
    alice.update_slide(&p, &a, sized).await.unwrap();
    alice.save_annotations(&p, &a, geojson(3), 0).await.unwrap();
    let cells: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
    alice
        .save_detections(&p, &a, Some(cells.clone()))
        .await
        .unwrap();
    alice.set_thumbnail(&p, &a, b"png").await.unwrap();
    let notes = r#"{"notes":[]}"#.to_owned();
    alice.save_notes(&p, &a, Some(notes.clone())).await.unwrap();
    let shown = DisplaySettings::default();
    alice.save_display(&p, one, Some(&shown)).await.unwrap();
    let record = json!({
        "fixed": b, "moving": a, "method": "manual", "transform": { "kind": "identity" },
    });
    let record = serde_json::from_value(record).unwrap();
    alice.save_registration(&p, &record).await.unwrap();
    let points = json!({
        "fixed": a, "moving": b, "points": [{ "fixed": [1.0, 2.0], "moving": [3.0, 4.0] }],
    });
    let points = serde_json::from_value(points).unwrap();
    alice.save_check_points(&p, &points).await.unwrap();

    let was = alice.get_slide(&p, &a).await.unwrap();
    let registered = alice.list_registrations(&p).await.unwrap();
    let checked = alice.list_check_points(&p).await.unwrap();
    let same = async || {
        assert_eq!(alice.get_slide(&p, &a).await.unwrap(), was);
        let set = alice.load_annotations(&p, &a).await.unwrap();
        assert_eq!((set.revision, set.features), (1, geojson(3)));
        let back = alice.load_detections(&p, &a).await.unwrap();
        assert!(back.as_ref() == Some(&cells));
        let png = alice.thumbnail(&p, &a).await.unwrap();
        assert_eq!(png.as_deref(), Some(&b"png"[..]));
        assert_eq!(alice.load_notes(&p, &a).await.unwrap(), Some(notes.clone()));
        let display = alice.load_display(&p, &a).await.unwrap();
        assert_eq!(display, Some(shown.clone()));
        assert_eq!(alice.list_registrations(&p).await.unwrap(), registered);
        assert_eq!(alice.list_check_points(&p).await.unwrap(), checked);
    };

    bob.remove_slides(&p, one).await.unwrap();
    assert!(alice.list_registrations(&p).await.unwrap().is_empty());
    let back = put_back(&bob, &p, "a").await;
    assert_eq!((&*back.kind, &back.id), ("slide", &a));
    assert!(back.left_out.is_empty(), "{back:?}");
    same().await;
    assert!(alice.list_trash(&p).await.unwrap().is_empty());
    // The size the file gives was kept too.
    let by_file = SlideUpdate {
        pixel_size: Some(None),
        ..SlideUpdate::default()
    };
    let s = alice.update_slide(&p, &a, by_file).await.unwrap();
    assert_eq!(s.pixel_size, Some([0.5, 0.5]));
    let by_hand = SlideUpdate {
        pixel_size: Some(Some([0.25, 0.25])),
        ..SlideUpdate::default()
    };
    alice.update_slide(&p, &a, by_hand).await.unwrap();
    let was = alice.get_slide(&p, &a).await.unwrap();

    // Two slides registered to each other, put back in either order.
    for first in ["a", "b"] {
        alice
            .remove_slides(&p, &[a.clone(), b.clone()])
            .await
            .unwrap();
        for name in [first, if first == "a" { "b" } else { "a" }] {
            let back = put_back(&alice, &p, name).await;
            assert!(back.left_out.is_empty(), "{back:?}");
        }
        assert_eq!(alice.get_slide(&p, &a).await.unwrap(), was);
        assert_eq!(alice.list_registrations(&p).await.unwrap(), registered);
        assert_eq!(alice.list_check_points(&p).await.unwrap(), checked);
        assert!(alice.list_trash(&p).await.unwrap().is_empty());
    }
}

/// A table of `rows` patients, each with a value.
fn patients(id: &str, rows: usize) -> patina_core::clinical::Table {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": id, "headers": ["Age", "Note"],
        "rows": (0..rows)
            .map(|i| serde_json::json!({ "patient": format!("P{i}"), "values": [i.to_string(), "x".repeat(60)] }))
            .collect::<Vec<_>>(),
        "columns": [{ "source": "Age", "field": "age" }],
    }))
    .unwrap()
}

async fn patient_tables_are_kept_whole(all: Contents) {
    let (p, alice, bob) = shared(&all).await;
    // Larger than one document may be.
    let large = alice
        .save_clinical(&p, &patients("file:a", 6000))
        .await
        .unwrap();
    alice.save_clinical(&p, &patients("b", 2)).await.unwrap();
    assert_eq!(large.created_by, "alice");
    let seen = bob.list_clinical(&p).await.unwrap();
    assert_eq!(seen[0], large);
    assert_eq!(seen[1].id, "b");

    // Replaced: it stays Alice's, and in its place.
    let less = bob.save_clinical(&p, &patients("file:a", 3)).await.unwrap();
    assert_eq!((&*less.created_by, less.rows.len()), ("alice", 3));
    assert_eq!(less.created_at, large.created_at);
    assert_eq!(alice.list_clinical(&p).await.unwrap()[0], less);

    let mut wrong = patients("c", 1);
    wrong.rows[0].values.pop();
    assert!(alice.save_clinical(&p, &wrong).await.is_err());

    bob.delete_clinical(&p, "file:a").await.unwrap();
    assert!(bob.delete_clinical(&p, "file:a").await.is_err());
    assert_eq!(alice.list_clinical(&p).await.unwrap().len(), 1);
}

async fn scans_are_kept_by_dataset(all: Contents) {
    let (p, alice, bob) = shared(&all).await;
    let set = |n: usize| -> patina_core::scans::ScanSet {
        serde_json::from_value(serde_json::json!({
            "catalog": "demo-ct", "title": "Demo",
            "scans": (0..n).map(|i| serde_json::json!({
                "key": format!("idc:40db0070-9773-413a-8d7e-{i:012x}"),
                "case": format!("P{i}"), "name": "Chest", "modality": "CT",
            })).collect::<Vec<_>>(),
        }))
        .unwrap()
    };
    // Larger than one document may be.
    let large = alice.save_scans(&p, &set(5000)).await.unwrap();
    assert_eq!(large.created_by, "alice");
    assert_eq!(bob.list_scans(&p).await.unwrap(), [large]);
    let less = bob.save_scans(&p, &set(2)).await.unwrap();
    assert_eq!((&*less.created_by, less.scans.len()), ("alice", 2));
    let mut wrong = set(1);
    wrong.scans[0].key = "file:///etc/passwd".into();
    assert!(alice.save_scans(&p, &wrong).await.is_err());
    alice.delete_scans(&p, "demo-ct").await.unwrap();
    assert!(alice.delete_scans(&p, "demo-ct").await.is_err());
    assert!(alice.list_scans(&p).await.unwrap().is_empty());
}

async fn a_deleted_dataset_or_tag_comes_back(all: Contents) {
    let (p, alice, bob) = shared(&all).await;
    let a = alice.add_slide(&p, slide("a")).await.unwrap();
    let b = alice.add_slide(&p, slide("b")).await.unwrap();
    let both = [a.clone(), b.clone()];
    let set = alice.create_dataset(&p, "Batch 1", "first").await.unwrap();
    alice.link_slides(&p, &set.id, &both).await.unwrap();
    alice
        .tag_slides(&p, &both, &["Rescan".into()], &[])
        .await
        .unwrap();
    let red = Some(Some("C80000".to_owned()));
    alice
        .update_tag(&p, "Rescan", None, None, red)
        .await
        .unwrap();
    bob.delete_dataset(&p, &set.id).await.unwrap();
    bob.delete_tag(&p, "Rescan").await.unwrap();
    for name in ["Batch 1", "Rescan"] {
        let back = put_back(&bob, &p, name).await;
        assert!(back.left_out.is_empty(), "{back:?}");
    }
    let sets = alice.list_datasets(&p).await.unwrap();
    assert_eq!(sets.len(), 1);
    let now = (&*sets[0].description, sets[0].slide_count);
    assert_eq!((&sets[0].id, now), (&set.id, ("first", 2)));
    let tags = alice.list_tags(&p).await.unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].colour.as_deref(), Some("C80000"));
    assert_eq!(tags[0].slide_count, 2);
    // A second time there is nothing to put back.
    assert!(alice.list_trash(&p).await.unwrap().is_empty());
    assert!(is_not_found(alice.restore(&p, "1").await));

    // What is gone meanwhile is said, not guessed: the next slide may have
    // the id of the one removed.
    alice.delete_dataset(&p, &set.id).await.unwrap();
    alice.delete_tag(&p, "rescan").await.unwrap();
    alice
        .remove_slides(&p, std::slice::from_ref(&b))
        .await
        .unwrap();
    let c = alice.add_slide(&p, slide("c")).await.unwrap();
    for name in ["Batch 1", "Rescan"] {
        let back = put_back(&alice, &p, name).await;
        assert_eq!(back.left_out, ["1 of its 2 slides is not here any more."]);
    }
    let c = alice.get_slide(&p, &c).await.unwrap();
    assert!(c.datasets.is_empty() && c.tags.is_empty(), "{c:?}");
    let a = alice.get_slide(&p, &a).await.unwrap();
    assert_eq!((a.datasets, a.tags), (vec![set.id], vec!["Rescan".into()]));
}

async fn a_slide_added_again_loses_nothing_to_the_trash(all: Contents) {
    let (p, s, _) = shared(&all).await;
    let old = s.add_slide(&p, slide("a")).await.unwrap();
    let one = std::slice::from_ref(&old);
    s.save_annotations(&p, &old, geojson(3), 0).await.unwrap();
    s.set_metadata(&p, one, "user", &[("age".into(), "60".into())])
        .await
        .unwrap();
    s.remove_slides(&p, one).await.unwrap();
    let new = s.add_slide(&p, slide("a")).await.unwrap();
    s.save_annotations(&p, &new, geojson(1), 0).await.unwrap();

    let back = put_back(&s, &p, "a").await;
    assert_eq!((&back.id, back.left_out.len()), (&new, 1));
    assert_eq!(s.count_slides(&p).await.unwrap(), 1);
    let x = s.get_slide(&p, &new).await.unwrap();
    assert_eq!(x.value("age"), Some("60"));
    let shapes = async || s.load_annotations(&p, &new).await.unwrap().features;
    assert_eq!(shapes().await, geojson(1));

    // The two sets change places, as often as one likes.
    for n in [3, 1] {
        let back = put_back(&s, &p, "a").await;
        assert_eq!(back.kind, "annotations");
        assert_eq!(shapes().await, geojson(n));
        let x = s.get_slide(&p, &new).await.unwrap();
        assert_eq!(x.annotation_counts.values().sum::<usize>(), n);
        assert_eq!(s.list_trash(&p).await.unwrap().len(), 1);
    }
    let one = std::slice::from_ref(&new);
    s.remove_slides(&p, one).await.unwrap();
    let trash = s.list_trash(&p).await.unwrap();
    let e = trash.iter().find(|e| e.kind == "annotations").unwrap();
    let e = s.restore(&p, &e.id).await.unwrap_err();
    assert!(e.to_string().contains("not here any more"), "{e}");
}

async fn a_file_is_one_slide_wherever_it_moves(all: Contents) {
    let (p, alice, bob) = shared(&all).await;
    // Of many who add one file at once, one makes the slide.
    let stores = [alice.clone(), bob];
    let made = at_once(8, |i| {
        let (s, p) = (stores[i % 2].clone(), p.clone());
        async move { s.add_slide(&p, slide("a")).await.unwrap() }
    })
    .await;
    assert!(made.iter().all(|id| *id == made[0]), "{made:?}");
    let a = &made[0];
    let s = &alice;
    let unnamed = NewSlide {
        name: " ".into(),
        uri: "s3://bucket/sub/b.svs".into(),
        pixel_size: Some([0.5, 0.25]),
        channel_names: vec!["DAPI".into()],
        ..NewSlide::default()
    };
    let b = s.add_slide(&p, unnamed).await.unwrap();
    let x = s.get_slide(&p, &b).await.unwrap();
    assert_eq!((&*x.name, x.pixel_size), ("b.svs", Some([0.5, 0.25])));
    assert_eq!(x.channel_names, ["DAPI"]);

    assert_eq!(s.relink(&p, "s3://bucket/", "/data/").await.unwrap(), 2);
    assert_eq!(s.relink(&p, "s3://bucket/", "/data/").await.unwrap(), 0);
    assert_eq!(s.get_slide(&p, a).await.unwrap().uri, "/data/a.svs");
    let moved = NewSlide {
        uri: "/data/a.svs".into(),
        ..slide("a")
    };
    assert_eq!(s.add_slide(&p, moved).await.unwrap(), *a);
    // The old address is free again.
    let again = s.add_slide(&p, slide("a")).await.unwrap();
    assert_ne!(again, *a);
    assert_eq!(s.count_slides(&p).await.unwrap(), 3);
}

async fn a_slides_own_fields_are_changed(all: Contents) {
    let (p, s, _) = shared(&all).await;
    let new = NewSlide {
        pixel_size: Some([0.5, 0.5]),
        ..slide("a")
    };
    let id = s.add_slide(&p, new).await.unwrap();
    let change = async |u: SlideUpdate| s.update_slide(&p, &id, u).await.unwrap();
    let any = SlideUpdate::default;
    let x = change(SlideUpdate {
        name: Some(" A ".into()),
        description: Some("First".into()),
        reader: Some("svs".into()),
        pixel_size: Some(Some([1.0, 1.0])),
        channel_names: Some(vec!["DAPI".into(), "CD3".into()]),
        ..any()
    })
    .await;
    assert_eq!((&*x.name, &*x.description), ("A", "First"));
    assert_eq!(x.reader.as_deref(), Some("svs"));
    assert_eq!(x.channel_names, ["DAPI", "CD3"]);
    assert_eq!(
        (x.pixel_size, x.pixel_size_overridden),
        (Some([1.0, 1.0]), true)
    );
    // What the file says does not replace what a person said.
    let file_pixel_size = Some([0.25, 0.25]);
    let x = change(SlideUpdate {
        file_pixel_size,
        name: Some(" ".into()),
        ..any()
    })
    .await;
    assert_eq!((&*x.name, x.pixel_size), ("A", Some([1.0, 1.0])));
    let x = change(SlideUpdate {
        pixel_size: Some(None),
        ..any()
    })
    .await;
    assert_eq!(
        (x.pixel_size, x.pixel_size_overridden),
        (file_pixel_size, false)
    );
    let none = "none".to_owned();
    assert!(is_not_found(s.update_slide(&p, &none, any()).await));
    let two = [id.clone(), none];
    assert!(is_not_found(s.set_metadata(&p, &two, "user", &[]).await));
    assert!(is_not_found(s.remove_slides(&p, &two).await));
    s.get_slide(&p, &id).await.unwrap();
}

async fn a_deleted_dataset_or_tag_is_off_every_slide(all: Contents) {
    let (p, s, bob) = shared(&all).await;
    let a = s.add_slide(&p, slide("a")).await.unwrap();
    let one = std::slice::from_ref(&a);
    let d = s.create_dataset(&p, "b", "").await.unwrap();
    let first = s.create_dataset(&p, "A", "").await.unwrap();
    s.link_slides(&p, &d.id, one).await.unwrap();
    s.link_slides(&p, &first.id, one).await.unwrap();
    let counts = async || -> Vec<(String, usize)> {
        let all = s.list_datasets(&p).await.unwrap();
        all.into_iter().map(|d| (d.name, d.slide_count)).collect()
    };
    assert_eq!(counts().await, [("A".into(), 1), ("b".into(), 1)]);
    let d = s
        .update_dataset(&p, &d.id, Some("c".into()), Some("Third".into()))
        .await
        .unwrap();
    assert_eq!(
        (&*d.name, &*d.description, d.slide_count),
        ("c", "Third", 1)
    );
    bob.delete_dataset(&p, &d.id).await.unwrap();
    assert_eq!(counts().await, [("A".into(), 1)]);
    assert!(is_not_found(s.delete_dataset(&p, &d.id).await));
    assert!(is_not_found(s.link_slides(&p, &d.id, one).await));

    s.tag_slides(&p, one, &["Good".into(), "bad".into()], &[])
        .await
        .unwrap();
    // A new name reaches the slides that have the tag.
    let t = s
        .update_tag(
            &p,
            "GOOD",
            Some("Fine".into()),
            None,
            Some(Some("00ff00".into())),
        )
        .await
        .unwrap();
    assert_eq!(
        (&*t.name, t.colour.as_deref(), t.slide_count),
        ("Fine", Some("00ff00"), 1)
    );
    let taken = s.update_tag(&p, &t.id, Some("BAD".into()), None, None);
    assert!(taken.await.is_err());
    // Its old name is free, and its new one in other capitals is its own.
    s.tag_slides(&p, &[], &["good".into()], &[]).await.unwrap();
    s.update_tag(&p, &t.id, Some("fine".into()), None, None)
        .await
        .unwrap();
    let tags = s.list_tags(&p).await.unwrap();
    let names: Vec<_> = tags.iter().map(|t| (&*t.name, t.slide_count)).collect();
    assert_eq!(names, [("bad", 1), ("fine", 1), ("good", 0)]);
    bob.delete_tag(&p, "Bad").await.unwrap();
    assert!(is_not_found(s.delete_tag(&p, "bad").await));

    let x = s.get_slide(&p, &a).await.unwrap();
    assert_eq!(
        (x.datasets, x.tags),
        (vec![first.id.clone()], vec!["fine".to_owned()])
    );
    // Made again under its old name, it is on no slide.
    s.tag_slides(&p, &[], &["bad".into()], &[]).await.unwrap();
    let listed = s.query_slides(&p, &Default::default()).await.unwrap();
    assert_eq!(
        (&listed[0].datasets, &listed[0].tags),
        (&vec![first.id], &vec!["fine".to_owned()])
    );
    let trash = s.list_trash(&p).await.unwrap();
    let kinds: Vec<_> = trash.iter().map(|t| (&*t.kind, &*t.name)).collect();
    assert_eq!(kinds, [("dataset", "c"), ("tag", "bad")]);
    assert!(trash.iter().all(|t| t.payload["slides"] == json!([a])));
}

async fn pairs_keep_their_order_and_source(all: Contents) {
    let (p, s, _) = shared(&all).await;
    let a = s.add_slide(&p, slide("a")).await.unwrap();
    let b = s.add_slide(&p, slide("b")).await.unwrap();
    let both = [a.clone(), b.clone()];
    let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    let say = async |of: &SlideId| -> Vec<String> {
        let x = s.get_slide(&p, of).await.unwrap();
        let listed = s.query_slides(&p, &Default::default()).await.unwrap();
        assert!(listed.contains(&x), "listed as it is read alone");
        x.metadata
            .into_iter()
            .map(|m| format!("{}:{}={}", m.source, m.key, m.value))
            .collect()
    };
    s.set_metadata(&p, &both, "reader", &[pair("mpp", "0.5")])
        .await
        .unwrap();
    let pairs = [pair("z.$1", "1"), pair(" ", "x"), pair(" y ", "2")];
    s.set_metadata(&p, &both, "user", &pairs).await.unwrap();
    s.set_metadata(&p, &both, "user", &[pair("a", "3"), pair("z.$1", "4")])
        .await
        .unwrap();
    let rows = [(a.clone(), vec![pair("y", "5")]), (b.clone(), vec![])];
    s.replace_metadata_source(&p, "csv", &rows).await.unwrap();
    assert_eq!(
        say(&a).await,
        [
            "csv:y=5",
            "user:z.$1=4",
            "user:y=2",
            "user:a=3",
            "reader:mpp=0.5"
        ]
    );
    // Imported again, for another slide only.
    let rows = [(b.clone(), vec![pair("y", "6"), pair("y", "7")])];
    s.replace_metadata_source(&p, "csv", &rows).await.unwrap();
    assert_eq!(say(&a).await[0], "user:z.$1=4");
    assert_eq!(say(&b).await[0], "csv:y=7");
    let y = ["y".to_owned()];
    let n = s.remove_metadata(&p, &both, Some("user"), &y).await;
    assert_eq!(n.unwrap(), 2);
    let n = s.remove_metadata(&p, &both, None, &y).await;
    assert_eq!(n.unwrap(), 1);
    let n = s.remove_metadata(&p, &both, None, &y).await;
    assert_eq!(n.unwrap(), 0);
    assert_eq!(say(&b).await, ["user:z.$1=4", "user:a=3", "reader:mpp=0.5"]);
    // Longer than a database takes in one record.
    let long = "x".repeat(20 << 20);
    s.set_metadata(&p, &both[..1], "phi", &[pair("report", &long)])
        .await
        .unwrap();
    let x = s.get_slide(&p, &a).await.unwrap();
    assert!(x.metadata[0].value == long);
}

async fn notes_and_display_settings_are_kept(all: Contents) {
    let (p, s, _) = shared(&all).await;
    let a = s.add_slide(&p, slide("a")).await.unwrap();
    let b = s.add_slide(&p, slide("b")).await.unwrap();
    assert_eq!(s.load_notes(&p, &a).await.unwrap(), None);
    assert_eq!(s.load_display(&p, &a).await.unwrap(), None);
    assert!(is_not_found(s.load_notes(&p, &"none".to_owned()).await));

    let mut notes = NoteSet::new();
    let who = Author {
        name: "alice".into(),
        by_person: true,
        user: "alice".into(),
        source: "user".into(),
    };
    let post = Post {
        text: "Look here".into(),
        ..Post::default()
    };
    notes.apply(Op::Post(post), &who, None).unwrap();
    assert!(!notes.tally().is_empty());
    let json = notes.encode();
    s.save_notes(&p, &a, Some(json.clone())).await.unwrap();
    assert_eq!(s.load_notes(&p, &a).await.unwrap(), Some(json));
    let x = s.get_slide(&p, &a).await.unwrap();
    assert_eq!(x.notes, notes.tally());
    s.save_notes(&p, &a, None).await.unwrap();
    assert_eq!(s.load_notes(&p, &a).await.unwrap(), None);
    assert!(s.get_slide(&p, &a).await.unwrap().notes.is_empty());

    let shown = DisplaySettings::default();
    let both = [a.clone(), b.clone()];
    s.save_display(&p, &both, Some(&shown)).await.unwrap();
    s.save_display(&p, &both[1..], None).await.unwrap();
    assert_eq!(s.load_display(&p, &a).await.unwrap(), Some(shown));
    assert_eq!(s.load_display(&p, &b).await.unwrap(), None);
}

async fn a_registration_goes_with_its_slides(all: Contents) {
    let (p, s, bob) = shared(&all).await;
    let mut ids = Vec::new();
    for n in ["a", "b", "c"] {
        ids.push(s.add_slide(&p, slide(n)).await.unwrap());
    }
    let record = |id: &str, fixed: &str, moving: &str| -> RegistrationRecord {
        serde_json::from_value(json!({
            "id": id,
            "fixed": fixed,
            "moving": moving,
            "transform": { "kind": "identity" },
            "method": "manual",
        }))
        .unwrap()
    };
    let save = async |r: RegistrationRecord| s.save_registration(&p, &r).await;
    let ab = save(record("", &ids[0], &ids[1])).await.unwrap();
    assert_eq!((ab.revision, &*ab.created_by), (1, "alice"));
    let bc = save(record("", &ids[1], &ids[2])).await.unwrap();
    let ac = save(record("", &ids[0], &ids[2])).await.unwrap();
    let mut better = ab.clone();
    better.method = "affine".into();
    let again = bob.save_registration(&p, &better).await.unwrap();
    assert_eq!((&*again.method, again.revision), ("affine", 2));
    assert_eq!(again.created_by, "alice");
    assert!(is_not_found(save(record("99", &ids[0], &ids[1])).await));
    assert!(is_not_found(save(record("", &ids[0], "99")).await));

    let points = |fixed: &str, moving: &str, n: usize| CheckPoints {
        fixed: fixed.to_owned(),
        moving: moving.to_owned(),
        points: vec![
            serde_json::from_value(json!({ "fixed": [1.0, 2.5], "moving": [3.0, 4.0] }))
                .unwrap();
            n
        ],
    };
    // One set for two slides, whichever is the fixed one.
    for c in [
        points(&ids[0], &ids[1], 3),
        points(&ids[1], &ids[0], 4),
        points(&ids[0], &ids[2], 1),
        points(&ids[2], &ids[0], 0),
    ] {
        s.save_check_points(&p, &c).await.unwrap();
    }
    let kept = s.list_check_points(&p).await.unwrap();
    assert_eq!(kept, [points(&ids[1], &ids[0], 4)]);

    let left = async || -> Vec<String> {
        let all = s.list_registrations(&p).await.unwrap();
        all.into_iter().map(|r| r.id).collect()
    };
    assert_eq!(left().await, [ab.id, bc.id.clone(), ac.id.clone()]);
    s.remove_slides(&p, &ids[1..2]).await.unwrap();
    assert_eq!(left().await, std::slice::from_ref(&ac.id));
    assert!(s.list_check_points(&p).await.unwrap().is_empty());
    assert!(is_not_found(s.delete_registration(&p, &bc.id).await));
    s.delete_registration(&p, &ac.id).await.unwrap();
    assert!(left().await.is_empty());
}

// ---- the job list ----

type JobList = Arc<dyn JobRecords>;

fn job(seq: u64, state: &str) -> JobRow {
    JobRow {
        id: format!("j{seq}"),
        seq,
        spec: JobSpec {
            kind: "detect".into(),
            user: "alice".into(),
            label: "Cells".into(),
            task: Some(json!({ "uri": "s3://bucket/a.svs" })),
            ..JobSpec::default()
        },
        remote: true,
        created: PAST.into(),
        state: state.into(),
        ..JobRow::default()
    }
}

async fn a_job_is_kept_as_it_got_on(jobs: JobList) {
    let (first, second) = (job(1, "queued"), job(2, "queued"));
    // Listed by `seq`, whichever was added first.
    jobs.add_job(&second).await.unwrap();
    jobs.add_job(&first).await.unwrap();
    assert_eq!(jobs.jobs().await.unwrap(), [first.clone(), second.clone()]);

    let running = JobRow {
        state: "running".into(),
        seconds: 1.5,
        done: 3,
        total: 9,
        message: "Tiles".into(),
        worker: Some("w1".into()),
        attempts: 1,
        ..first.clone()
    };
    jobs.save_job(&running).await.unwrap();
    assert_eq!(jobs.jobs().await.unwrap()[0], running);

    let done = JobRow {
        state: "done".into(),
        finished: Some(FUTURE.into()),
        result: json!({ "objects": 7 }),
        ..running.clone()
    };
    jobs.save_job(&done).await.unwrap();
    // A report that arrives late does not start it again.
    jobs.save_job(&running).await.unwrap();
    assert_eq!(jobs.jobs().await.unwrap(), [done, second]);
}

async fn removed_and_old_jobs_stay_away(jobs: JobList) {
    for (seq, state) in [
        (1, "done"),
        (2, "queued"),
        (3, "failed"),
        (4, "cancelled"),
        (5, "running"),
        (6, "done"),
    ] {
        jobs.add_job(&job(seq, state)).await.unwrap();
    }
    let left = async || -> Vec<u64> {
        let all = jobs.jobs().await.unwrap();
        all.iter().map(|j| j.seq).collect()
    };
    jobs.forget_finished_jobs(4).await.unwrap();
    assert_eq!(left().await, [1, 2, 3, 4, 5, 6]);
    jobs.forget_finished_jobs(2).await.unwrap();
    assert_eq!(left().await, [2, 4, 5, 6]);
    jobs.remove_jobs(&["j5".into(), "j6".into(), "j99".into()])
        .await
        .unwrap();
    jobs.save_job(&job(5, "running")).await.unwrap();
    assert_eq!(left().await, [2, 4]);
}

// ---- the access log ----

type Access = Arc<dyn AccessRecords>;

fn look(actor: &str, target: &str) -> AccessEntry {
    AccessEntry {
        actor: actor.into(),
        action: "slide.view".into(),
        project: Some("p1".into()),
        target: Some(target.into()),
        detail: json!({ "ai": 1 }),
        ..AccessEntry::default()
    }
}

async fn each_access_entry_follows_the_one_before(log: Access) {
    let written = at_once(25, |i| {
        let log = log.clone();
        async move { log.append(look(&format!("u{i}"), "s1")).await.unwrap() }
    })
    .await;
    let all = log.after(&AccessFilter::default(), 0, 100).await.unwrap();
    assert_eq!(all.len(), 25);
    let mut prev = String::new();
    for (e, id) in all.iter().zip(1..) {
        assert_eq!(e.id, id);
        assert_eq!(e.hash, e.hash_after(&prev), "entry {id}");
        assert!(written.contains(e), "read back as it was written");
        prev.clone_from(&e.hash);
    }
}

async fn the_access_log_is_searched_and_paged_both_ways(log: Access) {
    for (actor, target) in [("Alice", "s1"), ("bob", "s1"), ("alice", "s2")] {
        log.append(look(actor, target)).await.unwrap();
    }
    let of_image = AccessEntry {
        image: Some("s2".into()),
        action: "export".into(),
        project: None,
        ..look("bob", "f1")
    };
    log.append(of_image).await.unwrap();
    let some = |s: &str| Some(s.to_owned());
    let find = async |f: AccessFilter| -> Vec<i64> {
        let new = log.newest(&f, 10).await.unwrap();
        let mut ids: Vec<i64> = new.iter().map(|e| e.id).collect();
        ids.reverse();
        let old = log.after(&f, 0, 10).await.unwrap();
        assert_eq!(ids, old.iter().map(|e| e.id).collect::<Vec<_>>());
        ids
    };
    let any = AccessFilter::default;
    assert_eq!(find(any()).await, [1, 2, 3, 4]);
    let actor = some("ALICE");
    assert_eq!(find(AccessFilter { actor, ..any() }).await, [1, 3]);
    let target = some("s2");
    assert_eq!(find(AccessFilter { target, ..any() }).await, [3, 4]);
    let project = some("p1");
    assert_eq!(find(AccessFilter { project, ..any() }).await, [1, 2, 3]);
    let action = some("export");
    assert_eq!(find(AccessFilter { action, ..any() }).await, [4]);
    let before = Some(3);
    assert_eq!(find(AccessFilter { before, ..any() }).await, [1, 2]);
    let since = some(FUTURE);
    assert!(find(AccessFilter { since, ..any() }).await.is_empty());
    let until = some(PAST);
    assert!(find(AccessFilter { until, ..any() }).await.is_empty());

    let page = log.newest(&any(), 2).await.unwrap();
    assert_eq!((page[0].id, page[1].id), (4, 3));
    let page = log.after(&any(), 1, 2).await.unwrap();
    assert_eq!((page[0].id, page[1].id), (2, 3));
}

async fn how_far_each_log_was_copied_is_kept(log: Access) {
    assert_eq!(log.shipped("access").await.unwrap(), 0);
    log.set_shipped("access", 7).await.unwrap();
    log.set_shipped("access", 9).await.unwrap();
    assert_eq!(log.shipped("access").await.unwrap(), 9);
    assert_eq!(log.shipped("audit").await.unwrap(), 0);
}

// ---- several copies of the server on one database ----

/// Only for a database that several servers may use at once.
async fn several_servers_write_one_log(servers: [patina_server::docs::Docs; 3]) {
    let servers = servers.map(Arc::new);
    at_once(30, |i| {
        let d = servers[i % 3].clone();
        async move {
            let db: Db = Db::new((*d).clone());
            let n = json!({ "n": i });
            db.audit("alice", "did", None, None, n).await.unwrap();
            d.append(look("alice", "s1")).await.unwrap();
        }
    })
    .await;
    let db = Db::new((*servers[0]).clone());
    let audit = db.audit_after(0, 100).await.unwrap();
    let ids: Vec<i64> = audit.iter().map(|e| e.id).collect();
    assert_eq!(ids, (1..=30).collect::<Vec<_>>());
    let all = servers[1].after(&AccessFilter::default(), 0, 100).await;
    let mut prev = String::new();
    for (e, id) in all.unwrap().iter().zip(1..=30) {
        assert_eq!((e.id, &e.hash), (id, &e.hash_after(&prev)));
        prev.clone_from(&e.hash);
    }
    assert!(!prev.is_empty());
}

/// A one-time code is used once, and one holds a project's lock at a time,
/// whichever servers they ask.
async fn several_servers_share_what_is_short_term(servers: [patina_server::docs::Docs; 3]) {
    use patina_server::docs::ShortTerm;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let servers = servers.map(ShortTerm::shared);
    let minute = Duration::from_secs(60);
    servers[0].put("code", "x", &7, minute).await.unwrap();
    let got = at_once(9, |i| {
        let s = servers[i % 3].clone();
        async move { s.take::<i32>("code", "x").await.unwrap() }
    })
    .await;
    assert_eq!(got.iter().flatten().count(), 1);

    let held = Arc::new(AtomicBool::new(false));
    at_once(9, |i| {
        let (s, held) = (servers[i % 3].clone(), held.clone());
        async move {
            let _lock = s.lock("project p").await.unwrap();
            assert!(!held.swap(true, Ordering::SeqCst), "one at a time");
            tokio::time::sleep(Duration::from_millis(5)).await;
            held.store(false, Ordering::SeqCst);
        }
    })
    .await;
    for id in ["2", "1", "3"] {
        servers[0].put("letter", id, &id, minute).await.unwrap();
    }
    servers[1].remove("letter", "3").await.unwrap();
    let letters: Vec<String> = servers[1].take_all("letter").await.unwrap();
    assert_eq!(letters, ["1", "2"]);
    assert!(servers[2].all::<String>("letter").await.unwrap().is_empty());

    servers[1]
        .put("code", "old", &1, Duration::ZERO)
        .await
        .unwrap();
    servers[2].clear(10).await.unwrap();
    assert_eq!(servers[0].get::<i32>("code", "old").await.unwrap(), None);
}

/// Each job goes to one worker and ends once, and nobody undoes what another
/// did, whichever servers they ask.
async fn several_servers_share_one_job_list(servers: [patina_server::docs::Docs; 3]) {
    use patina_server::docs::ShortTerm;
    use patina_server::jobs::Jobs;

    let list = servers[0].shared().unwrap();
    let before = list.new_number().await.unwrap();
    let mut numbers = at_once(9, |i| {
        let list = servers[i % 3].shared().unwrap();
        async move { list.new_number().await.unwrap() }
    })
    .await;
    numbers.sort_unstable();
    numbers.dedup();
    assert_eq!((numbers.len(), numbers[0] > before), (9, true));

    let jobs = tokio::task::spawn_blocking(move || {
        servers.map(|d| {
            let seen = ShortTerm::shared(d.clone());
            Arc::new(Jobs::with_records(1, Arc::new(d), seen).unwrap())
        })
    })
    .await
    .unwrap();
    let spec = JobSpec {
        kind: "detect".into(),
        location: Some("archive".into()),
        ..Default::default()
    };
    let added = at_once(6, |i| {
        let (jobs, spec) = (jobs[i % 3].clone(), spec.clone());
        async move { jobs.run(|j| j.submit_remote(spec).id.clone()).await }
    })
    .await;
    let got = at_once(9, |i| {
        let here = jobs[i % 3].clone();
        let next = jobs[(i + 1) % 3].clone();
        async move {
            let w = format!("w{i}");
            let me = w.clone();
            let claim = here.run(move |j| j.claim(&me, &["archive".into()], &[], &[], None, None));
            let id = claim.await?.id.clone();
            let ends = [here, next].map(|jobs| {
                let (id, w) = (id.clone(), w.clone());
                tokio::spawn(async move {
                    let end = jobs.run(move |j| j.complete(&id, &w, Ok(json!({ "n": 1 }))));
                    end.await.is_ok()
                })
            });
            let [a, b] = ends;
            assert!(a.await.unwrap() != b.await.unwrap(), "it ends once");
            Some(id)
        }
    })
    .await;
    let mut got: Vec<String> = got.into_iter().flatten().collect();
    let mut added = added;
    got.sort();
    added.sort();
    assert_eq!(got, added);
    let old = list.job(&got[0]).await.unwrap().unwrap();
    assert_eq!((old.row.state.as_str(), old.version), ("done", 3));
    let late = patina_server::records::SharedJob { version: 2, ..old };
    assert!(!list.change(&late).await.unwrap());
}

/// The archive in the database answers as the one in a folder does, and what
/// two servers store or delete at once is counted right.
async fn several_servers_share_one_dicom_archive(servers: [patina_server::docs::Docs; 3]) {
    use patina_dicom_store::{DicomStore, Error, NativeStore, Outcome};
    use patina_radiology::testing::{Phantom, write_phantom};
    use patina_server::docs::Archive;

    let work = move || {
        let dir = tempfile::tempdir().unwrap();
        let series = |n: i32, slices| {
            let p = Phantom {
                slices,
                series_uid: format!("1.2.826.0.1.3680043.10.1234.{n}"),
                description: format!("Series {n}"),
                series_number: n,
                // Issue 919: one series doesn't say whose it is.
                nameless: n == 2,
                ..Phantom::default()
            };
            let made = write_phantom(&dir.path().join(n.to_string()), &p).unwrap();
            let files: Vec<Vec<u8>> = made.iter().map(|f| std::fs::read(f).unwrap()).collect();
            (p.series_uid, files)
        };
        let (a, fa) = series(1, 6);
        let (b, fb) = series(2, 3);
        let folder = NativeStore::open(dir.path().join("archive")).unwrap();
        let [x, y, z] = servers.map(Archive::new);

        for f in fa.iter().chain(&fb) {
            folder.store(f).unwrap();
        }
        std::thread::scope(|s| {
            for (i, f) in fa.iter().chain(&fb).enumerate() {
                let to = [&x, &y, &z][i % 3];
                s.spawn(move || assert_eq!(to.store(f).unwrap().outcome, Outcome::Stored));
            }
        });
        assert_eq!(y.store(&fa[0]).unwrap().outcome, Outcome::Unchanged);
        let study = &folder.studies().unwrap()[0].study_instance_uid;
        assert_eq!(x.study(study).unwrap().patient_id, "PHANTOM-001");
        let same = || {
            assert_eq!(x.studies().unwrap(), folder.studies().unwrap());
            assert_eq!(y.study(study).unwrap(), folder.study(study).unwrap());
            assert_eq!(z.series(study).unwrap(), folder.series(study).unwrap());
            for s in folder.series(study).unwrap() {
                let uid = &s.series_instance_uid;
                assert_eq!(x.instances(uid).unwrap(), folder.instances(uid).unwrap());
            }
        };
        same();

        // Replaced on one server, while another has the old one at hand.
        let one = folder.instances(&a).unwrap().remove(0).sop_instance_uid;
        assert!(fa.contains(&x.retrieve(&one).unwrap()));
        let mut other = folder.retrieve(&one).unwrap();
        *other.last_mut().unwrap() ^= 1;
        for store in [&folder as &dyn DicomStore, &y] {
            assert_eq!(store.store(&other).unwrap().outcome, Outcome::Replaced);
        }
        assert!(x.retrieve(&one).unwrap() == other);
        assert_eq!(z.instance(&one).unwrap(), folder.instance(&one).unwrap());
        same();

        for store in [&folder as &dyn DicomStore, &z] {
            assert_eq!(store.delete_instance(&one).unwrap(), 1);
            assert!(matches!(store.retrieve(&one), Err(Error::NotFound(_))));
            assert!(matches!(
                store.delete_instance(&one),
                Err(Error::NotFound(_))
            ));
        }
        same();
        for store in [&folder as &dyn DicomStore, &x] {
            assert_eq!(store.delete_series(&b).unwrap(), 3);
            assert!(matches!(store.instances(&b), Err(Error::NotFound(_))));
        }
        same();
        for store in [&folder as &dyn DicomStore, &y] {
            assert_eq!(store.delete_study(study).unwrap(), 5);
            assert!(matches!(store.study(study), Err(Error::NotFound(_))));
            assert!(matches!(store.delete_study(study), Err(Error::NotFound(_))));
        }
        same_empty(&x, &folder);
    };
    fn same_empty(a: &dyn DicomStore, b: &dyn DicomStore) {
        assert!(a.studies().unwrap().is_empty() && b.studies().unwrap().is_empty());
    }
    tokio::task::spawn_blocking(work).await.unwrap();
}

/// How many files the kinds of record that need them have, by kind.
fn files_in(dir: &std::path::Path) -> std::collections::BTreeMap<String, usize> {
    let kinds = std::fs::read_dir(dir).into_iter().flatten().flatten();
    kinds
        .map(|k| {
            let name = k.file_name().into_string().unwrap();
            (name, std::fs::read_dir(k.path()).unwrap().count())
        })
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// Every way to add something to a slide, while others remove it.
async fn a_slide_removed_while_it_changes_leaves_nothing(
    d: patina_server::docs::Docs,
    dir: &std::path::Path,
) {
    use patina_server::docs::Projects;
    let servers: [Contents; 2] = [
        Arc::new(Projects::new(d.another_server())),
        Arc::new(Projects::new(d.clone())),
    ];
    let p = servers[0].create(None, "P", "", "alice").await.unwrap();
    let mut stores = Vec::new();
    for s in &servers {
        stores.push(s.open(&p.place, "alice").await.unwrap());
    }
    for round in 0..5 {
        let s = &stores[0];
        let a = s.add_slide(&p.id, slide("a")).await.unwrap();
        let b = s.add_slide(&p.id, slide("b")).await.unwrap();
        at_once(12, |i| {
            let (s, p) = (stores[i % 2].clone(), p.id.clone());
            let (a, b) = (a.clone(), b.clone());
            async move {
                tokio::time::sleep(std::time::Duration::from_millis((i * round) as u64)).await;
                let one = std::slice::from_ref(&a);
                let big = "x".repeat(300 << 10);
                let record = json!({
                    "fixed": b, "moving": a, "method": "manual", "details": big,
                    "transform": { "kind": "identity" },
                });
                let points = json!({
                    "fixed": a, "moving": b,
                    "points": [{ "fixed": [1.0, 2.0], "moving": [3.0, 4.0] }],
                });
                let done = match i {
                    0 => s.save_detections(&p, &a, Some(vec![1; 9])).await,
                    1 => s.set_thumbnail(&p, &a, b"png").await,
                    2 => s.save_notes(&p, &a, Some(big)).await,
                    3 => s.save_display(&p, one, Some(&Default::default())).await,
                    4 => s.set_metadata(&p, one, "phi", &[("k".into(), big)]).await,
                    5 => {
                        let rows = [(a, vec![("k".to_owned(), big)])];
                        s.replace_metadata_source(&p, "csv", &rows).await
                    }
                    6 => {
                        let r = serde_json::from_value(record).unwrap();
                        s.save_registration(&p, &r).await.map(|_| ())
                    }
                    7 => {
                        let c = serde_json::from_value(points).unwrap();
                        s.save_check_points(&p, &c).await
                    }
                    8 => {
                        let set = json!({ "features": [], "note": big });
                        s.save_annotations(&p, &a, set, 0).await.map(|_| ())
                    }
                    9 => s.tag_slides(&p, one, &["t".into()], &[]).await,
                    _ => s.remove_slides(&p, one).await.map(|_| ()),
                };
                if let Err(e) = done {
                    assert!(matches!(e, PatinaError::NotFound(_)), "change {i}: {e}");
                }
            }
        })
        .await;
        assert_eq!(s.count_slides(&p.id).await.unwrap(), 1);
        assert!(s.list_registrations(&p.id).await.unwrap().is_empty());
        assert!(s.list_check_points(&p.id).await.unwrap().is_empty());
        let left = d.kinds_about(&a).await.unwrap();
        assert!(left.is_empty(), "{left:?}");
        s.remove_slides(&p.id, &[b]).await.unwrap();
    }
    let left = files_in(dir);
    // The trash keeps one file of each kind for a slide, and no others.
    let kept = |(kind, n): (&String, &usize)| match &**kind {
        "trash" => true,
        "detections" | "thumbnails" => *n <= 5,
        _ => false,
    };
    assert!(left.iter().all(kept), "{left:?}");
    assert!(!stores[0].list_trash(&p.id).await.unwrap().is_empty());
}

/// Large texts go to files; none stays when nothing names it any more.
async fn no_file_is_left_behind(d: patina_server::docs::Docs, dir: &std::path::Path) {
    let files = || files_in(dir).values().sum::<usize>();
    let db = Db::new(d);
    let big = "x".repeat(1 << 20);
    for r in [1, 2, 2, 3] {
        db.add_revision("p", "s", r, "alice", None, 1, &big)
            .await
            .unwrap();
    }
    db.insert_figure("f", "p", "F", "alice", &big)
        .await
        .unwrap();
    db.insert_finding("f", "p", "alice", &big).await.unwrap();
    assert_eq!(files(), 5);
    assert_eq!(db.update_figure("f", 9, "F", &big).await.unwrap(), None);
    assert_eq!(db.update_figure("f", 1, "F", &big).await.unwrap(), Some(2));
    assert_eq!(files(), 5);
    let back = db.figure("p", "f").await.unwrap().unwrap();
    assert!(back.definition == big);
    db.prune_revisions("p", "s", 1).await.unwrap();
    db.delete_figure("f").await.unwrap();
    db.delete_project_findings("p").await.unwrap();
    assert_eq!(files(), 1);
}

/// The named tests, each on something empty from `$open`: an async function
/// that returns it and what must live as long as it.
macro_rules! each_must {
    ($open:path: $($test:ident),+ $(,)?) => {
        $(
            #[test]
            fn $test() {
                let rt = tokio::runtime::Runtime::new().unwrap();
                rt.block_on(async {
                    let (db, _keep) = $open().await;
                    super::$test(db).await;
                });
            }
        )+
    };
}

/// Every test above but those of the projects' contents, for a database's
/// other three parts.
macro_rules! every_database_must {
    ($db:path, $jobs:path, $access:path) => {
        each_must!($db:
            users_are_found_by_id_and_by_login_in_any_case,
            a_login_is_taken_once_and_must_be_plain,
            only_one_of_many_gets_a_new_login,
            a_new_password_ends_the_other_sign_ins,
            a_single_sign_on_identity_belongs_to_one_person,
            a_token_works_until_it_ends,
            groups_and_who_is_in_them,
            a_provider_manages_only_the_memberships_it_made,
            a_removed_project_takes_what_hangs_on_it,
            a_project_is_shared_with_people_and_groups,
            what_others_did_is_new_until_seen,
            who_finished_reading_which_slide,
            a_request_for_access_waits_for_an_answer,
            the_newest_opened_slides_are_kept,
            terms_keep_the_first_time_they_were_accepted,
            annotation_versions_newest_first,
            a_large_annotation_version_is_kept_whole,
            a_phi_status_is_the_files_wherever_it_is_shown,
            the_more_careful_phi_status_wins_when_a_slide_is_linked,
            a_phi_status_set_while_a_slide_is_linked_is_kept,
            image_links_follow_the_projects_slides,
            the_audit_log_pages_both_ways,
            no_audit_entry_is_lost_when_many_write_at_once,
            ending_an_ai_approval_ends_its_tokens,
            a_dicom_study_has_one_first_holder,
            a_public_dicom_study_is_remembered,
            a_stale_figure_is_refused,
            a_stale_finding_is_refused,
            guests_are_finished_when_no_sign_in_is_left,
            only_personal_projects_expire,
            annotation_sizes_add_up_per_person,
            studies_and_their_reads,
            views_come_back_oldest_first,
            workflows_and_who_has_which_case,
        );
        each_must!($jobs:
            a_job_is_kept_as_it_got_on,
            removed_and_old_jobs_stay_away,
        );
        each_must!($access:
            each_access_entry_follows_the_one_before,
            the_access_log_is_searched_and_paged_both_ways,
            how_far_each_log_was_copied_is_kept,
        );
    };
}

/// The tests of the projects' contents.
macro_rules! every_projects_contents_must {
    ($contents:path) => {
        each_must!($contents:
            a_project_is_made_opened_and_set_aside,
            a_change_is_recorded_as_made_by_who_made_it,
            slides_keep_what_was_said_about_them,
            stale_annotations_are_refused,
            a_large_set_of_detections_is_kept_whole,
            a_removed_slide_goes_to_the_trash_with_its_annotations,
            a_removed_prediction_layer_goes_to_the_trash,
            a_removed_slide_comes_back_whole,
            a_deleted_dataset_or_tag_comes_back,
            patient_tables_are_kept_whole,
            scans_are_kept_by_dataset,
            a_slide_added_again_loses_nothing_to_the_trash,
            a_file_is_one_slide_wherever_it_moves,
            a_slides_own_fields_are_changed,
            a_deleted_dataset_or_tag_is_off_every_slide,
            pairs_keep_their_order_and_source,
            notes_and_display_settings_are_kept,
            a_registration_goes_with_its_slides,
        );
    };
}

// ---- the databases ----

mod sqlite {
    use super::*;

    async fn open() -> (Db, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Db::open(dir.path()).unwrap(), dir)
    }

    async fn contents() -> (Contents, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Arc::new(SqliteProjects::new(dir.path()).unwrap()), dir)
    }

    async fn jobs() -> (JobList, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let jobs = SqliteJobs::open(&dir.path().join("jobs.db")).unwrap();
        (Arc::new(jobs), dir)
    }

    async fn access() -> (Access, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Arc::new(SqliteAccess::open(dir.path()).unwrap()), dir)
    }

    every_database_must!(open, jobs, access);
    every_projects_contents_must!(contents);
}

/// The document version of the records, on the simplest driver.
mod documents {
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;
    use patina_core::Result;
    use patina_server::docs::memory::Memory;
    use patina_server::docs::{Doc, Docs, Driver, Folder, Op, Projects, Query};

    fn docs() -> (Docs, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Docs::new(Memory::default(), Folder::new(dir.path())), dir)
    }

    async fn open() -> (Db, tempfile::TempDir) {
        let (d, dir) = docs();
        (Db::new(d), dir)
    }

    async fn contents() -> (Contents, tempfile::TempDir) {
        let (d, dir) = docs();
        (Arc::new(Projects::new(d)), dir)
    }

    async fn jobs() -> (JobList, tempfile::TempDir) {
        let (d, dir) = docs();
        (Arc::new(d), dir)
    }

    async fn access() -> (Access, tempfile::TempDir) {
        let (d, dir) = docs();
        (Arc::new(d), dir)
    }

    every_database_must!(open, jobs, access);
    every_projects_contents_must!(contents);

    /// A database where another change goes through just before one of
    /// the calls: the one that `before` counts down to.
    struct Between {
        db: Arc<Memory>,
        before: AtomicUsize,
        other: Box<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>,
    }

    impl Between {
        async fn step(&self) {
            // Past zero it wraps to a number no test counts down from.
            if self.before.fetch_sub(1, Ordering::SeqCst) == 0 {
                (self.other)().await;
            }
        }
    }

    #[async_trait::async_trait]
    impl Driver for Between {
        async fn get(&self, kind: &'static str, ids: Vec<String>) -> Result<Vec<Doc>> {
            self.step().await;
            self.db.get(kind, ids).await
        }

        async fn find(&self, kind: &'static str, q: Query) -> Result<Vec<Doc>> {
            self.step().await;
            self.db.find(kind, q).await
        }

        async fn count(&self, kind: &'static str, q: Query) -> Result<usize> {
            self.step().await;
            self.db.count(kind, q).await
        }

        async fn commit(&self, ops: Vec<Op>, rev: i64) -> Result<bool> {
            self.step().await;
            self.db.commit(ops, rev).await
        }
    }

    type Change = fn(Docs) -> Pin<Box<dyn Future<Output = ()> + Send>>;

    /// Make `first`, make `one` with `other` going through before any one of
    /// its steps, and look with `check`. Then the other way round.
    fn at_any_moment(first: Change, one: Change, other: Change, check: Change) {
        let dir = tempfile::tempdir().unwrap();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for (one, other) in [(one, other), (other, one)] {
                for before in 0.. {
                    let db = Arc::new(Memory::default());
                    let ran = Arc::new(AtomicBool::new(false));
                    let plain = || {
                        let d = Between {
                            db: db.clone(),
                            before: AtomicUsize::new(usize::MAX),
                            other: Box::new(|| Box::pin(async {})),
                        };
                        Docs::new(d, Folder::new(dir.path()))
                    };
                    first(plain()).await;
                    let (d, runs) = (plain(), ran.clone());
                    let d = Between {
                        db: db.clone(),
                        before: AtomicUsize::new(before),
                        other: Box::new(move || {
                            runs.store(true, Ordering::SeqCst);
                            other(d.clone())
                        }),
                    };
                    one(Docs::new(d, Folder::new(dir.path()))).await;
                    if !ran.load(Ordering::SeqCst) {
                        assert!(before > 2, "there are several steps");
                        break;
                    }
                    check(plain()).await;
                }
            }
        });
    }

    #[test]
    fn a_phi_status_set_at_any_moment_of_linking_is_kept() {
        at_any_moment(
            |_| Box::pin(async {}),
            |d| {
                Box::pin(async {
                    let s = ["s".to_owned()];
                    let db = Db::new(d);
                    db.set_phi("p", &s, "contains_phi", "alice").await.unwrap();
                })
            },
            |d| {
                Box::pin(async {
                    let l = [("s".to_owned(), "/a.svs".to_owned())];
                    Db::new(d).link_images("p", &l).await.unwrap();
                })
            },
            |d| {
                Box::pin(async {
                    let phi = Db::new(d).phi("p", "s").await.unwrap();
                    assert_eq!(phi, "contains_phi");
                })
            },
        );
    }

    #[test]
    fn a_study_deleted_while_it_is_read_takes_the_read_along() {
        at_any_moment(
            |d| {
                Box::pin(async {
                    let s = Study {
                        id: "s1".into(),
                        ..Study::default()
                    };
                    Db::new(d).save_study(&s).await.unwrap();
                })
            },
            |d| Box::pin(async { Db::new(d).delete_study("s1").await.unwrap() }),
            // Refused when the study is gone.
            |d| {
                Box::pin(async {
                    let _ = Db::new(d).put_study_read("s1", &Read::default()).await;
                })
            },
            |d| {
                Box::pin(async {
                    let db = Db::new(d);
                    assert!(db.study("s1").await.unwrap().is_none());
                    assert!(db.study_reads("s1").await.unwrap().is_empty());
                })
            },
        );
    }

    #[test]
    fn a_workflow_deleted_while_cases_are_given_takes_them_along() {
        at_any_moment(
            |d| {
                Box::pin(async {
                    let w = workflow("w1", "p1", &["bob"]);
                    Db::new(d).save_workflow(&w).await.unwrap();
                })
            },
            |d| Box::pin(async { Db::new(d).delete_workflow("w1").await.unwrap() }),
            // Refused when the workflow is gone.
            |d| {
                Box::pin(async {
                    let one = ["c1".to_owned()];
                    let _ = Db::new(d).assign("w1", &one, Some("alice"), "bob").await;
                })
            },
            |d| {
                Box::pin(async {
                    let db = Db::new(d);
                    assert!(db.workflow("w1").await.unwrap().is_none());
                    assert!(db.assignments("w1").await.unwrap().is_empty());
                })
            },
        );
    }

    #[test]
    fn several_servers_write_one_log() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (d, _dir) = docs();
            let servers = [d.another_server(), d.another_server(), d];
            super::several_servers_write_one_log(servers.clone()).await;
            super::several_servers_share_what_is_short_term(servers.clone()).await;
            super::several_servers_share_one_job_list(servers.clone()).await;
            super::several_servers_share_one_dicom_archive(servers).await;
        });
    }

    #[test]
    fn no_file_is_left_behind() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (d, dir) = docs();
            super::no_file_is_left_behind(d, dir.path()).await;
        });
    }

    #[test]
    fn a_slide_removed_while_it_changes_leaves_nothing() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (d, dir) = docs();
            super::a_slide_removed_while_it_changes_leaves_nothing(d, dir.path()).await;
        });
    }
}

/// The same on a real MongoDB, or Firestore in its MongoDB-compatible form.
/// Each test makes a database of its own at `PATINA_TEST_MONGODB`, such as
/// `mongodb://127.0.0.1:27017/?replicaSet=rs0`. With `PATINA_TEST_DATABASE`
/// they share the one of that name, as on Firestore, where a database has to
/// be made beforehand (`scripts/gcp-firestore-test.mjs`).
#[cfg(feature = "firestore")]
mod mongodb {
    use super::*;
    use patina_server::docs::{Docs, Folder, Projects, mongo::Mongo};

    async fn docs() -> (Docs, tempfile::TempDir) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let uri = std::env::var("PATINA_TEST_MONGODB").expect(
            "set PATINA_TEST_MONGODB to the address of a MongoDB, or leave out the feature firestore",
        );
        let mine = format!(
            "patina-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        );
        let dir = tempfile::tempdir().unwrap();
        let mongo = match std::env::var("PATINA_TEST_DATABASE") {
            Ok(name) => Mongo::share(&uri, &name, &format!("{mine}-")).await,
            Err(_) => Mongo::open(&uri, &mine).await,
        };
        (Docs::new(mongo.unwrap(), Folder::new(dir.path())), dir)
    }

    async fn open() -> (Db, tempfile::TempDir) {
        let (d, dir) = docs().await;
        (Db::new(d), dir)
    }

    async fn contents() -> (Contents, tempfile::TempDir) {
        let (d, dir) = docs().await;
        (Arc::new(Projects::new(d)), dir)
    }

    async fn jobs() -> (JobList, tempfile::TempDir) {
        let (d, dir) = docs().await;
        (Arc::new(d), dir)
    }

    async fn access() -> (Access, tempfile::TempDir) {
        let (d, dir) = docs().await;
        (Arc::new(d), dir)
    }

    every_database_must!(open, jobs, access);
    every_projects_contents_must!(contents);

    /// As on Google Cloud, where a server's own disk is empty at every start.
    /// Its files go to `PATINA_TEST_FILES`, such as `gs://BUCKET/FOLDER`.
    #[test]
    fn a_server_starts_again_with_an_empty_data_folder() {
        use patina_server::{Config, Server, cli, stores::DatabaseConfig, wait};

        let here = tempfile::tempdir().unwrap();
        let files = std::env::var("PATINA_TEST_FILES")
            .unwrap_or_else(|_| here.path().display().to_string());
        let name = std::env::var("PATINA_TEST_DATABASE")
            .unwrap_or_else(|_| format!("patina-test-{}-again", std::process::id()));
        let start = || {
            let data = tempfile::tempdir().unwrap();
            let toml = format!(
                "[database]\nbackend = 'mongodb'\naddress_env = 'PATINA_TEST_MONGODB'\nname = '{name}'\nfiles = '{files}'\n",
            );
            std::fs::write(data.path().join("server.toml"), &toml).unwrap();
            let section: toml::Table = toml.parse().unwrap();
            let database: DatabaseConfig = section["database"].clone().try_into().unwrap();
            let cfg = Config {
                data_dir: data.path().to_owned(),
                database: database.clone(),
                ..Config::default()
            };
            let contents = database.open(data.path()).unwrap().contents().unwrap();
            (Server::new(cfg).unwrap(), contents, data)
        };
        let (first, contents, data) = start();
        let run = |words: &str| {
            let mut args = vec!["--data".to_owned(), data.path().display().to_string()];
            args.extend(words.split(' ').map(str::to_owned));
            assert_eq!(cli::server_main(args), 0, "{words}");
        };
        run("group add lab --level private");
        run("access-log verify");
        let lab = wait(first.db.list_groups()).unwrap();
        assert!(lab.iter().any(|g| g.name == "lab"), "{lab:?}");
        wait(first.db.create_user("alice", "", None, false)).unwrap();
        // Too large for a document, so it is a file.
        let large = json!({ "features": [], "note": "x".repeat(600_000) });
        let (place, p, a) = wait(async {
            let p = contents.create(None, "P", "", "alice").await.unwrap();
            let s = contents.open(&p.place, "alice").await.unwrap();
            let id = p.id;
            let a = s.add_slide(&id, slide("a")).await.unwrap();
            let saved = s.save_annotations(&id, &a, large.clone(), 0).await;
            assert_eq!(saved.unwrap(), 1);
            (p.place, id, a)
        });
        for f in ["server.db", "jobs.db", "access.db"] {
            assert!(!data.path().join(f).exists(), "{f}");
        }
        drop((first, contents, data));

        let (second, contents, _data) = start();
        assert!(wait(second.db.login_exists("alice")).unwrap());
        let kept = wait(async {
            let s = contents.open(&place, "alice").await.unwrap();
            s.load_annotations(&p, &a).await.unwrap()
        });
        assert!(kept.features == large);
    }

    /// Not a check, but how long things take, for `planning/google-cloud.md`.
    #[test]
    #[ignore = "measures; run it by name with --ignored --nocapture"]
    fn how_long_things_take() {
        use std::time::Instant;

        tokio::runtime::Runtime::new().unwrap().block_on(async {
            // With all indexes, as a server does, and then again.
            let uri = std::env::var("PATINA_TEST_MONGODB").unwrap();
            let name = std::env::var("PATINA_TEST_DATABASE")
                .unwrap_or_else(|_| format!("patina-test-{}-start", std::process::id()));
            let start = Instant::now();
            Mongo::open(&uri, &name).await.unwrap();
            let first_start = start.elapsed().as_secs_f64();
            let start = Instant::now();
            Mongo::open(&uri, &name).await.unwrap();
            let next_start = start.elapsed().as_secs_f64();

            let (d, _dir) = docs().await;
            // A few to open the connections.
            for _ in 0..3 {
                d.append(look("alice", "s0")).await.unwrap();
            }
            let start = Instant::now();
            for _ in 0..20 {
                d.append(look("alice", "s1")).await.unwrap();
            }
            let one = start.elapsed().as_secs_f64() / 20.0;
            let start = Instant::now();
            at_once(100, |_| {
                let d = d.clone();
                async move { d.append(look("alice", "s1")).await.unwrap() }
            })
            .await;
            let many = 100.0 / start.elapsed().as_secs_f64();

            let all = Projects::new(d);
            let p = all.create(None, "P", "", "alice").await.unwrap();
            let s = all.open(&p.place, "alice").await.unwrap();
            let start = Instant::now();
            for i in 0..20 {
                let new = slide(&format!("s{i}"));
                s.add_slide(&p.id, new).await.unwrap();
            }
            let add = start.elapsed().as_secs_f64() / 20.0;
            let start = Instant::now();
            for _ in 0..20 {
                let q = patina_core::project::SlideQuery::default();
                s.query_slides(&p.id, &q).await.unwrap();
            }
            let list = start.elapsed().as_secs_f64() / 20.0;
            let ms = |s: f64| (s * 1000.0).round();
            println!(
                "measured {}",
                json!({
                    "first_start_s": first_start.round(),
                    "next_start_ms": ms(next_start),
                    "access_log_entry_ms": ms(one),
                    "access_log_entries_a_second": many.round(),
                    "add_slide_ms": ms(add),
                    "list_20_slides_ms": ms(list),
                })
            );
        });
    }

    #[test]
    fn several_servers_write_one_log() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (d, _dir) = docs().await;
            let servers = [d.another_server(), d.another_server(), d];
            super::several_servers_write_one_log(servers.clone()).await;
            super::several_servers_share_what_is_short_term(servers.clone()).await;
            super::several_servers_share_one_job_list(servers.clone()).await;
            super::several_servers_share_one_dicom_archive(servers).await;
        });
    }

    #[test]
    fn no_file_is_left_behind() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (d, dir) = docs().await;
            super::no_file_is_left_behind(d, dir.path()).await;
        });
    }

    #[test]
    fn a_slide_removed_while_it_changes_leaves_nothing() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (d, dir) = docs().await;
            super::a_slide_removed_while_it_changes_leaves_nothing(d, dir.path()).await;
        });
    }
}

/// The same on a real PostgreSQL. Each test makes a schema of its own in the
/// database at `PATINA_TEST_POSTGRES`, such as
/// `postgres://postgres:test@127.0.0.1:5432/postgres?sslmode=disable`.
#[cfg(feature = "postgres")]
mod postgres {
    use super::*;
    use patina_server::docs::memory::Memory;
    use patina_server::docs::{
        Body, Change, Doc, Docs, Driver, Folder, Op, Projects, Query, Was, postgres::Postgres,
    };
    use serde_json::json;

    async fn database() -> Postgres {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let address = std::env::var("PATINA_TEST_POSTGRES").expect(
            "set PATINA_TEST_POSTGRES to the address of a PostgreSQL, or leave out the feature postgres",
        );
        let name = format!(
            "patina-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        );
        Postgres::open(&address, &name, None).await.unwrap()
    }

    async fn docs() -> (Docs, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Docs::new(database().await, Folder::new(dir.path())), dir)
    }

    async fn open() -> (Db, tempfile::TempDir) {
        let (d, dir) = docs().await;
        (Db::new(d), dir)
    }

    async fn contents() -> (Contents, tempfile::TempDir) {
        let (d, dir) = docs().await;
        (Arc::new(Projects::new(d)), dir)
    }

    async fn jobs() -> (JobList, tempfile::TempDir) {
        let (d, dir) = docs().await;
        (Arc::new(d), dir)
    }

    async fn access() -> (Access, tempfile::TempDir) {
        let (d, dir) = docs().await;
        (Arc::new(d), dir)
    }

    every_database_must!(open, jobs, access);
    every_projects_contents_must!(contents);

    fn op(id: &str, was: Was, change: Change) -> Op {
        Op {
            kind: "slide",
            id: id.into(),
            was,
            change,
        }
    }

    fn body(v: serde_json::Value) -> Change {
        let serde_json::Value::Object(b) = v else {
            unreachable!()
        };
        Change::Put(b)
    }

    /// Every question gets the answer that the driver in memory gives.
    #[test]
    fn questions_are_answered_as_in_memory() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let dbs: [Box<dyn Driver>; 2] =
                [Box::new(Memory::default()), Box::new(database().await)];
            let rows = [
                json!({ "project": "p", "seq": 2, "case": "b", "tags": ["x", "y"], "at": "2026-01-02" }),
                json!({ "project": "p", "seq": 10, "case": "B", "tags": [], "at": "2026-01-10" }),
                json!({ "project": "p", "seq": 1, "case": "é", "tags": ["y"], "noted": true }),
                json!({ "project": "q", "seq": 3, "case": "a-b", "tags": ["x'\"$1"], "at": null }),
                json!({ "project": "q", "seq": 4.5, "case": "a a", "text": "NUL \0 \u{E000}0" }),
                json!({ "project": 5, "seq": -1, "case": "", "at": 7, "big": i64::MAX }),
            ];
            let list = |f: fn() -> Query| f;
            let questions = [
                list(|| Query::all().by("seq")),
                || Query::all().by("case"),
                || Query::all().latest("case"),
                || Query::all().latest("seq").limit(2),
                || Query::all().by("seq").limit(0),
                || Query::of("project", "p").by("seq"),
                || Query::of("project", 5),
                || Query::of("tags", "y").by("seq"),
                || Query::of("tags", "x'\"$1"),
                || Query::of("noted", true).and("project", "p"),
                || Query::of("missing", "p"),
                || Query::of("text", "NUL \0 \u{E000}0"),
                || Query::of("project", "p").above("seq", 1).below("seq", 10),
                || Query::all().from("at", "2026-01-02").by("seq"),
                || Query::all().below("at", "2026-01-1").by("seq"),
                || Query::all().above("at", 0),
                || Query::all().by("seq").without(&["tags", "text", "none"]),
            ];
            let mut said: Vec<Vec<Vec<Doc>>> = Vec::new();
            for db in &dbs {
                let ops = rows.iter().enumerate().map(|(i, r)| {
                    op(&format!("id|{i}"), Was::Missing, body(r.clone()))
                });
                assert!(db.commit(ops.collect(), 1).await.unwrap());
                let mut answers = Vec::new();
                for q in questions {
                    let found = db.find("slide", q()).await.unwrap();
                    if q().limit.is_none() {
                        assert_eq!(db.count("slide", q()).await.unwrap(), found.len());
                    }
                    answers.push(found);
                }
                said.push(answers);
            }
            for (i, (a, b)) in said[0].iter().zip(&said[1]).enumerate() {
                assert_eq!(a, b, "question {i}");
            }
            // A field that is looked up as one value must not become a list:
            // it would not be found.
            let wrong = op("w", Was::Any, body(json!({ "project": ["p"] })));
            assert!(dbs[1].commit(vec![wrong], 2).await.is_err());
        });
    }

    /// Of many commits that read the same, one goes through; and commits of
    /// the same documents in any order do not lock each other out.
    #[test]
    fn a_commit_goes_through_whole_or_not_at_all() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let db = Arc::new(database().await);
            let v = |n: i64| body(json!({ "seq": n }));
            let first = ["a", "b"].map(|id| op(id, Was::Missing, v(0)));
            assert!(db.commit(first.to_vec(), 1).await.unwrap());
            for (ops, why) in [
                (
                    vec![op("a", Was::At(1), v(1)), op("b", Was::At(9), v(1))],
                    "b changed",
                ),
                (
                    vec![op("a", Was::At(1), v(1)), op("b", Was::Missing, v(1))],
                    "b is there",
                ),
                (
                    vec![
                        op("a", Was::At(1), v(1)),
                        op("c", Was::At(1), Change::Delete),
                    ],
                    "c is not",
                ),
                (
                    vec![op("a", Was::At(1), v(1)), op("c", Was::At(1), Change::Hold)],
                    "c is not",
                ),
            ] {
                assert!(!db.commit(ops, 5).await.unwrap(), "{why}");
            }
            let same = db.find("slide", Query::all()).await.unwrap();
            assert!(same.iter().all(|d| d.rev == 1), "{same:?}");

            let mut all = tokio::task::JoinSet::new();
            for n in 0..40 {
                let db = db.clone();
                let mut ops = vec![
                    op("a", Was::At(1), v(n)),
                    op("b", Was::At(1), Change::Hold),
                    op("new", Was::Missing, v(n)),
                ];
                if n % 2 == 0 {
                    ops.reverse();
                }
                all.spawn(async move { db.commit(ops, 100 + n).await.unwrap() });
            }
            let done = all.join_all().await;
            assert_eq!(done.iter().filter(|d| **d).count(), 1);
            let now = db.find("slide", Query::all()).await.unwrap();
            assert_eq!(now.len(), 3);
            assert!(now.iter().all(|d| d.rev == now[0].rev), "{now:?}");

            let gone = ["a", "new", "never"].map(|id| op(id, Was::Any, Change::Delete));
            assert!(db.commit(gone.to_vec(), 200).await.unwrap());
            let left: Vec<Doc> = db.find("slide", Query::all()).await.unwrap();
            assert_eq!(left.len(), 1);
            assert_eq!(left[0].body, Body::from_iter([("seq".into(), json!(0))]));
        });
    }

    /// As when the database is restarted under a running server.
    #[test]
    fn a_connection_that_ended_is_made_again() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let db = Arc::new(database().await);
            let put = |rev| op("a", Was::Any, body(json!({ "seq": rev })));
            assert!(db.commit(vec![put(1)], 1).await.unwrap());
            for rev in 2..6 {
                db.end_connections().await.unwrap();
                assert_eq!(db.count("slide", Query::all()).await.unwrap(), 1);
                db.end_connections().await.unwrap();
                assert!(db.commit(vec![put(rev)], rev).await.unwrap());
            }
        });
    }

    /// Everything but the large pieces is in the database.
    #[test]
    fn a_server_starts_again_with_an_empty_data_folder() {
        use patina_server::{Config, Server, cli, stores::DatabaseConfig, wait};

        let files = tempfile::tempdir().unwrap();
        let start = || {
            let data = tempfile::tempdir().unwrap();
            let toml = format!(
                "[database]\nbackend = 'postgres'\naddress_env = 'PATINA_TEST_POSTGRES'\nname = 'patina-test-{}-again'\nfiles = '{}'\n",
                std::process::id(),
                files.path().display(),
            );
            std::fs::write(data.path().join("server.toml"), &toml).unwrap();
            let section: toml::Table = toml.parse().unwrap();
            let database: DatabaseConfig = section["database"].clone().try_into().unwrap();
            let cfg = Config {
                data_dir: data.path().to_owned(),
                database,
                ..Config::default()
            };
            (Server::new(cfg).unwrap(), data)
        };
        let (first, data) = start();
        let run = |words: &str| {
            let mut args = vec!["--data".to_owned(), data.path().display().to_string()];
            args.extend(words.split(' ').map(str::to_owned));
            assert_eq!(cli::server_main(args), 0, "{words}");
        };
        run("group add lab --level private");
        run("access-log verify");
        let lab = wait(first.db.list_groups()).unwrap();
        assert!(lab.iter().any(|g| g.name == "lab"), "{lab:?}");
        wait(first.db.create_user("alice", "", None, false)).unwrap();
        for f in ["server.db", "jobs.db", "access.db"] {
            assert!(!data.path().join(f).exists(), "{f}");
        }
        drop((first, data));

        let (second, _data) = start();
        assert!(wait(second.db.login_exists("alice")).unwrap());
    }

    #[test]
    fn several_servers_write_one_log() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (d, _dir) = docs().await;
            let servers = [d.another_server(), d.another_server(), d];
            super::several_servers_write_one_log(servers.clone()).await;
            super::several_servers_share_what_is_short_term(servers.clone()).await;
            super::several_servers_share_one_job_list(servers.clone()).await;
            super::several_servers_share_one_dicom_archive(servers).await;
        });
    }

    #[test]
    fn no_file_is_left_behind() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (d, dir) = docs().await;
            super::no_file_is_left_behind(d, dir.path()).await;
        });
    }

    #[test]
    fn a_slide_removed_while_it_changes_leaves_nothing() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (d, dir) = docs().await;
            super::a_slide_removed_while_it_changes_leaves_nothing(d, dir.path()).await;
        });
    }
}
