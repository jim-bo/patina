//! DICOMweb on a project (docs/dicom-server.md, step S2): STOW-RS stores
//! phantom CT files, WADO-RS gives back the same bytes and their metadata,
//! and project permissions decide who may do either.
//!
//! When `PATINA_TEST_ORTHANC` names an Orthanc server with the DICOMweb
//! plugin, the same files also go to Orthanc's `/dicom-web`, and the two
//! servers' answers are compared (see `answers_as_orthanc_does`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use patina_core::{GroupRole, PermissionLevel};
use patina_dicom_store::{DicomStore, NativeStore};
use patina_radiology::testing::{Phantom, write_phantom};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::agents::AgentPhi;
use patina_server::docs::{Docs, Folder, memory::Memory};
use patina_server::stores::Stores;
use patina_server::{Background, Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";
const STUDY: &str = "1.2.826.0.1.3680043.10.1234";
const SERIES_A: &str = "1.2.826.0.1.3680043.10.1234.1";
const SERIES_B: &str = "1.2.826.0.1.3680043.10.1234.2";

struct Lab {
    server: Background,
    /// alice's project in group `lab`, which bob may read.
    project: String,
    /// alice's other project.
    other: String,
    data: tempfile::TempDir,
}

fn token(login: &str) -> String {
    format!("token-for-{login}-0123456789")
}

/// alice and bob are in group `lab` (read-only for members); carol is not.
fn lab() -> Lab {
    lab_with(false, false)
}

/// The same, with `[dicom] keep_public_studies` as given, and the archive in
/// the data folder or in a database.
fn lab_with(keep_public_studies: bool, in_database: bool) -> Lab {
    let data = tempfile::tempdir().unwrap();
    lab_in(data, keep_public_studies, in_database)
}

/// A lab whose AI agents see what the person they work for does.
fn lab_for_agents() -> Lab {
    let data = tempfile::tempdir().unwrap();
    lab_open_to(data, false, false, AgentPhi::Any)
}

fn lab_in(data: tempfile::TempDir, keep_public_studies: bool, in_database: bool) -> Lab {
    lab_open_to(data, keep_public_studies, in_database, AgentPhi::Approved)
}

fn lab_open_to(
    data: tempfile::TempDir,
    keep_public_studies: bool,
    in_database: bool,
    agents: AgentPhi,
) -> Lab {
    let mut config = Config {
        data_dir: data.path().to_path_buf(),
        name: "Lab server".into(),
        ..Config::default()
    };
    config.dicom.keep_public_studies = keep_public_studies;
    config.agents.phi = agents;
    let stores = if in_database {
        let files = Folder::new(&data.path().join("files"));
        Stores::documents(Docs::new(Memory::default(), files))
    } else {
        Stores::sqlite(data.path())
    };
    let server = Arc::new(Server::with_stores(config, &stores).unwrap());
    server.set_outliner(Arc::new(StandIn));
    let hash = auth::hash_password(PASSWORD).unwrap();
    let lab =
        patina_server::wait(server.db.create_group("lab", "", PermissionLevel::ReadOnly)).unwrap();
    for login in ["alice", "bob", "carol"] {
        let u =
            patina_server::wait(server.db.create_user(login, login, Some(&hash), false)).unwrap();
        patina_server::wait(
            server
                .db
                .add_token(u.id, &auth::token_hash(&token(login)), "test"),
        )
        .unwrap();
        if login != "carol" {
            patina_server::wait(server.db.set_member(lab.id, u.id, GroupRole::Member)).unwrap();
        }
    }
    let server = patina_server::spawn(server).unwrap();
    let alice =
        ServerStore::login(&server.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let project = alice
        .create_project("Chest CT", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let other = alice
        .create_project("Other", "", Some("lab"))
        .unwrap()
        .info
        .id;
    Lab {
        server,
        project,
        other,
        data,
    }
}

/// The phantom study: series A (6 slices) and B (3 slices).
fn phantom_files() -> Vec<Vec<u8>> {
    let dir = tempfile::tempdir().unwrap();
    let a = Phantom {
        slices: 6,
        ..Phantom::default()
    };
    let b = Phantom {
        slices: 3,
        series_uid: SERIES_B.into(),
        description: "Bone".into(),
        series_number: 2,
        ..Phantom::default()
    };
    let mut files = Vec::new();
    for (sub, p) in [("a", &a), ("b", &b)] {
        for f in write_phantom(&dir.path().join(sub), p).unwrap() {
            files.push(std::fs::read(f).unwrap());
        }
    }
    files
}

fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

const BOUNDARY: &str = "test-boundary-0f3c";

fn multipart_body(parts: &[&[u8]]) -> Vec<u8> {
    let mut body = Vec::new();
    for p in parts {
        body.extend_from_slice(
            format!("--{BOUNDARY}\r\nContent-Type: application/dicom\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(p);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    body
}

/// Split a multipart response into its parts' bodies.
fn split(content_type: &str, body: &[u8]) -> Vec<Vec<u8>> {
    let boundary = content_type
        .split(';')
        .find_map(|p| p.trim().strip_prefix("boundary="))
        .expect("a boundary")
        .trim_matches('"');
    let delim = format!("\r\n--{boundary}");
    let mut text = b"\r\n".to_vec();
    text.extend_from_slice(body);
    let mut out = Vec::new();
    let mut rest = &text[..];
    let find = |h: &[u8], n: &[u8]| h.windows(n.len()).position(|w| w == n);
    while let Some(i) = find(rest, delim.as_bytes()) {
        rest = &rest[i + delim.len()..];
        if rest.starts_with(b"--") {
            break;
        }
        let head = find(rest, b"\r\n\r\n").unwrap() + 4;
        let end = find(&rest[head..], delim.as_bytes()).unwrap();
        out.push(rest[head..head + end].to_vec());
        rest = &rest[head + end..];
    }
    out
}

struct Answer {
    status: u16,
    content_type: String,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

fn send(
    method: &str,
    url: &str,
    auth: Option<&str>,
    accept: Option<&str>,
    body: Option<Vec<u8>>,
) -> Answer {
    let agent = http();
    let mut r = match (method, body) {
        ("POST", Some(b)) => {
            let mut q = agent.post(url).header(
                "content-type",
                format!("multipart/related; type=\"application/dicom\"; boundary={BOUNDARY}"),
            );
            if let Some(a) = auth {
                q = q.header("authorization", a);
            }
            q.send(&b[..]).unwrap()
        }
        ("DELETE", _) => {
            let mut q = agent.delete(url);
            if let Some(a) = auth {
                q = q.header("authorization", a);
            }
            q.call().unwrap()
        }
        _ => {
            let mut q = agent.get(url);
            if let Some(a) = auth {
                q = q.header("authorization", a);
            }
            if let Some(a) = accept {
                q = q.header("accept", a);
            }
            q.call().unwrap()
        }
    };
    let content_type = r
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    Answer {
        status: r.status().as_u16(),
        content_type,
        body: r
            .body_mut()
            .with_config()
            .limit(1 << 30)
            .read_to_vec()
            .unwrap(),
    }
}

fn bearer(login: &str) -> String {
    format!("Bearer {}", token(login))
}

/// The token as a Basic password, as 3D Slicer sends it.
fn basic(password: &str) -> String {
    use base64::Engine;
    let pair = base64::engine::general_purpose::STANDARD.encode(format!("token:{password}"));
    format!("Basic {pair}")
}

fn url(lab: &Lab, project: &str, rest: &str) -> String {
    format!(
        "{}/api/v1/projects/{project}/dicomweb/{rest}",
        lab.server.url
    )
}

fn sequence<'a>(v: &'a Value, tag: &str) -> Vec<&'a Value> {
    v[tag]["Value"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

fn first(v: &Value, tag: &str) -> String {
    match &v[tag]["Value"][0] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[test]
fn dicomweb_takes_the_token_as_a_basic_password() {
    let lab = lab();
    let files = phantom_files();
    let one = multipart_body(&[&files[0]]);
    let studies = url(&lab, &lab.project, "studies");
    let post = |auth: &str| send("POST", &studies, Some(auth), None, Some(one.clone())).status;
    let get = |url: &str, auth: &str| send("GET", url, Some(auth), None, None).status;

    // 3D Slicer's Send window has only a user name and a password.
    assert_eq!(post(&basic(&token("alice"))), 200);
    assert_eq!(get(&studies, &basic(&token("alice"))), 200);
    // The same permissions as with Bearer.
    assert_eq!(get(&studies, &basic(&token("bob"))), 200);
    assert_eq!(post(&basic(&token("bob"))), 403);
    assert_eq!(get(&studies, &basic(&token("carol"))), 404);
    // The account's own password is not a token, and junk is refused.
    assert_eq!(get(&studies, &basic(PASSWORD)), 401);
    assert_eq!(get(&studies, &basic("")), 401);
    assert_eq!(get(&studies, "Basic not-base64!"), 401);
    // Nowhere but DICOMweb.
    let project = format!("{}/api/v1/projects/{}", lab.server.url, lab.project);
    assert_eq!(get(&project, &bearer("alice")), 200);
    assert_eq!(get(&project, &basic(&token("alice"))), 401);
    // A web page can't use Basic credentials that a browser remembers.
    let r = http()
        .post(&studies)
        .header("authorization", basic(&token("alice")))
        .header("origin", "https://elsewhere.example")
        .header(
            "content-type",
            format!("multipart/related; type=\"application/dicom\"; boundary={BOUNDARY}"),
        )
        .send(&one[..])
        .unwrap();
    assert_eq!(r.status().as_u16(), 403);
}

/// A scan in the archive is of a patient like any slide, and its Patient ID
/// is not for agents that nobody approved.
#[test]
fn a_study_in_the_archive_joins_patient_data() {
    let lab = lab();
    let files = phantom_files();
    let studies = url(&lab, &lab.project, "studies");
    let sent = multipart_body(&[&files[0]]);
    let alice = bearer("alice");
    assert_eq!(
        send("POST", &studies, Some(&alice), None, Some(sent)).status,
        200
    );
    let study = &send("GET", &studies, Some(&alice), None, None).json()[0];
    let id = first(study, "00100020");
    let post = |what: &str, agent: bool, body: Value| {
        let to = format!(
            "{}/api/v1/projects/{}/patient-data/{what}",
            lab.server.url, lab.project
        );
        let mut q = http()
            .post(&to)
            .header("authorization", &alice)
            .header("content-type", "application/json");
        if agent {
            q = q.header("x-patina-agent", "1");
        }
        let mut r = q.send(body.to_string()).unwrap();
        let bytes = r.body_mut().read_to_vec().unwrap();
        (
            r.status().as_u16(),
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    };
    let table = json!({
        "name": "Ages",
        "text": format!("id,Age,Status,Days,Site\n{id},61,dead,400,left lung\nother,50,alive,90,\n"),
        "columns": [
            { "source": "Age", "field": "age" },
            { "source": "Status", "field": "vital-status" },
            { "source": "Days", "field": "survival-days" },
        ],
    });
    let (s, r) = post("import", false, table);
    assert_eq!((s, &r["matched"]), (200, &json!(1)), "{r}");
    let (s, r) = post("summary", false, json!({}));
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["patients"], json!({ "all": 1, "fit": 1 }), "{r}");
    assert_eq!(r["scans"]["all"], 1, "{r}");
    assert_eq!(r["survival"]["curves"][0]["deaths"], 1, "{r}");
    let old = json!({ "filters": [{ "field": "age", "from": 70 }] });
    assert_eq!(post("find", false, old).1["found"], 0);
    let wrong = json!({ "filters": [{ "field": "shoe-size" }] });
    assert_eq!(post("summary", false, wrong).0, 400);
    let (_, r) = post("patient", false, json!({ "id": id }));
    let key = format!("study:{}", first(study, "0020000D"));
    assert_eq!(r["patient"]["scans"], json!([key]), "{r}");
    // The Mac app reads the same patients.
    let token = alice.strip_prefix("Bearer ").unwrap();
    let app = ServerStore::with_token(&lab.server.url, token, &ConnectOptions::default()).unwrap();
    let people = pollster::block_on(patina_core::ProjectStore::list_patients(
        &app,
        &lab.project.as_str().into(),
    ))
    .unwrap();
    assert_eq!((people.len(), &people[0].scans), (1, &vec![key.clone()]));
    let row = r["published"][0]["values"].to_string();
    assert!(row.contains("left lung"), "{r}");
    assert_eq!(post("patient", false, json!({ "id": "other" })).0, 404);
    for what in ["summary", "find", "patient"] {
        assert_eq!(post(what, true, json!({ "id": id })).0, 403, "{what}");
    }
}

#[test]
fn stores_retrieves_and_guards_a_study() {
    stores_retrieves_and_guards(&lab());
}

#[test]
fn stores_retrieves_and_guards_a_study_in_a_database() {
    let lab = lab_with(false, true);
    stores_retrieves_and_guards(&lab);
    assert!(!lab.data.path().join("dicom").exists());
}

fn stores_retrieves_and_guards(lab: &Lab) {
    let files = phantom_files();
    let all: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
    let alice = bearer("alice");

    // Nobody signed in, and someone outside the group: nothing.
    let r = send(
        "POST",
        &url(lab, &lab.project, "studies"),
        None,
        None,
        Some(multipart_body(&all)),
    );
    assert_eq!(r.status, 401);
    let r = send(
        "POST",
        &url(lab, &lab.project, "studies"),
        Some(&bearer("carol")),
        None,
        Some(multipart_body(&all)),
    );
    assert_eq!(r.status, 404);
    // bob may only read the project.
    let r = send(
        "POST",
        &url(lab, &lab.project, "studies"),
        Some(&bearer("bob")),
        None,
        Some(multipart_body(&all)),
    );
    assert_eq!(r.status, 403);

    // alice stores the study.
    let r = send(
        "POST",
        &url(lab, &lab.project, "studies"),
        Some(&alice),
        None,
        Some(multipart_body(&all)),
    );
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    assert!(r.content_type.starts_with("application/dicom+json"));
    let v = r.json();
    let refs = sequence(&v, "00081199");
    assert_eq!(refs.len(), 9);
    assert!(sequence(&v, "00081198").is_empty());
    assert_eq!(
        first(&v, "00081190"),
        format!(
            "{}/api/v1/projects/{}/dicomweb/studies/{STUDY}",
            lab.server.url, lab.project
        )
    );
    assert!(first(refs[0], "00081190").starts_with("http://"));

    // A cut-off copy of a stored file is refused, and the good one stays.
    let r = send(
        "POST",
        &url(lab, &lab.project, "studies"),
        Some(&alice),
        None,
        Some(multipart_body(&[&all[0][..5000]])),
    );
    assert_eq!(r.status, 409);
    assert_eq!(
        sequence(&r.json(), "00081198")[0]["00081197"]["Value"][0],
        0xC000
    );

    // Not multipart: 415, with an error code that says so.
    let mut r = http()
        .post(url(lab, &lab.project, "studies"))
        .header("authorization", &alice)
        .header("content-type", "application/dicom")
        .send(all[0])
        .unwrap();
    assert_eq!(r.status().as_u16(), 415);
    let v: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap();
    assert_eq!(v["error"], "unsupported_media_type");
    assert!(first(refs[0], "00081190").contains("/series/"));

    // Sending one again with a file that is not DICOM: 202, one refused.
    let r = send(
        "POST",
        &url(lab, &lab.project, "studies"),
        Some(&alice),
        None,
        Some(multipart_body(&[all[0], b"not a DICOM file"])),
    );
    assert_eq!(r.status, 202);
    let v = r.json();
    assert_eq!(sequence(&v, "00081199").len(), 1);
    let failed = sequence(&v, "00081198");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["00081197"]["Value"][0], 0xC000);

    // A study URL with files of another study: 409.
    let r = send(
        "POST",
        &url(lab, &lab.project, "studies/1.2.3.4"),
        Some(&alice),
        None,
        Some(multipart_body(&all[..1])),
    );
    assert_eq!(r.status, 409);
    assert_eq!(
        sequence(&r.json(), "00081198")[0]["00081197"]["Value"][0],
        0xC409
    );

    // Another project may not add to the study, or see it.
    let r = send(
        "POST",
        &url(lab, &lab.other, "studies"),
        Some(&alice),
        None,
        Some(multipart_body(&all[..2])),
    );
    assert_eq!(r.status, 409);
    assert_eq!(
        sequence(&r.json(), "00081198")[1]["00081197"]["Value"][0],
        0x0124
    );
    let r = send(
        "GET",
        &url(lab, &lab.other, &format!("studies/{STUDY}")),
        Some(&alice),
        None,
        None,
    );
    assert_eq!(r.status, 404);

    // WADO: the whole study comes back byte for byte, to bob too.
    let r = send(
        "GET",
        &url(lab, &lab.project, &format!("studies/{STUDY}")),
        Some(&bearer("bob")),
        Some("multipart/related; type=\"application/dicom\"; transfer-syntax=*"),
        None,
    );
    assert_eq!(r.status, 200);
    assert!(r.content_type.starts_with("multipart/related"));
    let got: BTreeSet<Vec<u8>> = split(&r.content_type, &r.body).into_iter().collect();
    let sent: BTreeSet<Vec<u8>> = files.iter().cloned().collect();
    assert_eq!(got, sent);

    // One series, and one instance.
    let r = send(
        "GET",
        &url(
            lab,
            &lab.project,
            &format!("studies/{STUDY}/series/{SERIES_B}"),
        ),
        Some(&alice),
        None,
        None,
    );
    assert_eq!(split(&r.content_type, &r.body).len(), 3);
    let sop = first(refs[0], "00081155");
    let series_of_first = first(
        &serde_json::from_slice::<Value>(
            &send(
                "GET",
                &url(lab, &lab.project, &format!("studies/{STUDY}/metadata")),
                Some(&alice),
                None,
                None,
            )
            .body,
        )
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .find(|m| first(m, "00080018") == sop)
        .unwrap()
        .clone(),
        "0020000E",
    );
    let r = send(
        "GET",
        &url(
            lab,
            &lab.project,
            &format!("studies/{STUDY}/series/{series_of_first}/instances/{sop}"),
        ),
        Some(&alice),
        None,
        None,
    );
    assert_eq!(r.status, 200);
    let one = split(&r.content_type, &r.body);
    assert_eq!(one.len(), 1);
    assert!(
        files.contains(&one[0]),
        "the stored file is the one sent, not a cut-off copy"
    );
    // The same file as a bare application/dicom body.
    let r = send(
        "GET",
        &url(
            lab,
            &lab.project,
            &format!("studies/{STUDY}/series/{series_of_first}/instances/{sop}"),
        ),
        Some(&alice),
        Some("application/dicom"),
        None,
    );
    assert_eq!(r.status, 200);
    assert_eq!(r.content_type, "application/dicom");
    assert_eq!(r.body, one[0]);
    // The instance under the wrong series is not found.
    let wrong = if series_of_first == SERIES_A {
        SERIES_B
    } else {
        SERIES_A
    };
    let r = send(
        "GET",
        &url(
            lab,
            &lab.project,
            &format!("studies/{STUDY}/series/{wrong}/instances/{sop}"),
        ),
        Some(&alice),
        None,
        None,
    );
    assert_eq!(r.status, 404);

    // Metadata: DICOM JSON, one object per instance, Pixel Data by reference.
    let r = send(
        "GET",
        &url(
            lab,
            &lab.project,
            &format!("studies/{STUDY}/series/{SERIES_A}/metadata"),
        ),
        Some(&alice),
        Some("application/dicom+json"),
        None,
    );
    assert_eq!(r.status, 200);
    let items = r.json();
    let items = items.as_array().unwrap();
    assert_eq!(items.len(), 6);
    for m in items {
        assert_eq!(first(m, "0020000D"), STUDY);
        assert_eq!(first(m, "0020000E"), SERIES_A);
        assert_eq!(first(m, "00080060"), "CT");
        let pixels = &m["7FE00010"];
        assert!(pixels.get("InlineBinary").is_none());
        let uri = pixels["BulkDataURI"].as_str().unwrap();
        assert!(
            uri.starts_with("http://") && uri.ends_with("/bulk/7fe00010"),
            "{uri}"
        );
    }

    // Frames and rendered images, as viewers ask for them.
    let inst = format!("studies/{STUDY}/series/{series_of_first}/instances/{sop}");
    let any_syntax = "multipart/related; type=\"application/octet-stream\"; transfer-syntax=*";
    let r = send(
        "GET",
        &url(lab, &lab.project, &format!("{inst}/frames/1")),
        Some(&alice),
        Some(any_syntax),
        None,
    );
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    assert!(r.content_type.contains("application/octet-stream"));
    let frames = split(&r.content_type, &r.body);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0].len(),
        64 * 64 * 2,
        "one 64 x 64 frame of 16-bit samples"
    );
    let r = send(
        "GET",
        &url(lab, &lab.project, &format!("{inst}/frames/1,1")),
        Some(&bearer("bob")),
        None,
        None,
    );
    assert_eq!(split(&r.content_type, &r.body).len(), 2);
    assert_eq!(
        send(
            "GET",
            &url(lab, &lab.project, &format!("{inst}/frames/2")),
            Some(&alice),
            None,
            None
        )
        .status,
        404
    );
    assert_eq!(
        send(
            "GET",
            &url(lab, &lab.project, &format!("{inst}/frames/0")),
            Some(&alice),
            None,
            None
        )
        .status,
        400
    );
    let jpeg_ls = "multipart/related; type=\"application/octet-stream\"; transfer-syntax=1.2.840.10008.1.2.4.80";
    assert_eq!(
        send(
            "GET",
            &url(lab, &lab.project, &format!("{inst}/frames/1")),
            Some(&alice),
            Some(jpeg_ls),
            None
        )
        .status,
        406
    );
    // Bulk data: what the metadata's BulkDataURI points at.
    let r = send(
        "GET",
        &url(lab, &lab.project, &format!("{inst}/bulk/7FE00010")),
        Some(&alice),
        None,
        None,
    );
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(split(&r.content_type, &r.body), frames);
    let r = send(
        "GET",
        &url(lab, &lab.project, &format!("{inst}/bulk/00100020")),
        Some(&alice),
        Some("application/octet-stream"),
        None,
    );
    assert_eq!(r.content_type, "application/octet-stream");
    assert_eq!(
        String::from_utf8_lossy(&r.body).trim_end_matches(['\0', ' ']),
        "PHANTOM-001"
    );
    for (rest, accept, status) in [
        ("bulk/7fe0", None, 400),
        ("bulk/00431028", None, 404),
        ("bulk/7fe00010", Some("image/png"), 406),
    ] {
        let r = send(
            "GET",
            &url(lab, &lab.project, &format!("{inst}/{rest}")),
            Some(&alice),
            accept,
            None,
        );
        assert_eq!(r.status, status, "{rest}");
    }
    assert_eq!(
        send(
            "GET",
            &url(lab, &lab.other, &format!("{inst}/bulk/7fe00010")),
            Some(&alice),
            None,
            None
        )
        .status,
        404
    );

    let r = send(
        "GET",
        &url(lab, &lab.project, &format!("{inst}/rendered")),
        Some(&alice),
        None,
        None,
    );
    assert_eq!(r.status, 200);
    assert_eq!(r.content_type, "image/jpeg");
    assert_eq!(&r.body[..2], &[0xFF, 0xD8]);
    let r = send(
        "GET",
        &url(lab, &lab.project, &format!("{inst}/frames/1/rendered")),
        Some(&alice),
        Some("image/png"),
        None,
    );
    assert_eq!(r.content_type, "image/png");
    assert_eq!(&r.body[1..4], b"PNG");
    assert_eq!(
        send(
            "GET",
            &url(lab, &lab.other, &format!("{inst}/rendered")),
            Some(&alice),
            None,
            None
        )
        .status,
        404
    );

    // QIDO: search the project's studies, series and instances.
    let q = |who: &str, rest: &str| {
        let r = send(
            "GET",
            &url(lab, &lab.project, rest),
            Some(&bearer(who)),
            None,
            None,
        );
        (r.status, r.json())
    };
    let count = |rest: &str| {
        let (status, v) = q("alice", rest);
        assert_eq!(status, 200, "{rest}: {v}");
        v.as_array().map(Vec::len).unwrap()
    };
    let (status, v) = q("bob", "studies");
    assert_eq!(status, 200);
    let study = &v[0];
    assert_eq!(first(study, "0020000D"), STUDY);
    assert_eq!(study["00100010"]["Value"][0]["Alphabetic"], "Phantom^Test");
    assert_eq!(study["00201206"]["Value"][0], 2);
    assert_eq!(study["00201208"]["Value"][0], 9);
    assert!(first(study, "00081190").starts_with("http://"));
    assert!(first(study, "00081190").ends_with(&format!("/studies/{STUDY}")));
    assert_eq!(count("studies?PatientName=phan*"), 1);
    assert_eq!(count("studies?00100020=PHANTOM-001"), 1);
    assert_eq!(count("studies?PatientID=nobody"), 0);
    assert_eq!(count("studies?StudyDate=20261201-20261231"), 1);
    assert_eq!(count("studies?StudyDate=-20251231"), 0);
    assert_eq!(count("studies?ModalitiesInStudy=CT"), 1);
    assert_eq!(count("studies?ModalitiesInStudy=MR"), 0);
    assert_eq!(count(&format!("studies?StudyInstanceUID=1.2.3,{STUDY}")), 1);
    assert_eq!(q("alice", "studies?Modality=CT").0, 400);
    assert_eq!(q("alice", "studies?OperatorsName=x").0, 400);
    assert_eq!(count("series"), 2);
    assert_eq!(count("series?Modality=CT&PatientID=PHANTOM-001"), 2);
    assert_eq!(count("series?PatientID=nobody"), 0);
    let (_, v) = q("alice", &format!("studies/{STUDY}/series?SeriesNumber=2"));
    assert_eq!(first(&v[0], "0020000E"), SERIES_B);
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(
        count(&format!("studies/{STUDY}/series/{SERIES_A}/instances")),
        6
    );
    assert_eq!(count(&format!("studies/{STUDY}/instances")), 9);
    assert_eq!(count("instances?limit=4&offset=7"), 2);
    assert_eq!(count(&format!("instances?SeriesInstanceUID={SERIES_B}")), 3);
    assert_eq!(q("carol", "studies").0, 404);
    let r = send(
        "GET",
        &url(lab, &lab.other, "studies"),
        Some(&alice),
        None,
        None,
    );
    assert_eq!(r.json(), Value::Array(Vec::new()));
    let r = send(
        "GET",
        &url(lab, &lab.other, &format!("studies/{STUDY}/series")),
        Some(&alice),
        None,
        None,
    );
    assert_eq!(r.status, 404);

    // Asking for something WADO does not serve: 406.
    let r = send(
        "GET",
        &url(lab, &lab.project, &format!("studies/{STUDY}")),
        Some(&alice),
        Some("application/json"),
        None,
    );
    assert_eq!(r.status, 406);

    // bob may not delete; alice may, and then it is gone.
    let study_url = url(lab, &lab.project, &format!("studies/{STUDY}"));
    assert_eq!(
        send("DELETE", &study_url, Some(&bearer("bob")), None, None).status,
        403
    );
    assert_eq!(
        send("DELETE", &study_url, Some(&alice), None, None).status,
        204
    );
    assert_eq!(
        send("GET", &study_url, Some(&alice), None, None).status,
        404
    );
    assert_eq!(archive_files(lab), 0);

    // Now the other project may store it. Trashing that project lets the
    // study go, and with no project holding it the files are deleted.
    let r = send(
        "POST",
        &url(lab, &lab.other, "studies"),
        Some(&alice),
        None,
        Some(multipart_body(&all)),
    );
    assert_eq!(r.status, 200);
    assert_eq!(archive_files(lab), 9);
    let r = send(
        "DELETE",
        &format!("{}/api/v1/projects/{}", lab.server.url, lab.other),
        Some(&alice),
        None,
        None,
    );
    assert!(r.status < 300, "deleting the project: {}", r.status);
    assert_eq!(archive_files(lab), 0);
}

/// A server on a database whose archive was in its data folder before the
/// database could hold it goes on with that one.
#[test]
fn an_archive_already_in_the_data_folder_is_kept() {
    let data = tempfile::tempdir().unwrap();
    let file = &phantom_files()[0];
    NativeStore::open(data.path().join("dicom"))
        .unwrap()
        .store(file)
        .unwrap();
    let lab = lab_in(data, false, true);
    let first = phantom_files().remove(1);
    let r = send(
        "POST",
        &url(&lab, &lab.project, "studies"),
        Some(&bearer("alice")),
        None,
        Some(multipart_body(&[&first])),
    );
    assert_eq!(r.status, 200);
    let folder = NativeStore::open(lab.data.path().join("dicom")).unwrap();
    assert_eq!(folder.study(STUDY).unwrap().instances, 2);
}

/// alice stores the phantom study in `project`; the status of the answer.
fn store_phantom(lab: &Lab, project: &str) -> u16 {
    let files = phantom_files();
    let all: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
    let r = send(
        "POST",
        &url(lab, project, "studies"),
        Some(&bearer("alice")),
        None,
        Some(multipart_body(&all)),
    );
    // Every file refused is a 409; some refused is a 202.
    r.status
}

/// How many DICOM files the server's archive holds.
fn archive_files(lab: &Lab) -> usize {
    fn count(dir: &std::path::Path) -> usize {
        let Ok(entries) = dir.read_dir() else {
            return 0;
        };
        entries
            .flatten()
            .map(|e| {
                let p = e.path();
                if p.is_dir() {
                    count(&p)
                } else {
                    let b = std::fs::read(&p).unwrap_or_default();
                    usize::from(b.get(128..132) == Some(b"DICM"))
                }
            })
            .sum()
    }
    count(lab.data.path())
}

fn delete_project(lab: &Lab, project: &str) {
    let alice = ServerStore::login(
        &lab.server.url,
        "alice",
        PASSWORD,
        &ConnectOptions::default(),
    )
    .unwrap();
    alice.delete_project(project).unwrap();
}

#[test]
fn deleting_a_project_lets_go_of_its_studies() {
    let lab = lab();
    assert_eq!(store_phantom(&lab, &lab.project), 200);
    assert_eq!(archive_files(&lab), 9);
    // While the project holds the study, the other project may not add to it.
    assert_eq!(store_phantom(&lab, &lab.other), 409);

    delete_project(&lab, &lab.project);
    assert!(
        patina_server::wait(lab.server.server.db.dicom_studies(&lab.project))
            .unwrap()
            .is_empty()
    );
    assert_eq!(archive_files(&lab), 0, "the files are deleted");

    // The study is free again.
    assert_eq!(store_phantom(&lab, &lab.other), 200);
    assert_eq!(archive_files(&lab), 9);
}

#[test]
fn a_public_study_is_kept_only_when_the_setting_says_so() {
    // A public study is kept when the setting says so, and deleted without it.
    for (keep, in_database) in [(false, false), (true, false), (false, true), (true, true)] {
        let lab = lab_with(keep, in_database);
        assert_eq!(store_phantom(&lab, &lab.project), 200);
        patina_server::wait(lab.server.server.db.mark_dicom_public(STUDY, "idc")).unwrap();
        delete_project(&lab, &lab.project);
        assert_eq!(
            archive_files(&lab),
            if keep { 9 } else { 0 },
            "keep_public_studies = {keep}"
        );
        // Either way no project holds it, so another may take it.
        assert_eq!(store_phantom(&lab, &lab.other), 200);
    }
}

/// The parts of an Orthanc or Patina metadata answer that should agree:
/// every attribute with a value, by SOP Instance UID, and every binary
/// one by where its BulkDataURI points under the instance. DS
/// and IS values are compared as numbers: Patina writes JSON numbers, as
/// DICOMweb plugin 1.16 does, while plugin 1.22 writes the strings.
fn comparable(items: &Value) -> BTreeMap<String, BTreeMap<String, Value>> {
    items
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            let attrs = m
                .as_object()
                .unwrap()
                .iter()
                .filter(|(_, a)| a.get("Value").is_some() || a.get("BulkDataURI").is_some())
                .map(|(t, a)| match a["BulkDataURI"].as_str() {
                    Some(uri) => (t.clone(), Value::String(bulk_path(uri).to_owned())),
                    None => (t.clone(), as_numbers(a.clone())),
                })
                .collect();
            (first(m, "00080018"), attrs)
        })
        .collect()
}

/// A BulkDataURI from `studies/` on, the same on both servers.
fn bulk_path(uri: &str) -> &str {
    &uri[uri.find("/studies/").expect("an absolute WADO-RS URL") + 1..]
}

fn as_numbers(mut a: Value) -> Value {
    if matches!(a["vr"].as_str(), Some("DS" | "IS"))
        && let Some(values) = a["Value"].as_array_mut()
    {
        for v in values {
            if let Some(n) = v.as_str().and_then(|s| s.trim().parse::<f64>().ok()) {
                *v = serde_json::json!(n);
            } else if let Some(n) = v.as_f64() {
                *v = serde_json::json!(n);
            }
        }
    }
    a
}

#[test]
fn answers_as_orthanc_does() {
    let Ok(orthanc) = std::env::var("PATINA_TEST_ORTHANC") else {
        eprintln!("PATINA_TEST_ORTHANC is not set; skipping the Orthanc comparison");
        return;
    };
    let orthanc = orthanc.trim_end_matches('/').to_owned();
    let lab = lab();
    let files = phantom_files();
    let all: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
    let alice = bearer("alice");
    // Start Orthanc clean of the phantom study.
    let o = patina_dicom_store::OrthancStore::new(&orthanc);
    let _ = patina_dicom_store::DicomStore::delete_study(&o, STUDY);

    let ours = send(
        "POST",
        &url(&lab, &lab.project, "studies"),
        Some(&alice),
        None,
        Some(multipart_body(&all)),
    );
    let theirs = send(
        "POST",
        &format!("{orthanc}/dicom-web/studies"),
        None,
        None,
        Some(multipart_body(&all)),
    );
    assert_eq!(ours.status, theirs.status, "STOW status");
    let sops = |v: &Value, tag| {
        sequence(v, tag)
            .iter()
            .map(|i| (first(i, "00081150"), first(i, "00081155")))
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(
        sops(&ours.json(), "00081199"),
        sops(&theirs.json(), "00081199")
    );

    // Metadata at study and series level.
    for rest in [
        format!("studies/{STUDY}/metadata"),
        format!("studies/{STUDY}/series/{SERIES_B}/metadata"),
    ] {
        let ours = send(
            "GET",
            &url(&lab, &lab.project, &rest),
            Some(&alice),
            Some("application/dicom+json"),
            None,
        );
        let theirs = send(
            "GET",
            &format!("{orthanc}/dicom-web/{rest}"),
            None,
            Some("application/dicom+json"),
            None,
        );
        assert_eq!(ours.status, 200);
        assert_eq!(theirs.status, 200);
        let (a, b) = (comparable(&ours.json()), comparable(&theirs.json()));
        assert_eq!(
            a.keys().collect::<Vec<_>>(),
            b.keys().collect::<Vec<_>>(),
            "{rest}: instances"
        );
        for (sop, ours) in &a {
            let theirs = &b[sop];
            for (tag, value) in theirs {
                assert_eq!(ours.get(tag), Some(value), "{rest}: {sop} {tag}");
            }
            for tag in ours.keys() {
                assert!(
                    theirs.contains_key(tag),
                    "{rest}: {sop}: only Patina has {tag}"
                );
            }
            // The bulk data the references point at.
            for path in ours.values().filter_map(Value::as_str) {
                let ours = send(
                    "GET",
                    &url(&lab, &lab.project, path),
                    Some(&alice),
                    None,
                    None,
                );
                let theirs = send(
                    "GET",
                    &format!("{orthanc}/dicom-web/{path}"),
                    None,
                    None,
                    None,
                );
                assert_eq!((ours.status, theirs.status), (200, 200), "{path}");
                assert_eq!(
                    split(&ours.content_type, &ours.body),
                    split(&theirs.content_type, &theirs.body),
                    "{path}"
                );
            }
        }
    }

    // Searches: the same results, with the same values where both answer.
    for rest in [
        "studies".to_owned(),
        "studies?PatientName=phan*".to_owned(),
        "studies?PatientID=nobody".to_owned(),
        "studies?StudyDate=20261201-20261231".to_owned(),
        "studies?ModalitiesInStudy=CT".to_owned(),
        "series?Modality=CT".to_owned(),
        format!("studies/{STUDY}/series?SeriesNumber=2"),
        format!("studies/{STUDY}/series/{SERIES_A}/instances"),
        format!("instances?SeriesInstanceUID={SERIES_B}"),
    ] {
        let ours = send(
            "GET",
            &url(&lab, &lab.project, &rest),
            Some(&alice),
            None,
            None,
        );
        let theirs = send(
            "GET",
            &format!("{orthanc}/dicom-web/{rest}"),
            None,
            None,
            None,
        );
        assert_eq!(ours.status, 200, "{rest}");
        assert!(
            theirs.status == 200 || theirs.status == 204,
            "{rest}: Orthanc {}",
            theirs.status
        );
        let key = |m: &Value| {
            format!(
                "{}/{}/{}",
                first(m, "0020000D"),
                first(m, "0020000E"),
                first(m, "00080018")
            )
        };
        let by_key = |v: Value, only_ours: bool| -> BTreeMap<String, BTreeMap<String, Value>> {
            v.as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|m| only_ours || first(m, "0020000D") == STUDY)
                .map(|m| {
                    let attrs = m
                        .as_object()
                        .unwrap()
                        .iter()
                        .filter(|(t, a)| *t != "00081190" && a.get("Value").is_some())
                        .map(|(t, a)| (t.clone(), as_numbers(a.clone())))
                        .collect();
                    (key(&m), attrs)
                })
                .collect()
        };
        let a = by_key(ours.json(), true);
        let b = by_key(theirs.json(), false);
        assert_eq!(
            a.keys().collect::<Vec<_>>(),
            b.keys().collect::<Vec<_>>(),
            "{rest}: results"
        );
        for (k, theirs) in &b {
            for (tag, value) in theirs {
                if let Some(ours) = a[k].get(tag) {
                    assert_eq!(ours, value, "{rest}: {k} {tag}");
                }
            }
        }
    }

    // Files: the same bytes from both.
    let accept = "multipart/related; type=\"application/dicom\"; transfer-syntax=*";
    let ours = send(
        "GET",
        &url(
            &lab,
            &lab.project,
            &format!("studies/{STUDY}/series/{SERIES_A}"),
        ),
        Some(&alice),
        Some(accept),
        None,
    );
    let theirs = send(
        "GET",
        &format!("{orthanc}/dicom-web/studies/{STUDY}/series/{SERIES_A}"),
        None,
        Some(accept),
        None,
    );
    assert_eq!(theirs.status, 200);
    let a: BTreeSet<_> = split(&ours.content_type, &ours.body).into_iter().collect();
    let b: BTreeSet<_> = split(&theirs.content_type, &theirs.body)
        .into_iter()
        .collect();
    assert_eq!(a, b);

    // Frames: the same pixel bytes from both.
    let any_syntax = "multipart/related; type=\"application/octet-stream\"; transfer-syntax=*";
    let (_, v) = (
        0,
        send(
            "GET",
            &url(
                &lab,
                &lab.project,
                &format!("studies/{STUDY}/series/{SERIES_A}/instances"),
            ),
            Some(&alice),
            None,
            None,
        )
        .json(),
    );
    for m in v.as_array().unwrap().iter().take(2) {
        let rest = format!(
            "studies/{STUDY}/series/{SERIES_A}/instances/{}/frames/1",
            first(m, "00080018")
        );
        let ours = send(
            "GET",
            &url(&lab, &lab.project, &rest),
            Some(&alice),
            Some(any_syntax),
            None,
        );
        let theirs = send(
            "GET",
            &format!("{orthanc}/dicom-web/{rest}"),
            None,
            Some(any_syntax),
            None,
        );
        assert_eq!(theirs.status, 200, "{rest}");
        assert_eq!(
            split(&ours.content_type, &ours.body),
            split(&theirs.content_type, &theirs.body),
            "{rest}"
        );
    }

    // Unknown series: both say not found.
    let rest = format!("studies/{STUDY}/series/1.2.3/metadata");
    assert_eq!(
        send(
            "GET",
            &url(&lab, &lab.project, &rest),
            Some(&alice),
            None,
            None
        )
        .status,
        send(
            "GET",
            &format!("{orthanc}/dicom-web/{rest}"),
            None,
            None,
            None
        )
        .status,
    );
    let _ = patina_dicom_store::DicomStore::delete_study(&o, STUDY);
}

/// IDC search and the checks a pull makes before fetching anything, on a
/// small stand-in for IDC's index (no network).
#[test]
fn idc_search_and_pull_checks() {
    let lab = lab();
    let dir = lab.data.path().join("dicom").join("idc");
    std::fs::create_dir_all(&dir).unwrap();
    patina_server::idc::build_index(
        std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/idc_index_small.parquet"
        )),
        &dir.join(format!("idc-{}.db", patina_server::idc::DEFAULT_VERSION)),
    )
    .unwrap();
    let agent = http();
    let get = |path: &str, who: &str| {
        let r = agent
            .get(format!("{}{path}", lab.server.url))
            .header("authorization", bearer(who))
            .call()
            .unwrap();
        (r.status().as_u16(), r.into_body().read_to_string().unwrap())
    };
    let (status, body) = get("/api/v1/idc/studies?modality=CT", "carol");
    assert_eq!(status, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    let uids: Vec<&str> = v["studies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["study_uid"].as_str().unwrap())
        .collect();
    assert_eq!(uids, ["1.2.3.1", "1.2.3.2"]);
    let (status, body) = get("/api/v1/idc/studies/1.2.3.1/series", "carol");
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(get("/api/v1/idc/studies/9.9/series", "carol").0, 404);

    let pull = |project: &str, who: &str, body: &str| {
        agent
            .post(format!(
                "{}/api/v1/projects/{project}/dicomweb/idc",
                lab.server.url
            ))
            .header("authorization", bearer(who))
            .header("content-type", "application/json")
            .send(body)
            .unwrap()
            .status()
            .as_u16()
    };
    assert_eq!(pull(&lab.project, "alice", "{}"), 400, "nothing named");
    assert_eq!(pull(&lab.project, "alice", r#"{"studies":["9.9"]}"#), 404);
    assert_eq!(pull(&lab.project, "alice", r#"{"series":["9.9"]}"#), 404);
    assert_eq!(
        pull(&lab.project, "bob", r#"{"studies":["1.2.3.1"]}"#),
        403,
        "bob may only read the project"
    );
    patina_server::wait(
        lab.server
            .server
            .db
            .claim_dicom_study(&lab.other, "1.2.3.2", "alice"),
    )
    .unwrap();
    assert_eq!(
        pull(&lab.project, "alice", r#"{"studies":["1.2.3.2"]}"#),
        403,
        "another project holds it"
    );
}

/// Outlines the anatomy in place of the networks: the phantom's body is its
/// liver.
struct StandIn;

impl patina_anatomy::run::Outliner for StandIn {
    fn to_download(&self, _: bool) -> Option<u64> {
        None
    }

    fn outline(
        &self,
        series: &patina_radiology::Series,
        source: &(dyn patina_radiology::SeriesSource + Sync),
        fast: bool,
        _: &patina_core::Progress,
    ) -> Result<Vec<u8>, String> {
        use patina_radiology::SlicePixels;
        use patina_radiology::label_map::{About, Concept, Label, label_map};
        patina_anatomy::scan::Layout::of(series)?;
        let name = series.series_instance_uid.clone() + if fast { ".8" } else { ".9" };
        let about = About {
            description: "Anatomy outlined by a model",
            model: if fast { "Quick model" } else { "Test model" },
            model_version: "1",
            version: "0",
            date: "20261226",
            time: "120000",
            series_uid: &name,
            instance_uid: &format!("{name}.1"),
        };
        let liver = Label {
            number: 5,
            name: "Liver",
            category: Concept("123037004", "Anatomical Structure"),
            kind: Concept("10200004", "Liver"),
            side: None,
            lies_in: None,
        };
        let SlicePixels::Part10(slice) = pollster::block_on(source.pixels(series, 0)).unwrap()
        else {
            panic!("no file");
        };
        let p = Phantom::default();
        let body = |k: usize| -> Vec<u8> {
            let at = |i| patina_radiology::testing::phantom_hu(&p, k, i % p.size, i / p.size);
            let px = 0..p.size * p.size;
            px.map(|i| if at(i) > -1000 { 5 } else { 0 }).collect()
        };
        let drawn: Vec<Vec<u8>> = (0..series.slices.len()).map(body).collect();
        label_map(series, &slice, &about, &[liver], |k| Some(&drawn[k][..]))
            .map_err(|e| e.to_string())
    }
}

/// Series A of 12 slices, B of 3, and a third with its sixth slice missing.
fn store_for_anatomy(lab: &Lab) {
    let dir = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    for (uid, slices) in [(SERIES_A, 12), (SERIES_B, 3), (GAP, 14)] {
        let p = Phantom {
            slices,
            series_uid: uid.into(),
            description: format!("CT {slices}"),
            ..Phantom::default()
        };
        let mut all = write_phantom(&dir.path().join(uid), &p).unwrap();
        if uid == GAP {
            all.remove(5);
        }
        files.extend(all.iter().map(|f| std::fs::read(f).unwrap()));
    }
    let all: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
    let studies = url(lab, &lab.project, "studies");
    let sent = Some(multipart_body(&all));
    let r = send("POST", &studies, Some(&bearer("alice")), None, sent);
    assert_eq!(r.status, 200);
}

const GAP: &str = "1.2.826.0.1.3680043.10.1234.3";

/// `method` on the project's anatomy as `login`.
fn anatomy(lab: &Lab, login: &str, method: &str, rest: &str, body: Value) -> (u16, Value) {
    let to = format!(
        "{}/api/v1/projects/{}/anatomy{rest}",
        lab.server.url, lab.project
    );
    let auth = bearer(login);
    let mut r = if method == "POST" {
        let q = http().post(&to).header("authorization", &auth);
        let q = q.header("content-type", "application/json");
        q.send(body.to_string()).unwrap()
    } else {
        let a = send(method, &to, Some(&auth), None, None);
        return (a.status, a.json());
    };
    let bytes = r.body_mut().read_to_vec().unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (r.status().as_u16(), v)
}

/// The job, once it is over.
fn over(lab: &Lab, job: &Value) -> Value {
    let to = format!(
        "{}/api/v1/jobs/{}",
        lab.server.url,
        job["id"].as_str().unwrap()
    );
    for _ in 0..1000 {
        let v = send("GET", &to, Some(&bearer("alice")), None, None).json();
        if !matches!(v["state"].as_str(), Some("queued" | "running")) {
            return v;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("still running: {job}");
}

/// What alice's agent gets from a tool.
fn agent(lab: &Lab, name: &str, args: Value) -> Value {
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": name, "arguments": args } });
    let r = http().post(format!("{}/mcp", lab.server.url));
    let r = r.header("authorization", &bearer("alice"));
    let r = r.header("content-type", "application/json");
    let mut r = r.send(call.to_string()).unwrap();
    let bytes = r.body_mut().read_to_vec().unwrap();
    serde_json::from_slice::<Value>(&bytes).unwrap()["result"].take()
}

#[test]
fn an_agent_outlines_anatomy_and_reads_the_volumes() {
    let lab = lab_for_agents();
    store_for_anatomy(&lab);
    let on = json!({ "project": lab.project, "study": STUDY, "series": SERIES_A });
    let r = agent(&lab, "outline_anatomy", on.clone());
    assert!(r["isError"].is_null(), "{r}");
    over(&lab, &r["structuredContent"]["jobs"][0]);
    let r = agent(&lab, "list_anatomy", json!({ "project": lab.project }));
    assert_eq!(
        r["structuredContent"]["series"].as_array().unwrap().len(),
        3
    );
    let r = agent(&lab, "anatomy_volumes", on.clone());
    let found = &r["structuredContent"];
    assert_eq!(found["structures"][0]["name"], "Liver", "{r}");
    assert_eq!(found["checked"], false);
    let r = agent(&lab, "remove_anatomy", on.clone());
    assert!(r["isError"].is_null(), "{r}");
    assert_eq!(agent(&lab, "anatomy_volumes", on)["isError"], true);
}

#[test]
fn outlines_anatomy_on_one_series_and_on_a_whole_project() {
    let lab = lab();
    store_for_anatomy(&lab);
    let one = json!({ "study": STUDY, "series": SERIES_A });
    let of_a = format!("/{STUDY}/{SERIES_A}");

    // Who may: bob only reads here, and carol does not see the project.
    assert_eq!(anatomy(&lab, "bob", "POST", "", one.clone()).0, 403);
    assert_eq!(anatomy(&lab, "carol", "POST", "", one.clone()).0, 404);
    let (s, r) = anatomy(&lab, "bob", "GET", "", Value::Null);
    assert_eq!((s, &r["allowed"]), (200, &json!(false)));

    // A scan with a slice missing is refused, with the reason.
    let gap = json!({ "study": STUDY, "series": GAP });
    let (s, r) = anatomy(&lab, "alice", "POST", "", gap);
    assert_eq!(s, 400, "{r}");
    assert!(r["message"].as_str().unwrap().contains("missing"), "{r}");
    let typo = json!({ "study": STUDY, "fastt": true });
    assert!(anatomy(&lab, "alice", "POST", "", typo).0 >= 400);

    // One series.
    assert_eq!(anatomy(&lab, "alice", "GET", &of_a, Value::Null).0, 404);
    let mut quick = one.clone();
    quick["fast"] = true.into();
    let (s, r) = anatomy(&lab, "alice", "POST", "", quick);
    assert_eq!(s, 200, "{r}");
    let done = over(&lab, &r["jobs"][0]);
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["result"]["structures"], 1);
    let (_, v) = anatomy(&lab, "bob", "GET", &of_a, Value::Null);
    assert_eq!(
        (&v["model"], &v["checked"]),
        (&json!("Quick model"), &json!(false))
    );
    let liver = &v["structures"][0];
    assert_eq!(
        (&liver["name"], &liver["group"]),
        (&json!("Liver"), &json!("Organs"))
    );
    assert_eq!(liver["reaches_end_of_scan"], true);
    // Its pixels in each slice, 0.8 mm wide and 2.5 mm apart.
    let p = Phantom::default();
    let px = |k| {
        let hu = move |i: u32| {
            patina_radiology::testing::phantom_hu(&Phantom::default(), k, i % 64, i / 64)
        };
        (0..64u32 * 64).filter(|i| hu(*i) > -1000).count()
    };
    let ml = (0..p.slices).map(px).sum::<usize>() as f64 * 0.8 * 0.8 * 2.5 / 1000.0;
    assert!(
        (liver["volume_ml"].as_f64().unwrap() - ml).abs() < 1e-6,
        "{liver} {ml}"
    );

    // The rest of the project: A is outlined, B has too few slices, and the
    // one with a gap says why it failed.
    let (_, r) = anatomy(&lab, "alice", "POST", "", json!({}));
    assert_eq!(
        (r["jobs"].as_array().unwrap().len(), &r["left_out"]),
        (1, &json!(2)),
        "{r}"
    );
    let failed = over(&lab, &r["jobs"][0]);
    assert_eq!(failed["state"], "failed");
    assert!(
        failed["error"].as_str().unwrap().contains("missing"),
        "{failed}"
    );

    // Again on A: the new outlines take the old ones' place.
    let (_, r) = anatomy(&lab, "alice", "POST", "", one);
    assert_eq!(over(&lab, &r["jobs"][0])["state"], "done");
    let (_, v) = anatomy(&lab, "alice", "GET", &of_a, Value::Null);
    assert_eq!(v["model"], "Test model");
    let all = url(&lab, &lab.project, &format!("studies/{STUDY}/instances"));
    let found = send("GET", &all, Some(&bearer("alice")), None, None).json();
    let masks = found.as_array().unwrap().iter();
    let masks =
        masks.filter(|i| first(i, "00080060") == "SEG" || first(i, "00080016").ends_with(".66.7"));
    assert_eq!(masks.count(), 1);
    let (_, r) = anatomy(&lab, "bob", "GET", "", Value::Null);
    let a = r["series"].as_array().unwrap().iter();
    let outlined: Vec<&Value> = a.filter(|s| s["outlined"] == true).collect();
    assert_eq!(
        (outlined.len(), &outlined[0]["series"]),
        (1, &json!(SERIES_A))
    );

    // An agent that is not approved sees none of it, and approved ones all.
    let refused = agent(&lab, "list_anatomy", json!({ "project": lab.project }));
    assert_eq!(refused["isError"], true, "{refused}");

    // And gone again.
    assert_eq!(anatomy(&lab, "bob", "DELETE", &of_a, Value::Null).0, 403);
    assert_eq!(anatomy(&lab, "alice", "DELETE", &of_a, Value::Null).0, 204);
    assert_eq!(anatomy(&lab, "alice", "GET", &of_a, Value::Null).0, 404);
}

/// `method` on the project's features as alice.
fn features(lab: &Lab, login: &str, body: Value) -> (u16, Value) {
    let to = format!(
        "{}/api/v1/projects/{}/features",
        lab.server.url, lab.project
    );
    let q = http().post(&to).header("authorization", &bearer(login));
    let q = q.header("content-type", "application/json");
    let mut r = q.send(body.to_string()).unwrap();
    let bytes = r.body_mut().read_to_vec().unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (r.status().as_u16(), v)
}

/// Issue 815: two structures of one file can have the same name.
#[test]
fn structures_of_one_name_are_told_apart_and_measured() {
    let lab = lab();
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom {
        slices: 12,
        series_uid: SERIES_A.into(),
        ..Phantom::default()
    };
    let mut files = write_phantom(&dir.path().join("ct"), &p).unwrap();
    let mask = dir.path().join("mask.dcm");
    let twins = ["Trachea and bronchus"; 2];
    patina_radiology::testing::write_named_mask(&mask, &p, "MANUAL", twins).unwrap();
    files.push(mask);
    let files: Vec<_> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    let all: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
    let studies = url(&lab, &lab.project, "studies");
    let sent = Some(multipart_body(&all));
    let r = send("POST", &studies, Some(&bearer("alice")), None, sent);
    assert_eq!(r.status, 200);

    // The menu of what can be measured.
    let list = format!(
        "{}/api/v1/projects/{}/features/{STUDY}/{SERIES_A}",
        lab.server.url, lab.project
    );
    let got = send("GET", &list, Some(&bearer("alice")), None, None).json();
    let names: Vec<&str> = (got["outlines"][0]["structures"].as_array())
        .unwrap_or_else(|| panic!("{got}"))
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    let apart = ["Trachea and bronchus (1)", "Trachea and bronchus (2)"];
    assert_eq!(names, apart, "{got}");

    let ask = |structures: &[&str]| {
        let body = json!({ "study": STUDY, "series": SERIES_A, "structures": structures });
        features(&lab, "alice", body)
    };
    let (s, r) = ask(&apart);
    assert_eq!(s, 200, "{r}");
    let done = over(&lab, &r["jobs"][0]);
    assert_eq!(done["state"], "done", "{done}");
    let tables = done["result"]["tables"].as_array().unwrap();
    assert_eq!(tables.len(), 2, "{done}");
    assert_ne!(tables[0]["name"], tables[1]["name"], "{done}");

    // Which of the two is not guessed.
    let (s, r) = ask(&["Trachea and bronchus"]);
    let said = if s == 200 {
        over(&lab, &r["jobs"][0]).to_string()
    } else {
        r.to_string()
    };
    assert!(said.contains("more than once"), "{said}");
}

#[test]
fn measures_an_outline_into_the_patient_data() {
    let lab = lab_for_agents();
    store_for_anatomy(&lab);
    let on = json!({ "study": STUDY, "series": SERIES_A });
    let ask = |extra: Value| {
        let mut b = on.clone();
        for (k, v) in extra.as_object().unwrap() {
            b[k] = v.clone();
        }
        b
    };
    let liver = ask(json!({ "structures": ["liver"] }));

    // Nothing is outlined yet, and bob only reads here.
    let (s, r) = features(&lab, "alice", liver.clone());
    assert_eq!(s, 400, "{r}");
    assert!(
        r["message"].as_str().unwrap().contains("not outlined"),
        "{r}"
    );
    assert_eq!(features(&lab, "bob", liver.clone()).0, 403);
    let (_, r) = anatomy(&lab, "alice", "POST", "", on.clone());
    assert_eq!(over(&lab, &r["jobs"][0])["state"], "done");
    let none = ask(json!({ "structures": [] }));
    assert_eq!(features(&lab, "alice", none).0, 400);
    let odd = ask(json!({ "structures": ["Liver"], "settings": "mr" }));
    assert_eq!(features(&lab, "alice", odd).0, 400);

    // One series, twice: its row is replaced, not doubled. A structure that
    // is not there does not stop the others.
    for _ in 0..2 {
        let two = ask(json!({ "structures": ["Liver", "Spleen"], "outlines": "patina" }));
        let (s, r) = features(&lab, "alice", two);
        assert_eq!(s, 200, "{r}");
        let done = over(&lab, &r["jobs"][0]);
        assert_eq!(done["state"], "done", "{done}");
        assert_eq!(done["result"]["failed"][0]["structure"], "Spleen", "{done}");
    }
    let tables = format!(
        "{}/api/v1/projects/{}/clinical",
        lab.server.url, lab.project
    );
    let got = send("GET", &tables, Some(&bearer("bob")), None, None).json();
    let got = got.as_array().unwrap();
    assert_eq!(got.len(), 1);
    let t = &got[0];
    assert_eq!(t["name"], "Liver on CT: features");
    assert_eq!(t["measured"]["scan_column"], "Scan");
    assert_eq!(t["measured"]["units"]["intensity_mean"], "HU");
    let rows = t["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["values"][0], format!("study:{STUDY}"));
    assert_eq!(rows[0]["values"][3], "no");

    // The whole project: only A has a liver.
    let (_, r) = features(&lab, "alice", json!({ "structures": ["Liver"] }));
    assert_eq!(
        (r["jobs"].as_array().unwrap().len(), &r["left_out"]),
        (1, &json!(2)),
        "{r}"
    );
    over(&lab, &r["jobs"][0]);

    // An agent reads the numbers. The volume agrees with the outline's own,
    // but for the 1 mm voxels it is measured in.
    let of_a = json!({ "project": lab.project, "study": STUDY, "series": SERIES_A });
    let r = agent(&lab, "scan_features", of_a.clone());
    let found = &r["structuredContent"];
    assert_eq!(found["outlines"][0]["structures"][0], "Liver", "{r}");
    let all = found["measured"][0]["features"].as_array().unwrap();
    let value = |n: &str| {
        all.iter().find(|f| f["name"] == n).unwrap()["value"]
            .as_f64()
            .unwrap()
    };
    let v = agent(&lab, "anatomy_volumes", of_a);
    let ml = v["structuredContent"]["structures"][0]["volume_ml"]
        .as_f64()
        .unwrap();
    assert!(
        (value("shape_volume") / 1000.0 / ml - 1.0).abs() < 0.03,
        "{ml}"
    );
    assert!(value("intensity_minimum") > -1000.0);
    assert!(value("intensity_minimum") < value("intensity_mean"));

    // Beside the patients, for people and agents.
    let data = format!(
        "{}/api/v1/projects/{}/patient-data",
        lab.server.url, lab.project
    );
    let raw = |to: &str, body: Option<&Value>| {
        let auth = bearer("alice");
        let r = match body {
            Some(b) => {
                let ask = http().post(to).header("authorization", &auth);
                let ask = ask.header("content-type", "application/json");
                ask.send(&b.to_string())
            }
            None => http().get(to).header("authorization", &auth).call(),
        };
        let mut r = r.unwrap();
        let text = r.body_mut().read_to_string().unwrap();
        assert_eq!(r.status().as_u16(), 200, "{text}");
        text
    };
    let patients =
        |to: &str, body: Option<&Value>| -> Value { serde_json::from_str(&raw(to, body)).unwrap() };
    let about = patients(&data, None);
    assert_eq!(about["measured"][0]["name"], "Liver on CT", "{about}");
    let volume = about["measured"][0]["numbers"][0].clone();
    assert_eq!(
        (&volume["label"], &volume["unit"]),
        (&json!("Volume"), &json!("mm³"))
    );
    let id = &volume["field"];
    let found = agent(
        &lab,
        "find_patients",
        json!({ "project": lab.project, "measured": [id], "filters": [{ "field": id, "from": 1 }] }),
    );
    let found = &found["structuredContent"];
    assert_eq!(found["found"], 1, "{found}");
    let one = &found["shown"][0]["measured"][0];
    assert_eq!(one["image"], format!("study:{STUDY}"));
    assert_eq!(one["checked"], "no");
    let sum = agent(
        &lab,
        "summarise_patients",
        json!({ "project": lab.project, "measured": [id], "x": id, "y": id }),
    );
    let sum = &sum["structuredContent"];
    let chart = &sum["charts"][0];
    assert_eq!(chart["label"], "Volume, Liver on CT", "{sum}");
    let note = chart["note"].as_str().unwrap();
    assert!(note.contains("checked by a person: 0 of 1"), "{note}");
    assert_eq!(sum["points"].as_array().unwrap().len(), 1);
    // Nobody checked the model's outline.
    let ask = json!({ "measured": [id], "checked": true });
    let sum = patients(&format!("{data}/summary"), Some(&ask));
    assert!(sum["charts"].as_array().unwrap().is_empty(), "{sum}");
    // As a file, for one project and for all.
    for at in [data, format!("{}/api/v1/patient-data", lab.server.url)] {
        let ask = json!({ "measured": [id] });
        let text = raw(&format!("{at}/export"), Some(&ask));
        let head = text.lines().next().unwrap();
        assert!(head.contains("\"Volume, Liver on CT (mm³)\""), "{head}");
        assert!(text.contains(&format!("study:{STUDY}")), "{text}");
    }
}

/// `method` on the project's workflows as `login`.
fn runs(lab: &Lab, login: &str, method: &str, at: &str, body: Value) -> (u16, Value) {
    let to = format!(
        "{}/api/v1/projects/{}/workflows{at}",
        lab.server.url, lab.project
    );
    let auth = bearer(login);
    let mut r = match method {
        "GET" => http().get(&to).header("authorization", &auth).call(),
        _ => http()
            .post(&to)
            .header("authorization", &auth)
            .header("content-type", "application/json")
            .send(body.to_string()),
    }
    .unwrap();
    let bytes = r.body_mut().read_to_vec().unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (r.status().as_u16(), v)
}

#[test]
fn a_workflow_measures_only_the_outlines_a_person_accepted() {
    // Its cases are Patient IDs: not for an agent nobody approved.
    let shut = lab();
    store_for_anatomy(&shut);
    let status = json!({ "project": shut.project });
    assert_eq!(agent(&shut, "workflow_status", status)["isError"], true);

    let lab = lab_for_agents();
    store_for_anatomy(&lab);
    let status = agent(&lab, "workflow_status", json!({ "project": lab.project }));
    assert!(status["isError"].is_null(), "{status}");
    let new = |network: &str| {
        json!({ "name": "Livers", "template": "ct-anatomy", "reviewers": ["alice"],
            "settings": { "structures": "Liver", "network": network } })
    };
    let (s, r) = runs(&lab, "alice", "POST", "", new("medium"));
    assert_eq!(s, 400, "{r}");
    assert_eq!(runs(&lab, "bob", "POST", "", new("coarse")).0, 403);
    let (s, r) = runs(&lab, "alice", "POST", "", new("coarse"));
    assert_eq!(s, 200, "{r}");
    let run = format!("/{}", r["id"].as_str().unwrap());
    let unit = format!("study:{STUDY}/{SERIES_A}");
    let states = || -> Value {
        let (_, r) = runs(&lab, "alice", "GET", &run, Value::Null);
        let slides = r["grid"]["cases"][0]["slides"].as_array().unwrap().clone();
        let one = slides.into_iter().find(|s| s["id"] == *unit).unwrap();
        one["states"].clone()
    };
    let go = || -> usize {
        let (s, r) = runs(&lab, "alice", "POST", &format!("{run}/run"), json!({}));
        assert_eq!(s, 200, "{r}");
        let jobs = r["jobs"].as_array().unwrap();
        for j in jobs {
            over(&lab, j);
        }
        jobs.len()
    };
    let answer = |body: Value| {
        let mut b = json!({ "slide": unit, "step": "check" });
        for (k, v) in body.as_object().unwrap() {
            b[k] = v.clone();
        }
        runs(&lab, "alice", "POST", &format!("{run}/answer"), b)
    };
    let table = || {
        let to = format!(
            "{}/api/v1/projects/{}/clinical",
            lab.server.url, lab.project
        );
        send("GET", &to, Some(&bearer("alice")), None, None).json()
    };

    // The scout of 3 slices is not in it; the scan with a gap can't be
    // outlined, and the run says why.
    assert_eq!(states(), json!(["ready", "waiting", "waiting"]));
    let yes = json!({ "answers": { "verdict": "accept" } });
    assert_eq!(answer(yes.clone()).0, 400, "nothing to check yet");
    assert_eq!(
        runs(&lab, "bob", "POST", &format!("{run}/run"), json!({})).0,
        403
    );
    assert_eq!(go(), 2);
    let (_, r) = runs(&lab, "alice", "GET", &run, Value::Null);
    assert_eq!(r["problems"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["problems"][0]["step"], "outline");
    assert!(r["records"].is_null());
    assert_eq!(states(), json!(["done", "ready", "waiting"]));
    let mine = format!("{}/api/v1/my-work", lab.server.url);
    let mine = send("GET", &mine, Some(&bearer("alice")), None, None).json();
    assert_eq!(mine["tasks"][0]["slide"], *unit, "{mine}");
    // Work says why the other scan waits, and only that one.
    let told: Vec<(&str, bool)> = mine["items"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|i| i["slides"].as_array().unwrap())
        .map(|s| (s["stage"].as_str().unwrap(), s["problem"].is_string()))
        .collect();
    assert!(told.contains(&("check", true)), "{mine}");
    assert!(
        told.iter().all(|(stage, p)| (*stage == "check") == *p),
        "{mine}"
    );

    // Only a person accepts, and nothing is measured before that.
    let by_agent = json!({ "answers": { "verdict": "accept" }, "agent": true });
    assert_eq!(answer(by_agent).0, 400);
    assert_eq!(table(), json!([]));
    let (s, r) = answer(yes.clone());
    assert_eq!(s, 200, "{r}");
    assert_eq!(states(), json!(["done", "done", "ready"]));
    go();
    assert_eq!(states(), json!(["done", "done", "done"]));
    let t = table();
    assert_eq!(t[0]["rows"].as_array().unwrap().len(), 1, "{t}");
    assert_eq!(t[0]["rows"][0]["values"][3], "yes");

    // Leaving the scan out after all takes its numbers away again.
    let (s, r) = answer(json!({ "answers": { "verdict": "leave out",
        "reasons": ["part of the organ is missed"] } }));
    assert_eq!(s, 200, "{r}");
    assert_eq!(states(), json!(["done", "done", "skipped"]));
    assert_eq!(table(), json!([]));

    // Outlines drawn again are to be checked again.
    answer(yes);
    let on = json!({ "study": STUDY, "series": SERIES_A });
    let (_, r) = anatomy(&lab, "alice", "POST", "", on);
    over(&lab, &r["jobs"][0]);
    assert_eq!(states(), json!(["done", "stale", "waiting"]));
}

const LATER: &str = "1.2.826.0.1.3680043.10.1234.9";
/// Of another patient.
const OTHERS: &str = "1.2.826.0.1.3680043.10.1234.8";

/// A call to the project's findings as `login`.
fn findings(lab: &Lab, login: &str, method: &str, rest: &str, body: &Value) -> (u16, Value) {
    let to = format!(
        "{}/api/v1/projects/{}/findings{rest}",
        lab.server.url, lab.project
    );
    let q = match method {
        "POST" => http().post(&to),
        "PUT" => http().put(&to),
        _ => {
            let a = send(method, &to, Some(&bearer(login)), None, None);
            return (a.status, a.json());
        }
    };
    let q = q.header("authorization", &bearer(login));
    let q = q.header("content-type", "application/json");
    let mut r = q.send(body.to_string()).unwrap();
    let bytes = r.body_mut().read_to_vec().unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (r.status().as_u16(), v)
}

/// One body scanned twice: 40 slices of 4 mm and, three months later, 80 of
/// 2 mm with pixels half as large. Gives the outline of its rod on slice 10
/// of the first.
fn store_two_dates(lab: &Lab) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let first = Phantom {
        slices: 40,
        spacing_mm: 4.0,
        thickness_mm: 4.0,
        pixel_mm: Some(4.0),
        ..Phantom::default()
    };
    let later = Phantom {
        slices: 80,
        size: 128,
        spacing_mm: 2.0,
        thickness_mm: 2.0,
        pixel_mm: Some(2.0),
        study_uid: LATER.into(),
        series_uid: format!("{LATER}.1"),
        study_date: "20270315".into(),
        frame_of_reference: format!("{LATER}.5"),
        ..Phantom::default()
    };
    let a = write_phantom(&dir.path().join("a"), &first).unwrap();
    let b = write_phantom(&dir.path().join("b"), &later).unwrap();
    let sop = std::fs::read(&a[10]).unwrap();
    let sop = patina_radiology::header_from_part10(&sop, "").unwrap();
    let other = Phantom {
        study_uid: OTHERS.into(),
        series_uid: format!("{OTHERS}.1"),
        patient_id: "PHANTOM-002".into(),
        ..first
    };
    let c = write_phantom(&dir.path().join("c"), &other).unwrap();
    for files in [a, b, c] {
        let files: Vec<_> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
        let files: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
        let to = url(lab, &lab.project, "studies");
        let sent = Some(multipart_body(&files));
        let r = send("POST", &to, Some(&bearer("alice")), None, sent);
        assert_eq!(r.status, 200);
    }
    json!({ "on": "scan", "scan": format!("study:{STUDY}"), "series": SERIES_A,
        "instance": sop.sop_instance, "slice": 10, "closed": true,
        "points": [[20, 28], [28, 28], [28, 36], [20, 36]], "spacing": [4.0, 4.0] })
}

#[test]
fn a_finding_is_looked_for_on_the_next_ct_and_a_person_settles_it() {
    let lab = lab_for_agents();
    let outline = store_two_dates(&lab);
    let body = json!({ "name": "Nodule", "color": "#ffb224", "marks": [outline] });
    let (s, f) = findings(&lab, "alice", "POST", "", &body);
    assert_eq!(s, 200, "{f}");
    let id = f["id"].as_str().unwrap().to_owned();
    let (to, one) = (format!("/{id}/carry"), format!("/{id}"));

    // Who may: bob only reads here, and carol does not see the project.
    assert_eq!(findings(&lab, "bob", "POST", &to, &json!({})).0, 403);
    assert_eq!(findings(&lab, "carol", "POST", &to, &json!({})).0, 404);
    let (_, all) = findings(&lab, "bob", "GET", "", &Value::Null);
    assert_eq!(all["can_carry"], false);

    // An agent asks, without saying which scan: the next by date is taken.
    let ask = json!({ "project": lab.project, "finding": id });
    let r = agent(&lab, "carry_finding", ask);
    assert!(r["isError"].is_null(), "{r}");
    let done = over(&lab, &r["structuredContent"]);
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(
        (&done["result"]["study"], &done["result"]["checked"]),
        (&json!(LATER), &json!(false))
    );
    let r = agent(&lab, "list_findings", json!({ "project": lab.project }));
    let all = &r["structuredContent"];
    assert_eq!(all["can_carry"], true);
    let f = &all["findings"][0];
    let mark = &f["marks"][1];
    assert_eq!(f["marks"][0]["slice"], 10);
    assert_eq!(
        mark["carried"],
        json!({ "from": SERIES_A, "sure": true, "checked": false })
    );
    // No size, and about the same place: twice the slice, row and column.
    assert!(mark["spacing"].is_null(), "{mark}");
    assert!(
        (20..=22).contains(&mark["slice"].as_u64().unwrap()),
        "{mark}"
    );
    let points: Vec<[f64; 2]> = serde_json::from_value(mark["points"].clone()).unwrap();
    for (k, want) in [48.0, 64.0].into_iter().enumerate() {
        let mid = points.iter().map(|p| p[k]).sum::<f64>() / points.len() as f64;
        assert!((mid - want).abs() < 2.0, "{k}: {mid} {want}");
    }

    // Asked again, it takes the place of the one nobody looked at.
    let on = json!({ "study": LATER, "mark": 0 });
    let (s, job) = findings(&lab, "alice", "POST", &to, &on);
    assert_eq!(s, 200, "{job}");
    assert_eq!(over(&lab, &job)["state"], "done");
    let (_, all) = findings(&lab, "alice", "GET", "", &Value::Null);
    let f = &all["findings"][0];
    assert_eq!(f["marks"].as_array().unwrap().len(), 2, "{f}");

    // A person says it is there. It can't be given a size, and isn't looked
    // for again.
    let mut new = json!({ "name": "Nodule", "color": "#ffb224", "marks": f["marks"] });
    new["marks"][1]["carried"]["checked"] = true.into();
    let mut sized = new.clone();
    sized["marks"][1]["spacing"] = json!([2.0, 2.0]);
    let change = |b: &Value| json!({ "base_revision": f["revision"], "finding": b });
    assert_eq!(findings(&lab, "alice", "PUT", &one, &change(&sized)).0, 400);
    assert_eq!(findings(&lab, "alice", "PUT", &one, &change(&new)).0, 200);
    let (s, r) = findings(&lab, "alice", "POST", &to, &on);
    assert_eq!(s, 409, "{r}");

    // What can't start: the same study, a place instead of an outline, and a
    // patient with no later CT.
    let same = json!({ "study": STUDY });
    assert_eq!(findings(&lab, "alice", "POST", &to, &same).0, 400);
    let (s, r) = findings(&lab, "alice", "POST", &to, &json!({ "study": OTHERS }));
    assert_eq!(s, 400, "{r}");
    assert!(r["message"].as_str().unwrap().contains("another patient"));
    let place = json!({ "mark": 1, "study": STUDY });
    assert_eq!(findings(&lab, "alice", "POST", &to, &place).0, 400);
    let mut last = outline;
    last["scan"] = format!("study:{LATER}").into();
    let body = json!({ "name": "Last", "color": "#ffb224", "marks": [last] });
    let (_, f) = findings(&lab, "alice", "POST", "", &body);
    let to = format!("/{}/carry", f["id"].as_str().unwrap());
    let (s, r) = findings(&lab, "alice", "POST", &to, &json!({}));
    assert_eq!(s, 400);
    assert!(r["message"].as_str().unwrap().contains("later CT"), "{r}");
}
