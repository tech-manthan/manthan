//! Admin authorisation over the whole `/admin/*` route table, and the audit trail of every admin
//! write.

use std::collections::{BTreeMap, BTreeSet};

use manthan_e2e::{MODEL, Resp, Server, fill_path, operations};
use manthan_protocol::manthan::Role;
use reqwest::Method;
use serde_json::{Value, json};

/// `(METHOD, path)` of every `/admin` row in `docs/specs/api.md`.
fn spec_admin_routes() -> BTreeSet<(String, String)> {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/specs/api.md");
    let text = std::fs::read_to_string(file).expect("api.md");
    let mut out = BTreeSet::new();
    for line in text.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        // ["", "#", "METHOD", "`path`", ...]
        if cells.len() < 4 || !cells[1].chars().all(|c| c.is_ascii_digit()) || cells[1].is_empty() {
            continue;
        }
        let method = cells[2];
        let path = cells[3].trim_matches('`');
        if ["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&method) && path.starts_with("/admin")
        {
            out.insert((method.to_owned(), path.to_owned()));
        }
    }
    out
}

async fn openapi_admin_routes(server: &Server, admin: &str) -> Vec<(Method, String)> {
    let openapi = server.get("/openapi.json", admin).await;
    assert_eq!(openapi.status, 200, "{}", openapi.text);
    let routes = operations(&openapi.body, "/admin");
    let from_openapi: BTreeSet<(String, String)> = routes
        .iter()
        .map(|(m, p)| (m.as_str().to_owned(), p.clone()))
        .collect();
    let spec = spec_admin_routes();
    assert_eq!(
        from_openapi, spec,
        "the OpenAPI document and api.md disagree on the /admin routes"
    );
    routes
}

fn body_for(method: &Method) -> Option<Value> {
    (*method != Method::GET && *method != Method::DELETE).then(|| json!({}))
}

/// The database without the columns a refused request may legitimately touch (none so far).
async fn snapshot(server: &Server) -> String {
    server.dump_db().await
}

/// Threat: T-ADM-01, T-KEY-02. `member_gets_403_on_every_admin_route`: every `/admin/*`
/// operation of the OpenAPI document (checked against api.md, so a new route is covered
/// automatically) refuses a member JWT with 403 `admin_required`, no credentials with 401, and an
/// admin's API key with 403 `api_key_not_allowed`; nothing in the database changes.
#[tokio::test]
async fn member_gets_403_on_every_admin_route() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    let routes = openapi_admin_routes(&server, &admin).await;
    assert!(routes.len() >= 54, "{} admin routes", routes.len());
    let (admin_key, _) = server.api_key(&admin, json!({"name": "admin-key"})).await;
    server.user("member@example.test", Role::Member).await;
    let member = server.login("member@example.test").await;
    // An accepted key records when it was last used, written behind in a 1 s batch and then
    // at most once a minute. Use the key once and let that write land before the snapshot,
    // so the comparison does not depend on how fast the loop below runs.
    let r = server
        .call(Method::GET, "/admin/users", &admin_key, None)
        .await;
    assert_eq!(r.status, 403, "admin key: {}", r.text);
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

    let before = snapshot(&server).await;
    for (method, path) in &routes {
        let url = fill_path(path);
        let r = server
            .call(method.clone(), &url, &member, body_for(method))
            .await;
        assert_eq!(
            (r.status, r.code().as_str()),
            (403, "admin_required"),
            "member {method} {path}: {}",
            r.text
        );
        let r = server
            .call(method.clone(), &url, "", body_for(method))
            .await;
        assert_eq!(r.status, 401, "anonymous {method} {path}: {}", r.text);
        let r = server
            .call(method.clone(), &url, &admin_key, body_for(method))
            .await;
        assert_eq!(
            (r.status, r.code().as_str()),
            (403, "api_key_not_allowed"),
            "admin key {method} {path}: {}",
            r.text
        );
    }
    let after = snapshot(&server).await;
    let changed: Vec<_> = after
        .lines()
        .filter(|l| !before.lines().any(|b| b == *l))
        .collect();
    assert!(
        changed.is_empty(),
        "refused calls changed the database: {changed:#?}"
    );
    server.stop().await;
}

/// Threat: T-KEY-02. `api_key_rejected_on_key_invite_and_admin_routes`: even an admin's key
/// cannot manage keys or invites (the `/admin/*` part is in
/// `member_gets_403_on_every_admin_route`).
#[tokio::test]
async fn api_key_rejected_on_key_invite_and_admin_routes() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    let (key, id) = server.api_key(&admin, json!({"name": "k"})).await;
    for (method, path) in [
        (Method::POST, "/v1/me/api-keys".to_owned()),
        (Method::GET, "/v1/me/api-keys".to_owned()),
        (Method::DELETE, format!("/v1/me/api-keys/{id}")),
        (Method::POST, "/v1/me/invites".to_owned()),
        (Method::GET, "/v1/me/invites".to_owned()),
        (Method::GET, "/admin/users".to_owned()),
        (Method::GET, "/openapi.json".to_owned()),
    ] {
        // Valid bodies, so that only the credential can be the reason.
        let body = (method == Method::POST).then(|| json!({"name": "k2", "role": "member"}));
        let r = server.call(method.clone(), &path, &key, body).await;
        assert_eq!(
            (r.status, r.code().as_str()),
            (403, "api_key_not_allowed"),
            "{method} {path}: {}",
            r.text
        );
    }
    assert_eq!(
        server.get("/v1/models", &key).await.status,
        200,
        "the key still works"
    );
    server.stop().await;
}

/// One admin write and the audit action it must record.
struct Write {
    method: Method,
    /// The OpenAPI path template.
    template: &'static str,
    /// The concrete path.
    path: String,
    body: Option<Value>,
    action: &'static str,
}

fn write(
    method: Method,
    template: &'static str,
    path: impl Into<String>,
    body: Option<Value>,
    action: &'static str,
) -> Write {
    Write {
        method,
        template,
        path: path.into(),
        body,
        action,
    }
}

/// Catalog writes reach Hugging Face or the Ollama store; their audit entries are tested in
/// `crates/manthan-gateway/tests/gateway/catalog.rs` against a mock Hub. The rest are routes whose
/// feature is not built yet: they answer 403 or 501 and write nothing, and their audit check comes
/// with the feature (`crates/manthan-gateway/src/planned.rs`).
const NOT_HERE: &[(&str, &str)] = &[
    ("POST", "/admin/catalog/downloads"),
    ("DELETE", "/admin/catalog/downloads/{download_id}"),
    ("POST", "/admin/catalog/ollama/import"),
    ("POST", "/admin/identity-providers"),
    ("PATCH", "/admin/identity-providers/{idp_id}"),
    ("DELETE", "/admin/identity-providers/{idp_id}"),
    ("POST", "/admin/orgs"),
    ("DELETE", "/admin/workers/{worker_id}"),
    ("POST", "/admin/reports/{report_id}/resolve"),
];

async fn run(server: &Server, admin: &str, w: &Write) -> Resp {
    let r = server
        .call(w.method.clone(), &w.path, admin, w.body.clone())
        .await;
    assert!(
        (200..300).contains(&r.status),
        "{} {}: {} {}",
        w.method,
        w.path,
        r.status,
        r.text
    );
    r
}

fn id(r: &Resp) -> String {
    r.body["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no id: {}", r.text))
        .to_owned()
}

/// Threat: T-ADM-03. `every_admin_mutation_writes_audit_entry`: every `POST/PUT/PATCH/DELETE`
/// admin route (from the OpenAPI document; the test fails when one is not exercised) is called
/// with a valid body, and each call leaves an audit entry with the catalogued action, the admin
/// as `actor_user_id`, the client IP and the response's request id. `manthan-server flags set`
/// writes `actor_kind = cli`.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn every_admin_mutation_writes_audit_entry() {
    let server = Server::start("\n[flags.auth.signup]\nper_ip_limit = 0\n").await;
    let (admin_user, admin) = server.admin().await;
    let admin_id = admin_user.user.id.to_string();
    let routes = openapi_admin_routes(&server, &admin).await;
    let mut done: Vec<(Write, String)> = Vec::new();

    macro_rules! go {
        ($w:expr) => {{
            let w = $w;
            let r = run(&server, &admin, &w).await;
            let request_id = r.header("x-request-id").expect("x-request-id");
            done.push((w, request_id));
            r
        }};
    }

    // Users.
    let r = go!(write(
        Method::POST,
        "/admin/users",
        "/admin/users",
        Some(
            json!({"email": "made@example.test", "role": "member", "password": "made-horse-battery-1", "email_verified": true})
        ),
        "user.create"
    ));
    let user = id(&r);
    go!(write(
        Method::PATCH,
        "/admin/users/{user_id}",
        format!("/admin/users/{user}"),
        Some(json!({"display_name": "Made"})),
        "user.update"
    ));
    go!(write(
        Method::POST,
        "/admin/users/{user_id}/revoke-sessions",
        format!("/admin/users/{user}/revoke-sessions"),
        Some(json!({})),
        "user.sessions_revoked"
    ));
    go!(write(
        Method::POST,
        "/admin/users/{user_id}/password-reset",
        format!("/admin/users/{user}/password-reset"),
        Some(json!({})),
        "user.password_reset"
    ));
    let made = server
        .post(
            "/auth/login",
            "",
            json!({"email": "made@example.test", "password": "made-horse-battery-1", "token_delivery": "body"}),
        )
        .await;
    assert_eq!(made.status, 200, "{}", made.text);
    let (_, key) = server
        .api_key(
            made.body["access_token"].as_str().unwrap(),
            json!({"name": "k"}),
        )
        .await;
    go!(write(
        Method::DELETE,
        "/admin/api-keys/{key_id}",
        format!("/admin/api-keys/{key}"),
        None,
        "api_key.revoke"
    ));

    // Invites and the waitlist.
    let r = go!(write(
        Method::POST,
        "/admin/invites",
        "/admin/invites",
        Some(json!({"role": "member"})),
        "invite.create"
    ));
    let invite = id(&r);
    go!(write(
        Method::DELETE,
        "/admin/invites/{invite_id}",
        format!("/admin/invites/{invite}"),
        None,
        "invite.revoke"
    ));
    for email in ["wl1@example.test", "wl2@example.test"] {
        let r = server
            .post(
                "/auth/waitlist",
                "",
                json!({"email": email, "display_name": "W", "message": ""}),
            )
            .await;
        assert_eq!(r.status, 202, "{}", r.text);
    }
    let mut entries = BTreeMap::new();
    for email in ["wl1@example.test", "wl2@example.test"] {
        let entry = server.waitlist_entry(&admin, email).await;
        entries.insert(email, entry["id"].as_str().unwrap().to_owned());
    }
    go!(write(
        Method::POST,
        "/admin/waitlist/{wl_id}/approve",
        format!("/admin/waitlist/{}/approve", entries["wl1@example.test"]),
        Some(json!({})),
        "waitlist.approve"
    ));
    go!(write(
        Method::POST,
        "/admin/waitlist/{wl_id}/deny",
        format!("/admin/waitlist/{}/deny", entries["wl2@example.test"]),
        Some(json!({})),
        "waitlist.deny"
    ));

    // Models and aliases.
    let r = go!(write(
        Method::POST,
        "/admin/models",
        "/admin/models",
        Some(
            json!({"name": "e2e-extra", "backend": "mock", "capabilities": ["chat"], "load_mode": "on_demand", "ctx_size": 4096, "max_output_tokens": 512})
        ),
        "model.create"
    ));
    let model = id(&r);
    go!(write(
        Method::PATCH,
        "/admin/models/{model_id}",
        format!("/admin/models/{model}"),
        Some(json!({"idle_unload": "5m"})),
        "model.update"
    ));
    go!(write(
        Method::POST,
        "/admin/models/{model_id}/load",
        format!("/admin/models/{model}/load"),
        Some(json!({})),
        "model.load"
    ));
    go!(write(
        Method::POST,
        "/admin/models/{model_id}/unload",
        format!("/admin/models/{model}/unload"),
        Some(json!({"force": true})),
        "model.unload"
    ));
    go!(write(
        Method::PUT,
        "/admin/model-aliases/{alias}",
        "/admin/model-aliases/e2e-fast",
        Some(json!({"model": MODEL})),
        "model.alias.set"
    ));
    go!(write(
        Method::DELETE,
        "/admin/model-aliases/{alias}",
        "/admin/model-aliases/e2e-fast",
        None,
        "model.alias.delete"
    ));
    go!(write(
        Method::DELETE,
        "/admin/models/{model_id}",
        format!("/admin/models/{model}"),
        None,
        "model.delete"
    ));

    // Plans.
    let r = go!(write(
        Method::POST,
        "/admin/plans",
        "/admin/plans",
        Some(
            json!({"name": "e2e-plan", "display_name": "E2E", "rpm": 10, "tokens_per_day": 1000,
                    "concurrent_streams": 1, "max_context": 2048, "max_output_tokens": 256})
        ),
        "plan.create"
    ));
    let plan = id(&r);
    go!(write(
        Method::PATCH,
        "/admin/plans/{plan_id}",
        format!("/admin/plans/{plan}"),
        Some(json!({"rpm": 20})),
        "plan.update"
    ));
    go!(write(
        Method::DELETE,
        "/admin/plans/{plan_id}",
        format!("/admin/plans/{plan}"),
        None,
        "plan.delete"
    ));

    // Flags.
    go!(write(
        Method::PUT,
        "/admin/flags/{key}/override",
        "/admin/flags/features.logprobs/override",
        Some(json!({"value": true, "note": "e2e"})),
        "flag.override.set"
    ));
    go!(write(
        Method::DELETE,
        "/admin/flags/{key}/override",
        "/admin/flags/features.logprobs/override",
        None,
        "flag.override.clear"
    ));
    let r = go!(write(
        Method::POST,
        "/admin/flags/{key}/rules",
        "/admin/flags/features.vision/rules",
        Some(
            json!({"match": {"roles": ["admin"]}, "value": false, "priority": 100, "enabled": true, "description": ""})
        ),
        "flag.rule.create"
    ));
    let rule = id(&r);
    go!(write(
        Method::PATCH,
        "/admin/flags/{key}/rules/{rule_id}",
        format!("/admin/flags/features.vision/rules/{rule}"),
        Some(json!({"priority": 50})),
        "flag.rule.update"
    ));
    go!(write(
        Method::DELETE,
        "/admin/flags/{key}/rules/{rule_id}",
        format!("/admin/flags/features.vision/rules/{rule}"),
        None,
        "flag.rule.delete"
    ));

    // A test mail (log mailer: written to mail.log, nothing leaves the machine).
    let r = go!(write(
        Method::POST,
        "/admin/email/test",
        "/admin/email/test",
        Some(json!({})),
        "email.test"
    ));
    assert_eq!(r.body["sent"], true, "{}", r.text);

    // An MCP connector without sign-in. Its address is on this machine, so the test is refused
    // by the address guard before any connection is made, and is still audited.
    let r = go!(write(
        Method::POST,
        "/admin/connectors",
        "/admin/connectors",
        Some(json!({"name": "wiki", "url": "http://127.0.0.1:9/mcp"})),
        "connector.create"
    ));
    let connector = id(&r);
    go!(write(
        Method::PATCH,
        "/admin/connectors/{connector_id}",
        format!("/admin/connectors/{connector}"),
        Some(json!({"title": "Wiki"})),
        "connector.update"
    ));
    let r = go!(write(
        Method::POST,
        "/admin/connectors/{connector_id}/test",
        format!("/admin/connectors/{connector}/test"),
        Some(json!({})),
        "connector.test"
    ));
    assert_eq!(r.body["ok"], false, "{}", r.text);
    go!(write(
        Method::DELETE,
        "/admin/connectors/{connector_id}",
        format!("/admin/connectors/{connector}"),
        None,
        "connector.delete"
    ));

    // Deletion and erasure last.
    go!(write(
        Method::DELETE,
        "/admin/users/{user_id}",
        format!("/admin/users/{user}"),
        None,
        "user.delete"
    ));
    go!(write(
        Method::POST,
        "/admin/users/{user_id}/anonymise",
        format!("/admin/users/{user}/anonymise"),
        Some(json!({})),
        "user.anonymise"
    ));

    // Every write route was exercised.
    let exercised: BTreeSet<(String, &str)> = done
        .iter()
        .map(|(w, _)| (w.method.as_str().to_owned(), w.template))
        .chain(NOT_HERE.iter().map(|(m, p)| ((*m).to_owned(), *p)))
        .collect();
    let writes: BTreeSet<(String, &str)> = routes
        .iter()
        .filter(|(m, _)| *m != Method::GET)
        .map(|(m, p)| (m.as_str().to_owned(), p.as_str()))
        .collect();
    let missing: Vec<_> = writes.difference(&exercised).collect();
    assert!(
        missing.is_empty(),
        "admin writes without an audit check: {missing:?}"
    );

    // One entry per call, found by request id.
    let entries = server.audit(&admin, "").await;
    for (w, request_id) in &done {
        let entry = entries
            .iter()
            .find(|e| e["request_id"] == *request_id && e["action"] == w.action)
            .unwrap_or_else(|| {
                let seen: Vec<_> = entries
                    .iter()
                    .filter(|e| e["request_id"] == *request_id)
                    .map(|e| e["action"].clone())
                    .collect();
                panic!(
                    "{} {}: no `{}` entry (saw {seen:?})",
                    w.method, w.path, w.action
                )
            });
        assert_eq!(entry["actor_user_id"], admin_id.as_str(), "{entry}");
        assert_eq!(entry["actor_kind"], "user", "{entry}");
        assert_eq!(entry["ip"], "127.0.0.1", "{entry}");
    }

    // The CLI writes actor_kind = cli.
    let loaded = manthan_e2e::load(&server.dir.path().join("manthan.toml"));
    let mut out = Vec::new();
    manthan_server::commands::flags(
        loaded,
        std::collections::BTreeMap::new(),
        manthan_server::cli::FlagsCommand::Set {
            key: "features.logprobs".to_owned(),
            value: "true".to_owned(),
            note: "cli".to_owned(),
        },
        &mut out,
    )
    .await
    .expect("flags set");
    let cli = server.audit(&admin, "flag.override.set").await;
    assert!(
        cli.iter().any(|e| e["actor_kind"] == "cli"),
        "no cli entry: {cli:#?}"
    );
    server.stop().await;
}
