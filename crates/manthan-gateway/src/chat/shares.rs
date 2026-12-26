//! Share links: a read-only snapshot of a chat up to one message, for signed-in members of the
//! chat's organisation (`chat.share.org.enabled`) or for anyone with the link
//! (`chat.share.public.enabled`). The token is shown once; only its SHA-256 is stored. Attached
//! files and tool results are never shown on the shared page.

use axum::Json;
use axum::extract::State;
use base64::Engine as _;
use manthan_db::chat::Reader;
use manthan_db::{MessageRole, RepoError, ShareLinkRow, ShareVisibility as DbVisibility};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::ShareId;
use manthan_protocol::manthan::chat::{
    CreateShare, CreatedShare, Share, ShareVisibility, SharedConversation,
};
use manthan_protocol::manthan::common::ListPage;
use serde_json::Value;

use super::conversations::conversation_id;
use super::{access, chat_caller, require, views};
use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath};
use crate::error::ApiError;

fn flag_of(v: ShareVisibility) -> &'static str {
    match v {
        ShareVisibility::Org => "chat.share.org.enabled",
        ShareVisibility::Public => "chat.share.public.enabled",
    }
}

fn allowed(state: &AppState, who: &EvalContext, v: ShareVisibility) -> bool {
    match v {
        ShareVisibility::Org => state.flags.chat_share_org_enabled(who),
        ShareVisibility::Public => state.flags.chat_share_public_enabled(who),
    }
}

/// `GET /v1/conversations/{conversation_id}/shares`: the chat's links, revoked ones included.
///
/// # Errors
/// 404 unless the caller made the chat and is still a member of its org.
pub async fn list(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<ListPage<Share>>, ApiError> {
    chat_caller(&state, &caller)?;
    let conv = access::own_conversation(&state, &caller, conversation_id(&id)?).await?;
    let rows = state.repos.chat.shares(conv.user_id, conv.id).await?;
    let last = rows.last().map(|s| ShareId::from_uuid(s.id).to_string());
    Ok(Json(ListPage::new(
        rows.iter().map(views::share).collect(),
        false,
        last,
    )))
}

/// `POST /v1/conversations/{conversation_id}/shares`: a new link; the token is in this answer
/// only.
///
/// # Errors
/// 403 `feature_disabled` for a switched-off kind of link; 400 for an org link of a personal
/// chat; 404.
pub async fn create(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
    ApiJson(body): ApiJson<CreateShare>,
) -> Result<(http::StatusCode, Json<CreatedShare>), ApiError> {
    let who = chat_caller(&state, &caller)?;
    require(
        allowed(&state, &who, body.visibility),
        flag_of(body.visibility),
    )?;
    let conv = access::own_conversation(&state, &caller, conversation_id(&id)?).await?;
    let org_id = match body.visibility {
        ShareVisibility::Public => None,
        ShareVisibility::Org => Some(conv.org_id.ok_or_else(|| {
            ApiError::new(ErrorCode::InvalidBody)
                .param("visibility")
                .message("Only a chat made in an organisation can be shared with it.")
        })?),
    };
    let messages = state
        .repos
        .chat
        .messages(Reader::Owner(conv.user_id), conv.id)
        .await?;
    let upto = match body.upto_message_id {
        Some(m) => m.uuid(),
        None => conv.current_leaf_id.ok_or_else(|| {
            ApiError::new(ErrorCode::InvalidBody)
                .param("upto_message_id")
                .message("An empty chat cannot be shared.")
        })?,
    };
    if !messages.iter().any(|m| m.id == upto) {
        return Err(ApiError::new(ErrorCode::NotFound).param("upto_message_id"));
    }
    let bytes: [u8; 32] = rand::random();
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let row = ShareLinkRow {
        id: uuid::Uuid::now_v7(),
        conversation_id: conv.id,
        created_by: conv.user_id,
        visibility: match body.visibility {
            ShareVisibility::Org => DbVisibility::Org,
            ShareVisibility::Public => DbVisibility::Public,
        },
        org_id,
        token_hash: crate::orgs::token_hash(&token),
        upto_message_id: upto,
        show_name: body.show_name.unwrap_or(false),
        created_at: state.clock.now(),
        expires_at: None,
        revoked_at: None,
    };
    let row = state.repos.chat.create_share(row).await?;
    // The token rides in the fragment, so it never reaches a server log or a Referer.
    let path = format!("{}/shared#{token}", state.config.ui.chat_base_path);
    Ok((
        http::StatusCode::CREATED,
        Json(CreatedShare {
            token,
            path,
            share: views::share(&row),
        }),
    ))
}

/// Body of a revoked link.
#[derive(Debug, serde::Serialize)]
#[allow(clippy::struct_field_names)] // The names are those of the API body.
pub struct Revoked {
    id: String,
    object: &'static str,
    revoked: bool,
}

/// `DELETE /v1/shares/{share_id}`: the link stops working at once.
///
/// # Errors
/// 404 for a link the caller did not make.
pub async fn revoke(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Revoked>, ApiError> {
    chat_caller(&state, &caller)?;
    let id: ShareId = id.parse().map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    state
        .repos
        .chat
        .revoke_share(caller.user_id().uuid(), id.uuid(), state.clock.now())
        .await?;
    Ok(Json(Revoked {
        id: id.to_string(),
        object: "share.revoked",
        revoked: true,
    }))
}

/// Only what the shared page shows: text of the person's and the model's turns.
fn public_content(content: &Value) -> Value {
    let parts = content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
        .cloned()
        .collect();
    Value::Array(parts)
}

/// `GET /public/shares/{token}`: the snapshot. An org link needs a signed-in member of the org
/// (checked live); a public link needs nobody. Links of a kind that was switched off, revoked
/// links and links of deleted chats are 404.
///
/// # Errors
/// 404 as above.
pub async fn open(
    State(state): State<AppState>,
    caller: Result<Caller, ApiError>,
    ApiPath(token): ApiPath<String>,
) -> Result<Json<SharedConversation>, ApiError> {
    let anyone = EvalContext::default();
    require(
        state.flags.features_web_chat_ui(&anyone),
        "features.web_chat_ui",
    )?;
    let token = token.trim();
    if token.is_empty() || token.len() > 128 {
        return Err(ApiError::new(ErrorCode::NotFound));
    }
    let (link, conv, messages) = match state
        .repos
        .chat
        .shared(&crate::orgs::token_hash(token), state.clock.now())
        .await
    {
        Ok(found) => found,
        Err(RepoError::NotFound) => return Err(ApiError::new(ErrorCode::NotFound)),
        Err(e) => return Err(e.into()),
    };
    let visibility = views::visibility(link.visibility);
    match visibility {
        ShareVisibility::Public => {
            if !state.flags.chat_share_public_enabled(&anyone) {
                return Err(ApiError::new(ErrorCode::NotFound));
            }
        }
        ShareVisibility::Org => {
            let caller = caller.map_err(|_| ApiError::new(ErrorCode::NotFound))?;
            if !state.flags.chat_share_org_enabled(&caller.who()) {
                return Err(ApiError::new(ErrorCode::NotFound));
            }
            let org = link
                .org_id
                .ok_or_else(|| ApiError::new(ErrorCode::NotFound))?;
            access::role_in(&state, org, caller.user_id().uuid())
                .await?
                .ok_or_else(|| ApiError::new(ErrorCode::NotFound))?;
        }
    }
    let shared_by = if link.show_name {
        match state.repos.users.get(link.created_by).await {
            Ok(u) => u.display_name,
            Err(_) => String::new(),
        }
    } else {
        String::new()
    };
    let shown: Vec<_> = messages
        .iter()
        .filter(|m| matches!(m.role, MessageRole::User | MessageRole::Assistant))
        .map(|m| {
            let mut view = views::message(m);
            view.content = public_content(&m.content)
                .as_array()
                .cloned()
                .unwrap_or_default();
            view.usage = None;
            view
        })
        .collect();
    let model = messages
        .iter()
        .rev()
        .find(|m| m.role == MessageRole::Assistant)
        .and_then(|m| m.model.clone());
    Ok(Json(SharedConversation {
        object: "shared_conversation".to_owned(),
        share_id: Some(ShareId::from_uuid(link.id)),
        title: conv.title,
        shared_by,
        model,
        visibility,
        messages: shown,
        shared_at: link.created_at.as_secs(),
    }))
}
