//! Server commands: sign in and out, list a server's projects, create and
//! open them, and ask what the open project allows. The source list and
//! the sign-in dialog run these, and so can agents over MCP.

use patina_api::{Command, Extension, Menu, Registry, Value, json};
use patina_core::Action;

pub struct ServerCommands;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn need(args: &Value, key: &str) -> Result<String, String> {
    opt_str(args, key).ok_or_else(|| format!("{key} is required"))
}

const SERVER: &str = "The server's URL or name, as server.list shows it";

/// What the open project allows, with the reason for each refusal.
pub fn access_json(access: &patina_core::Access) -> Value {
    let mut may = serde_json::Map::new();
    let mut why = serde_json::Map::new();
    for (k, a) in [
        ("view", Action::View),
        ("annotate", Action::Annotate),
        ("edit_others_annotations", Action::EditOthersAnnotations),
        ("organise", Action::Organise),
        ("manage", Action::Manage),
    ] {
        let r = access.check(a);
        may.insert(k.into(), r.is_ok().into());
        if let Err(reason) = r {
            why.insert(k.into(), reason.into());
        }
    }
    json!({
        "user": access.user,
        "owner": access.owner,
        "group": access.group,
        "level": access.level,
        "role": access.role,
        "admin": access.admin,
        "may": may,
        "reasons": why,
    })
}

impl Extension for ServerCommands {
    fn name(&self) -> &'static str {
        "servers"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::with_args(
                "server.sign-in",
                "Sign in to a server…",
                Menu::File,
                obj(
                    json!({
                        "url": {"type": "string", "description": "The server's address, such as https://patina.example.org"},
                        "login": {"type": "string"},
                        "password": {"type": "string"}
                    }),
                    &[],
                ),
                |v, args| {
                    let (Some(url), Some(login), Some(password)) = (
                        opt_str(args, "url"),
                        opt_str(args, "login"),
                        args["password"].as_str().map(str::to_owned),
                    ) else {
                        v.request_sign_in(opt_str(args, "url").as_deref());
                        return Ok(Value::Null);
                    };
                    v.sign_in(&url, &login, &password)
                },
            )
            .describe("Sign in to a Patina server with a login and password. The server is remembered, so its projects show under Sources next time."),
        );
        r.add(
            Command::with_args(
                "server.sign-in-guest",
                "Try a server as a guest",
                Menu::File,
                obj(
                    json!({"url": {"type": "string", "description": "The server's address"}}),
                    &["url"],
                ),
                |v, args| v.sign_in_guest(&need(args, "url")?),
            )
            .hidden()
            .describe("Sign in to a server that offers guest access (sign_in includes \"guest\" in server.sign-in-methods) as a new guest account with no password. Guests' projects are deleted after they go unused."),
        );
        r.add(
            Command::with_args(
                "server.open-view-only",
                "Open a view-only site",
                Menu::File,
                obj(
                    json!({"url": {"type": "string", "description": "The site's address"}}),
                    &["url"],
                ),
                |v, args| v.open_view_only(&need(args, "url")?),
            )
            .hidden()
            .describe("Open a view-only Patina site (anonymous is true in server.sign-in-methods): no account, no sign-in; its projects can be looked at but not changed. It is remembered like a server."),
        );
        r.add(
            Command::with_args(
                "server.sign-in-methods",
                "Sign-in methods",
                Menu::File,
                obj(
                    json!({"url": {"type": "string", "description": "The server's address"}}),
                    &["url"],
                ),
                |v, args| v.sign_in_methods(&need(args, "url")?),
            )
            .read_only()
            .hidden()
            .describe("What a server offers for signing in, before signing in: password and single sign-on, with each provider's id and label; anonymous is true for a view-only site that needs no sign-in (server.open-view-only), read_only when it takes no changes."),
        );
        r.add(
            Command::with_args(
                "server.sign-in-sso",
                "Sign in with single sign-on",
                Menu::File,
                obj(
                    json!({
                        "url": {"type": "string", "description": "The server's address"},
                        "provider": {"type": "string", "description": "A provider id from server.sign-in-methods; optional when the server has one"}
                    }),
                    &["url"],
                ),
                |v, args| v.sign_in_sso(&need(args, "url")?, opt_str(args, "provider").as_deref()),
            )
            .hidden()
            .describe("Sign in to a server through its single sign-on provider (Keycloak, Entra ID, Google, ...) in the system browser. Returns at once; the person finishes in the browser and the server then shows as signed in (see server.list). Needs a browser on this computer: use server.sign-in-device otherwise."),
        );
        r.add(
            Command::with_args(
                "server.sign-in-device",
                "Sign in with a code",
                Menu::File,
                obj(
                    json!({"url": {"type": "string", "description": "The server's address"}}),
                    &["url"],
                ),
                |v, args| v.sign_in_device(&need(args, "url")?),
            )
            .hidden()
            .describe("Sign in with a device code, for when there is no browser here (headless, over SSH, an agent). Returns user_code and verification_uri: tell the person to open the address and type the code, then sign in there with single sign-on or a password. The server shows as signed in (server.list) once they approve; codes last 10 minutes."),
        );
        r.add(
            Command::with_args(
                "server.sign-out",
                "Sign out of a server",
                Menu::File,
                obj(
                    json!({"server": {"type": "string", "description": SERVER}}),
                    &["server"],
                ),
                |v, args| {
                    v.sign_out(&need(args, "server")?)?;
                    Ok(Value::Null)
                },
            )
            .hidden()
            .describe("Sign out of a server and forget its sign-in."),
        );
        r.add(
            Command::with_args(
                "server.accept-terms",
                "Accept a server's terms of use",
                Menu::File,
                obj(
                    json!({"server": {"type": "string", "description": SERVER}}),
                    &["server"],
                ),
                |v, args| {
                    v.accept_terms(&need(args, "server")?)?;
                    Ok(Value::Null)
                },
            )
            .hidden()
            .describe("Accept the terms of use a server asks for (server.list shows them under terms, with their text). Only on the person's say-so: it records that they agreed. Until then nothing else on that server works; to decline, sign out (server.sign-out)."),
        );
        // The desktop's File > Sign out…: with one server signed in, leave
        // it; with several, show Home, where each server has its own
        // Sign out button.
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "server.sign-out-menu",
                "Sign out…",
                Menu::File,
                obj(json!({}), &[]),
                |v, _| {
                    let servers = v.servers();
                    let signed_in: Vec<String> = servers
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|s| s["signed_in"] == true && s["local"] != true)
                        .filter_map(|s| s["url"].as_str().map(str::to_owned))
                        .collect();
                    match signed_in.as_slice() {
                        [] => Err("not signed in to any server".into()),
                        [one] => {
                            v.sign_out(one)?;
                            v.notify(format!("Signed out of {one}"));
                            Ok(json!({ "signed_out": one }))
                        }
                        many => {
                            v.go("home")?;
                            v.notify("Signed in to several servers: choose one to sign out of under Servers".into());
                            Ok(json!({ "choose": many }))
                        }
                    }
                },
            )
            .describe("Sign out of the server you are signed in to. With several, shows Home to choose one (or call server.sign-out with its address)."),
        );
        // The browser build talks to one server, the page's own: File >
        // Sign out leaves it from anywhere, not only the start screen.
        #[cfg(target_arch = "wasm32")]
        r.add(
            Command::with_args(
                "server.sign-out-here",
                "Sign out",
                Menu::File,
                obj(json!({}), &[]),
                |v, _| {
                    let here = patina_remote::http::page_origin().unwrap_or_default();
                    v.sign_out(&here)?;
                    Ok(Value::Null)
                },
            )
            .describe("Sign out of this server in the browser and go to its front page."),
        );
        r.add(
            Command::with_args(
                "server.list",
                "Servers",
                Menu::File,
                obj(json!({}), &[]),
                |v, _| Ok(v.servers()),
            )
            .read_only()
            .hidden()
            .describe(
                "The servers the app knows: URL, name, login, whether signed in, and any error.",
            ),
        );
        r.add(
            Command::with_args(
                "server.projects",
                "Server projects",
                Menu::File,
                obj(json!({"server": {"type": "string", "description": SERVER}}), &["server"]),
                |v, args| v.server_projects(&need(args, "server")?),
            )
            .read_only()
            .hidden()
            .describe("The projects on a server you may see, with group, permission level, owner and what you may do in each."),
        );
        r.add(
            Command::with_args(
                "server.new-project",
                "New server project",
                Menu::File,
                obj(
                    json!({
                        "server": {"type": "string", "description": SERVER},
                        "name": {"type": "string"},
                        "group": {"type": "string", "description": "Group name; optional if you are in one group"}
                    }),
                    &["server", "name"],
                ),
                |v, args| {
                    let server = need(args, "server")?;
                    let p = v.create_server_project(
                        &server,
                        &need(args, "name")?,
                        opt_str(args, "group").as_deref(),
                    )?;
                    let id = p["id"].as_str().unwrap_or_default().to_owned();
                    v.open_server_project(&server, &id)
                },
            )
            .hidden()
            .describe("Create a project on a server, in one of your groups, and open it."),
        );
        r.add(
            Command::with_args(
                "server.open-project",
                "Open server project",
                Menu::File,
                obj(
                    json!({
                        "server": {"type": "string", "description": SERVER},
                        "project": {"type": "string", "description": "Project id or name"}
                    }),
                    &["server", "project"],
                ),
                |v, args| v.open_server_project(&need(args, "server")?, &need(args, "project")?),
            )
            .hidden()
            .describe("Open a project on a signed-in server in the browser. It behaves like a local project, within your group's permissions."),
        );
        r.add(
            Command::with_args("project.access", "Project access", Menu::File, obj(json!({}), &[]), |v, _| {
                Ok(match v.project_access() {
                    Some(a) => access_json(&a),
                    None => json!({ "local": true, "may": "everything" }),
                })
            })
            .read_only()
            .hidden()
            .needs_project()
            .describe("What you may do in the open project (view, annotate, edit others' annotations, organise, manage) and why not. Local projects allow everything."),
        );
    }
}
