//! MCP connectors of the web chat, for admins (`docs/specs/server-v1.md` § Web chat tools):
//! `/admin/connectors` to add, list, change, test and remove the remote MCP servers the chat
//! may call. Only Streamable HTTP servers: the server never starts a program for a connector.
//!
//! Tokens and OAuth client secrets are sealed with `secrets.sealing_key` (like the secrets of
//! sign-in providers) and never returned or logged. Every connector URL is checked by the same
//! address guard as the fetch page tool when it is used.

use axum::Json;
use axum::extract::State;
use http::StatusCode;
use manthan_db::{ConnectorAuth, ConnectorRow, RepoError};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::ConnectorId;
use manthan_protocol::manthan::common::ListPage;
use manthan_protocol::manthan::connectors::{
    Connector, ConnectorAuthKind, ConnectorOauth, ConnectorTest, CreateConnector, UpdateConnector,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::admin::{Admin, entry};
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath};
use crate::chat::mcp::{self, ConnectorSettings};
use crate::error::ApiError;

fn bad(param: &str, message: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidBody)
        .param(param)
        .message(message.to_owned())
}

fn auth_to_db(a: ConnectorAuthKind) -> ConnectorAuth {
    match a {
        ConnectorAuthKind::None => ConnectorAuth::None,
        ConnectorAuthKind::Bearer => ConnectorAuth::Bearer,
        ConnectorAuthKind::OauthClientCredentials => ConnectorAuth::OauthClientCredentials,
    }
}

fn auth_from_db(a: ConnectorAuth) -> ConnectorAuthKind {
    match a {
        ConnectorAuth::None => ConnectorAuthKind::None,
        ConnectorAuth::Bearer => ConnectorAuthKind::Bearer,
        ConnectorAuth::OauthClientCredentials => ConnectorAuthKind::OauthClientCredentials,
    }
}

/// The admin's view of a row: no secret.
#[must_use]
pub fn view(row: &ConnectorRow) -> Connector {
    let settings = ConnectorSettings::of(row);
    Connector {
        id: ConnectorId::from_uuid(row.id),
        object: "connector".to_owned(),
        name: row.name.clone(),
        title: row.title.clone(),
        url: row.url.clone(),
        enabled: row.enabled,
        auth: auth_from_db(row.auth_kind),
        has_secret: row.secret_sealed.is_some(),
        oauth: settings.oauth.clone(),
        allowed_plans: settings.allowed_plans.clone(),
        allowed_roles: settings.allowed_roles.clone(),
        read_only_tools: settings.read_only_tools.clone(),
        log_arguments: settings.log_arguments,
        tools: mcp::tools_of(row),
        tools_checked_at: row
            .tools_checked_at
            .map(manthan_protocol::time::UnixMillis::as_secs),
        created_at: row.created_at.as_secs(),
        updated_at: row.updated_at.as_secs(),
    }
}

fn check_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    let ok = (1..=32).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !name.contains(mcp::SEPARATOR);
    if ok {
        Ok(name.to_owned())
    } else {
        Err(bad(
            "name",
            "`name` must be 1–32 of a-z, 0-9, `_` and `-`, start with a letter or digit, and not \
             hold `__`.",
        ))
    }
}

fn check_title(title: &str) -> Result<String, ApiError> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 80 || title.chars().any(char::is_control) {
        return Err(bad("title", "`title` must be 1–80 characters."));
    }
    Ok(title.to_owned())
}

fn check_url(url: &str, param: &str) -> Result<String, ApiError> {
    let url = url.trim();
    let parsed: url::Url = url
        .parse()
        .map_err(|_| bad(param, "The URL is not valid."))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
        || url.len() > 2000
    {
        return Err(bad(
            param,
            "The URL must be http or https, with a host and without credentials.",
        ));
    }
    Ok(parsed.to_string())
}

fn check_secret(secret: &str) -> Result<String, ApiError> {
    let secret = secret.trim();
    if secret.is_empty() || secret.len() > 4096 || !secret.chars().all(|c| c.is_ascii_graphic()) {
        return Err(bad(
            "secret",
            "`secret` must be 1–4096 printable characters without spaces.",
        ));
    }
    Ok(secret.to_owned())
}

fn check_lists(s: &ConnectorSettings) -> Result<(), ApiError> {
    let slug = |p: &String| {
        (1..=64).contains(&p.len())
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };
    if s.allowed_plans.len() > 50 || !s.allowed_plans.iter().all(slug) {
        return Err(bad("allowed_plans", "At most 50 plan names."));
    }
    if s.read_only_tools.len() > 200
        || s.read_only_tools
            .iter()
            .any(|t| t.is_empty() || t.len() > 128)
    {
        return Err(bad("read_only_tools", "At most 200 tool names."));
    }
    if let Some(o) = &s.oauth {
        check_url(&o.token_url, "oauth.token_url")?;
        if o.client_id.trim().is_empty() || o.client_id.len() > 512 {
            return Err(bad("oauth.client_id", "`oauth.client_id` is required."));
        }
        if o.scope.len() > 1000 {
            return Err(bad("oauth.scope", "`oauth.scope` is too long."));
        }
    }
    Ok(())
}

fn seal(state: &AppState, id: Uuid, secret: &str) -> Result<String, ApiError> {
    state
        .chat
        .sealer()
        .seal(secret.as_bytes(), &mcp::seal_context(id))
        .map_err(|_| {
            ApiError::new(ErrorCode::FeatureDisabled)
                .param("secrets.sealing_key")
                .message("Storing a connector secret needs a secret sealing key in the server configuration.")
        })
}

/// Rules that join several fields: what each sign-in kind needs.
fn check_auth(row: &ConnectorRow, settings: &ConnectorSettings) -> Result<(), ApiError> {
    match row.auth_kind {
        ConnectorAuth::Bearer if row.secret_sealed.is_none() => Err(bad(
            "secret",
            "A bearer connector needs its token in `secret`.",
        )),
        ConnectorAuth::None | ConnectorAuth::Bearer => Ok(()),
        ConnectorAuth::OauthClientCredentials => {
            if settings.oauth.is_none() {
                return Err(bad("oauth", "OAuth client credentials need `oauth`."));
            }
            if row.secret_sealed.is_none() {
                return Err(bad(
                    "secret",
                    "OAuth client credentials need the client secret in `secret`.",
                ));
            }
            Ok(())
        }
    }
}

fn settings_json(s: &ConnectorSettings) -> Result<Value, ApiError> {
    serde_json::to_value(s).map_err(ApiError::internal)
}

fn audit_details(row: &ConnectorRow, secret_changed: bool) -> Value {
    let host = row
        .url
        .parse::<url::Url>()
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned));
    json!({
        "name": row.name,
        "host": host,
        "enabled": row.enabled,
        "auth": row.auth_kind.as_str(),
        "secret_changed": secret_changed,
    })
}

fn connector_id(id: &str) -> Result<Uuid, ApiError> {
    id.parse::<ConnectorId>()
        .map(|i| i.uuid())
        .map_err(|_| ApiError::new(ErrorCode::NotFound))
}

fn name_taken(e: RepoError) -> ApiError {
    match e {
        RepoError::Conflict("connector_name") => ApiError::new(ErrorCode::AlreadyExists)
            .param("name")
            .message("Another connector has that name."),
        other => other.into(),
    }
}

/// `GET /admin/connectors`: every connector, by name.
///
/// # Errors
/// The database.
pub async fn list(
    State(state): State<AppState>,
    _: Admin,
) -> Result<Json<ListPage<Connector>>, ApiError> {
    let rows = state.repos.connectors.list().await?;
    Ok(Json(ListPage::new(
        rows.iter().map(view).collect(),
        false,
        rows.last()
            .map(|r| ConnectorId::from_uuid(r.id).to_string()),
    )))
}

/// `GET /admin/connectors/{connector_id}`.
///
/// # Errors
/// 404.
pub async fn get(
    State(state): State<AppState>,
    _: Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Connector>, ApiError> {
    let row = state.repos.connectors.get(connector_id(&id)?).await?;
    Ok(Json(view(&row)))
}

/// `POST /admin/connectors`: 201 with the connector, audited `connector.create`.
///
/// # Errors
/// 400 `invalid_body`; 403 `feature_disabled` (`secrets.sealing_key`) for a secret without a
/// sealing key; 409 `already_exists` for a taken name.
pub async fn create(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiJson(body): ApiJson<CreateConnector>,
) -> Result<(StatusCode, Json<Connector>), ApiError> {
    let name = check_name(&body.name)?;
    let title = check_title(body.title.as_deref().unwrap_or(&name))?;
    let url = check_url(&body.url, "url")?;
    let settings = ConnectorSettings {
        oauth: body.oauth.clone(),
        allowed_plans: body.allowed_plans.clone(),
        allowed_roles: body.allowed_roles.clone(),
        read_only_tools: body.read_only_tools.clone(),
        log_arguments: body.log_arguments,
    };
    check_lists(&settings)?;
    let id = Uuid::now_v7();
    let auth = auth_to_db(body.auth.unwrap_or(ConnectorAuthKind::None));
    let secret_sealed = match (&body.secret, auth) {
        (_, ConnectorAuth::None) | (None, _) => None,
        (Some(secret), _) => Some(seal(&state, id, &check_secret(secret)?)?),
    };
    let now = state.clock.now();
    let row = ConnectorRow {
        id,
        name,
        title,
        url,
        enabled: body.enabled,
        auth_kind: auth,
        secret_sealed,
        settings: settings_json(&settings)?,
        tools: json!([]),
        tools_checked_at: None,
        created_by: Some(caller.principal.user.id),
        created_at: now,
        updated_at: now,
    };
    check_auth(&row, &settings)?;
    let audit = entry(
        &state,
        &caller,
        "connector.create",
        "connector",
        ConnectorId::from_uuid(id).to_string(),
        audit_details(&row, row.secret_sealed.is_some()),
    );
    let row = state
        .repos
        .connectors
        .create(row, audit)
        .await
        .map_err(name_taken)?;
    Ok((StatusCode::CREATED, Json(view(&row))))
}

/// `PATCH /admin/connectors/{connector_id}`: changes the given fields, audited
/// `connector.update`. A new URL forgets the listed tools (test again). `auth = none` removes
/// the stored secret.
///
/// # Errors
/// As for create; 404.
pub async fn update(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
    ApiJson(body): ApiJson<UpdateConnector>,
) -> Result<Json<Connector>, ApiError> {
    let id = connector_id(&id)?;
    let mut row = state.repos.connectors.get(id).await?;
    let mut settings = ConnectorSettings::of(&row);
    if let Some(name) = &body.name {
        row.name = check_name(name)?;
    }
    if let Some(title) = &body.title {
        row.title = check_title(title)?;
    }
    if let Some(url) = &body.url {
        let url = check_url(url, "url")?;
        if url != row.url {
            row.url = url;
            row.tools = json!([]);
            row.tools_checked_at = None;
        }
    }
    if let Some(enabled) = body.enabled {
        row.enabled = enabled;
    }
    if let Some(oauth) = &body.oauth {
        settings.oauth = Some(ConnectorOauth {
            token_url: oauth.token_url.clone(),
            client_id: oauth.client_id.clone(),
            scope: oauth.scope.clone(),
        });
    }
    if let Some(p) = &body.allowed_plans {
        settings.allowed_plans.clone_from(p);
    }
    if let Some(r) = &body.allowed_roles {
        settings.allowed_roles.clone_from(r);
    }
    if let Some(t) = &body.read_only_tools {
        settings.read_only_tools.clone_from(t);
    }
    if let Some(l) = body.log_arguments {
        settings.log_arguments = l;
    }
    check_lists(&settings)?;
    let mut secret_changed = false;
    if let Some(auth) = body.auth {
        let auth = auth_to_db(auth);
        if auth != row.auth_kind {
            row.auth_kind = auth;
            if body.secret.is_none() {
                secret_changed = row.secret_sealed.is_some();
                row.secret_sealed = None;
            }
        }
    }
    if row.auth_kind == ConnectorAuth::None {
        secret_changed |= row.secret_sealed.is_some();
        row.secret_sealed = None;
    } else if let Some(secret) = &body.secret {
        row.secret_sealed = Some(seal(&state, id, &check_secret(secret)?)?);
        secret_changed = true;
    }
    row.settings = settings_json(&settings)?;
    check_auth(&row, &settings)?;
    row.updated_at = state.clock.now();
    let audit = entry(
        &state,
        &caller,
        "connector.update",
        "connector",
        ConnectorId::from_uuid(id).to_string(),
        audit_details(&row, secret_changed),
    );
    let row = state
        .repos
        .connectors
        .update(row, audit)
        .await
        .map_err(name_taken)?;
    Ok(Json(view(&row)))
}

/// `DELETE /admin/connectors/{connector_id}`: 204, audited `connector.delete`. Chats that are
/// writing an answer can no longer call it.
///
/// # Errors
/// 404.
pub async fn remove(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let id = connector_id(&id)?;
    let row = state.repos.connectors.get(id).await?;
    let audit = entry(
        &state,
        &caller,
        "connector.delete",
        "connector",
        ConnectorId::from_uuid(id).to_string(),
        audit_details(&row, false),
    );
    state.repos.connectors.delete(id, audit).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /admin/connectors/{connector_id}/test`: connects (`initialize`), lists the tools and
/// stores them on the connector, audited `connector.test`. An unreachable or refusing server
/// is `ok: false` with the reason, not an HTTP error.
///
/// # Errors
/// 404.
pub async fn test(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<ConnectorTest>, ApiError> {
    let id = connector_id(&id)?;
    let row = state.repos.connectors.get(id).await?;
    let outcome = match state.chat.mcp_endpoint(&row).await {
        Ok(endpoint) => mcp::list_tools(&endpoint, &state.chat.mcp_limits()).await,
        Err(message) => Err(message),
    };
    let (row, ok, error, server_name) = match outcome {
        Ok((tools, server_name)) => {
            let tools = serde_json::to_value(&tools).map_err(ApiError::internal)?;
            let row = state
                .repos
                .connectors
                .set_tools(id, tools, state.clock.now())
                .await?;
            (row, true, None, server_name)
        }
        Err(message) => (row, false, Some(message), None),
    };
    let details = json!({
        "name": row.name,
        "ok": ok,
        "tools": mcp::tools_of(&row).len(),
    });
    audit_test(&state, &caller, id, details).await;
    Ok(Json(ConnectorTest {
        object: "connector.test".to_owned(),
        ok,
        error,
        server_name,
        connector: view(&row),
    }))
}

async fn audit_test(state: &AppState, caller: &Caller, id: Uuid, details: Value) {
    let _ = crate::admin::audit(
        state,
        caller,
        "connector.test",
        "connector",
        ConnectorId::from_uuid(id).to_string(),
        details,
    )
    .await;
}
