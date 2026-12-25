//! SCIM 2.0 provisioning with requests shaped like those Okta and Microsoft Entra ID send.

// Each test walks one story from start to end; `uid` and `gid` name a user and a group.
#![allow(clippy::too_many_lines, clippy::similar_names)]

use http::StatusCode;
use manthan_auth::testing::{session, user};
use manthan_db::NewUser;
use manthan_gateway::testing::TestApp;
use manthan_protocol::manthan::{Role, SignupSource};
use manthan_protocol::time::Clock as _;
use serde_json::{Value, json};

use crate::common::*;

struct Org {
    app: TestApp,
    id: String,
    token: String,
}

async fn account(app: &TestApp, name: &str, role: Role) {
    let mut u = user(role);
    u.email = format!("{name}@example.test");
    let now = app.clock.now();
    let new = NewUser {
        id: u.id,
        email: u.email.clone(),
        email_normalized: u.email.clone(),
        display_name: name.to_owned(),
        role,
        plan_id: u.plan.plan_id,
        signup_source: SignupSource::Admin,
        invited_by: None,
        email_verified_at: Some(now),
        created_at: now,
    };
    app.state.repos.users.create(new, None, None).await.unwrap();
    app.auth.insert(name, session(u, now));
}

async fn org(app: TestApp, owner: &str, slug: &str) -> Org {
    account(&app, owner, Role::Member).await;
    let body = json!({"slug": slug, "name": slug, "owner_email": format!("{owner}@example.test")});
    let created = json(
        send(
            &app.state,
            json_req("POST", "/admin/orgs", Some("root"), &body),
        )
        .await,
    )
    .await;
    let id = created["id"].as_str().unwrap().to_owned();
    let path = format!("/v1/orgs/{id}/scim-tokens");
    let response = send(
        &app.state,
        json_req("POST", &path, Some(owner), &json!({"name": "idp"})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let made = json(response).await;
    let token = made["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("mks_"));
    assert_eq!(made["scim_token"]["prefix"], json!(&token[..12]));
    Org { app, id, token }
}

async fn setup() -> Org {
    let app = TestApp::new();
    app.flags.set("orgs.enabled", json!(true));
    app.flags.set("orgs.scim.enabled", json!(true));
    account(&app, "root", Role::Admin).await;
    org(app, "owner", "acme").await
}

async fn scim(
    app: &TestApp,
    method: &str,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = req(method, path).header("authorization", format!("Bearer {token}"));
    b = b.header("content-type", "application/scim+json");
    let body = body.map_or_else(String::new, |b| b.to_string());
    let response = send(&app.state, b.body(axum::body::Body::from(body)).unwrap()).await;
    let status = response.status();
    if status != StatusCode::NO_CONTENT {
        assert_eq!(
            response.headers()["content-type"],
            "application/scim+json",
            "{method} {path}"
        );
    }
    let text = text(response).await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// What Okta sends to create a user.
fn okta_user(email: &str) -> Value {
    json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
        "userName": email,
        "name": {"givenName": "Ada", "familyName": "Lovelace"},
        "emails": [{"primary": true, "value": email, "type": "work"}],
        "displayName": "Ada Lovelace",
        "locale": "en-US",
        "externalId": "00u1abcd2EFGH3ijk4l5",
        "groups": [],
        "password": "ignored-by-manthan",
        "active": true
    })
}

/// What Microsoft Entra ID sends to create a user.
fn entra_user(email: &str) -> Value {
    json!({
        "schemas": [
            "urn:ietf:params:scim:schemas:core:2.0:User",
            "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User"
        ],
        "externalId": "0a21f0f2-8d2a-4f8e-bf98-7363c4aed4ef",
        "userName": email,
        "active": true,
        "emails": [{"primary": true, "type": "work", "value": email}],
        "meta": {"resourceType": "User"},
        "name": {"formatted": "Grace Hopper", "familyName": "Hopper", "givenName": "Grace"},
        "roles": []
    })
}

#[tokio::test]
async fn scim_is_off_by_default_and_needs_a_valid_token() {
    let o = setup().await;
    let (status, body) = scim(
        &o.app,
        "GET",
        "/scim/v2/Users",
        "mks_wrongwrongwrongwrong",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body["schemas"],
        json!(["urn:ietf:params:scim:api:messages:2.0:Error"])
    );
    assert_eq!(body["status"], "401");
    let (status, _) = scim(&o.app, "GET", "/scim/v2/Users", "", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = scim(
        &o.app,
        "GET",
        "/scim/v2/ServiceProviderConfig",
        &o.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    o.app.flags.set("orgs.scim.enabled", json!(false));
    let (status, _) = scim(&o.app, "GET", "/scim/v2/Users", &o.token, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Token management follows the flag too.
    let path = format!("/v1/orgs/{}/scim-tokens", o.id);
    let (status, code) = error(send(&o.app.state, get(&path, Some("owner"))).await).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::FORBIDDEN, "feature_disabled")
    );
}

#[tokio::test]
async fn okta_provisions_finds_and_deactivates_a_user() {
    let o = setup().await;
    let (status, made) = scim(
        &o.app,
        "POST",
        "/scim/v2/Users",
        &o.token,
        Some(okta_user("ada@example.test")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let id = made["id"].as_str().unwrap().to_owned();
    assert_eq!(made["userName"], "ada@example.test");
    assert_eq!(made["externalId"], "00u1abcd2EFGH3ijk4l5");
    assert_eq!(made["active"], true);
    // The account exists without a password, as a member of the org.
    let user = o
        .app
        .state
        .repos
        .users
        .get_by_email("ada@example.test")
        .await
        .unwrap();
    assert_eq!(user.display_name, "Ada Lovelace");
    // Okta checks for an existing user before creating one.
    let filter =
        "/scim/v2/Users?filter=userName%20eq%20%22ADA%40example.test%22&startIndex=1&count=100";
    let (status, list) = scim(&o.app, "GET", filter, &o.token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["totalResults"], 1);
    assert_eq!(list["Resources"][0]["id"], json!(id));
    let (_, none) = scim(
        &o.app,
        "GET",
        "/scim/v2/Users?filter=userName%20eq%20%22nobody%40example.test%22",
        &o.token,
        None,
    )
    .await;
    assert_eq!(
        (none["totalResults"].clone(), none["Resources"].clone()),
        (json!(0), json!([]))
    );
    // A second create is a conflict.
    let (status, err) = scim(
        &o.app,
        "POST",
        "/scim/v2/Users",
        &o.token,
        Some(okta_user("ada@example.test")),
    )
    .await;
    assert_eq!(
        (status, err["scimType"].clone()),
        (StatusCode::CONFLICT, json!("uniqueness"))
    );
    // Unsupported filters are refused in SCIM's terms.
    let (status, err) = scim(
        &o.app,
        "GET",
        "/scim/v2/Users?filter=emails%20co%20%22x%22",
        &o.token,
        None,
    )
    .await;
    assert_eq!(
        (status, err["scimType"].clone()),
        (StatusCode::BAD_REQUEST, json!("invalidFilter"))
    );
    // Okta deactivates with a PATCH replacing `active`.
    let deactivate = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
        "Operations": [{"op": "replace", "value": {"active": false}}]
    });
    let (status, out) = scim(
        &o.app,
        "PATCH",
        &format!("/scim/v2/Users/{id}"),
        &o.token,
        Some(deactivate),
    )
    .await;
    assert_eq!(
        (status, out["active"].clone()),
        (StatusCode::OK, json!(false))
    );
    let (status, _) = scim(
        &o.app,
        "GET",
        &format!("/scim/v2/Users/{id}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The account stays; only the membership went.
    assert!(
        o.app
            .state
            .repos
            .users
            .get_by_email("ada@example.test")
            .await
            .is_ok()
    );
    // Okta reactivates the same way.
    let reactivate = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
        "Operations": [{"op": "replace", "value": {"active": true}}]
    });
    let (status, _) = scim(
        &o.app,
        "PATCH",
        &format!("/scim/v2/Users/{id}"),
        &o.token,
        Some(reactivate),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = scim(
        &o.app,
        "GET",
        &format!("/scim/v2/Users/{id}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        o.app
            .audit
            .events()
            .iter()
            .any(|e| e.action == "org.scim.user.deactivate")
    );
}

#[tokio::test]
async fn entra_provisions_patches_and_deletes_a_user() {
    let o = setup().await;
    // An existing account is linked, not duplicated.
    account(&o.app, "grace", Role::Member).await;
    let (status, made) = scim(
        &o.app,
        "POST",
        "/scim/v2/Users",
        &o.token,
        Some(entra_user("grace@example.test")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let id = made["id"].as_str().unwrap().to_owned();
    let path = format!("/v1/orgs/{}/members", o.id);
    let members = json(send(&o.app.state, get(&path, Some("owner"))).await).await;
    let sources: Vec<&str> = members["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["source"].as_str().unwrap())
        .collect();
    assert!(sources.contains(&"scim"), "{members}");
    // Entra looks users up by externalId as well.
    let filter = "/scim/v2/Users?filter=externalId+eq+%220a21f0f2-8d2a-4f8e-bf98-7363c4aed4ef%22";
    let (_, list) = scim(&o.app, "GET", filter, &o.token, None).await;
    assert_eq!(list["totalResults"], 1);
    // Entra's PATCH: capitalised ops, a path, and "False" as a string.
    let patch = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
        "Operations": [
            {"op": "Replace", "path": "externalId", "value": "new-external-id"},
            {"op": "Add", "path": "displayName", "value": "Rear Admiral Hopper"}
        ]
    });
    let (status, out) = scim(
        &o.app,
        "PATCH",
        &format!("/scim/v2/Users/{id}"),
        &o.token,
        Some(patch),
    )
    .await;
    assert_eq!(
        (status, out["externalId"].clone()),
        (StatusCode::OK, json!("new-external-id"))
    );
    let disable = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
        "Operations": [{"op": "Replace", "path": "active", "value": "False"}]
    });
    let (status, _) = scim(
        &o.app,
        "PATCH",
        &format!("/scim/v2/Users/{id}"),
        &o.token,
        Some(disable),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = scim(
        &o.app,
        "GET",
        &format!("/scim/v2/Users/{id}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // DELETE of someone no longer a member is 404; of a member, 204.
    let (status, _) = scim(
        &o.app,
        "DELETE",
        &format!("/scim/v2/Users/{id}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, again) = scim(
        &o.app,
        "POST",
        "/scim/v2/Users",
        &o.token,
        Some(entra_user("hopper@example.test")),
    )
    .await;
    let again = again["id"].as_str().unwrap().to_owned();
    let (status, _) = scim(
        &o.app,
        "DELETE",
        &format!("/scim/v2/Users/{again}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn groups_become_teams_with_okta_and_entra_member_patches() {
    let o = setup().await;
    let (_, a) = scim(
        &o.app,
        "POST",
        "/scim/v2/Users",
        &o.token,
        Some(okta_user("a@example.test")),
    )
    .await;
    let (_, b) = scim(
        &o.app,
        "POST",
        "/scim/v2/Users",
        &o.token,
        Some(entra_user("b@example.test")),
    )
    .await;
    let (a, b) = (
        a["id"].as_str().unwrap().to_owned(),
        b["id"].as_str().unwrap().to_owned(),
    );
    // Okta pushes a group with members.
    let group = json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"],
        "displayName": "Platform Engineering",
        "members": [{"value": a, "display": "a@example.test"}]
    });
    let (status, made) = scim(&o.app, "POST", "/scim/v2/Groups", &o.token, Some(group)).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let gid = made["id"].as_str().unwrap().to_owned();
    assert_eq!(made["members"].as_array().unwrap().len(), 1);
    let teams = json(
        send(
            &o.app.state,
            get(&format!("/v1/orgs/{}/teams", o.id), Some("owner")),
        )
        .await,
    )
    .await;
    assert_eq!(teams["data"][0]["slug"], "platform-engineering");
    // Entra adds members with a path and a value list.
    let add = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
        "Operations": [{"op": "Add", "path": "members", "value": [{"value": b}]}]
    });
    let (status, _) = scim(
        &o.app,
        "PATCH",
        &format!("/scim/v2/Groups/{gid}"),
        &o.token,
        Some(add),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, g) = scim(
        &o.app,
        "GET",
        &format!("/scim/v2/Groups/{gid}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(g["members"].as_array().unwrap().len(), 2);
    // Okta removes one with a filter path, and renames.
    let remove = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
        "Operations": [
            {"op": "remove", "path": format!("members[value eq \"{a}\"]")},
            {"op": "replace", "value": {"id": gid, "displayName": "Platform"}}
        ]
    });
    let (status, _) = scim(
        &o.app,
        "PATCH",
        &format!("/scim/v2/Groups/{gid}"),
        &o.token,
        Some(remove),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, g) = scim(
        &o.app,
        "GET",
        &format!("/scim/v2/Groups/{gid}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(g["displayName"], "Platform");
    assert_eq!(
        g["members"],
        json!([{"value": b, "display": "b@example.test"}])
    );
    let (_, list) = scim(
        &o.app,
        "GET",
        "/scim/v2/Groups?filter=displayName%20eq%20%22Platform%22",
        &o.token,
        None,
    )
    .await;
    assert_eq!(list["totalResults"], 1);
    // A deprovisioned user leaves their teams too.
    let (status, _) = scim(
        &o.app,
        "DELETE",
        &format!("/scim/v2/Users/{b}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, g) = scim(
        &o.app,
        "GET",
        &format!("/scim/v2/Groups/{gid}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(g["members"], json!([]));
    let (status, _) = scim(
        &o.app,
        "DELETE",
        &format!("/scim/v2/Groups/{gid}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = scim(
        &o.app,
        "GET",
        &format!("/scim/v2/Groups/{gid}"),
        &o.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_token_sees_only_its_own_org() {
    let o = setup().await;
    // A second org in the same app.
    account(&o.app, "bob", Role::Member).await;
    let body = json!({"slug": "other", "name": "Other", "owner_email": "bob@example.test"});
    let created = json(
        send(
            &o.app.state,
            json_req("POST", "/admin/orgs", Some("root"), &body),
        )
        .await,
    )
    .await;
    let other_id = created["id"].as_str().unwrap().to_owned();
    let path = format!("/v1/orgs/{other_id}/scim-tokens");
    let made = json(
        send(
            &o.app.state,
            json_req("POST", &path, Some("bob"), &json!({"name": "idp"})),
        )
        .await,
    )
    .await;
    let other_token = made["token"].as_str().unwrap().to_owned();

    let (_, user) = scim(
        &o.app,
        "POST",
        "/scim/v2/Users",
        &o.token,
        Some(okta_user("ada@example.test")),
    )
    .await;
    let uid = user["id"].as_str().unwrap().to_owned();
    let (_, group) = scim(
        &o.app,
        "POST",
        "/scim/v2/Groups",
        &o.token,
        Some(
            json!({"schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"], "displayName": "G"}),
        ),
    )
    .await;
    let gid = group["id"].as_str().unwrap().to_owned();
    for (method, path) in [
        ("GET", format!("/scim/v2/Users/{uid}")),
        ("DELETE", format!("/scim/v2/Users/{uid}")),
        ("GET", format!("/scim/v2/Groups/{gid}")),
        ("DELETE", format!("/scim/v2/Groups/{gid}")),
    ] {
        let (status, _) = scim(&o.app, method, &path, &other_token, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    let (_, list) = scim(&o.app, "GET", "/scim/v2/Users", &other_token, None).await;
    // Only Bob, the owner of the other org.
    assert_eq!(list["totalResults"], 1);
    assert_eq!(list["Resources"][0]["userName"], "bob@example.test");
    // A revoked token stops at once.
    let tokens = json(send(&o.app.state, get(&path, Some("bob"))).await).await;
    let token_id = tokens["data"][0]["id"].as_str().unwrap().to_owned();
    let revoke = req("DELETE", &format!("{path}/{token_id}"))
        .header("authorization", "Bearer bob")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        send(&o.app.state, revoke).await.status(),
        StatusCode::NO_CONTENT
    );
    let (status, _) = scim(&o.app, "GET", "/scim/v2/Users", &other_token, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
