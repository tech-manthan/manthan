//! Abuse reports (`docs/specs/server-v1.md` § Abuse reports): `POST /v1/reports` for signed-in
//! people (flag `abuse.reports.enabled`, at most `abuse.reports.per_day` a day), and the admin
//! queue `GET /admin/reports` with `POST /admin/reports/{report_id}/resolve`, which can revoke
//! the reported share link or disable the person behind the report.
//!
//! Reports take a session, not an API key: a report is a person's act in the web chat or the
//! console, and keeping keys out means a leaked key cannot flood the queue.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use http::StatusCode;
use manthan_db::{
    AbuseReportRow, RepoError, ReportAction as DbAction, ReportDecision, ReportFilter,
    ReportReason as DbReason, ReportStatus as DbStatus, ReportSubject, ReportTarget as DbTarget,
};
use manthan_flags::FlagsExt as _;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{
    ConversationKind, IdKind, MessageKind, PublicId, ReportId, ReportKind, ShareKind, UserId,
    UserKind,
};
use manthan_protocol::manthan::UserStatus;
use manthan_protocol::manthan::admin::UpdateUserRequest;
use manthan_protocol::manthan::common::ListPage;
use manthan_protocol::manthan::reports::{
    CreateReport, Report, ReportAction, ReportReason, ReportStatus, ReportTarget, ResolveReport,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{Admin, entry};
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath, ApiQuery};
use crate::error::ApiError;
use crate::me::{Paging, acting};

/// Longest `details` of a report and `note` of a decision, in characters.
pub const MAX_TEXT: usize = 2000;

const DAY: Duration = Duration::from_hours(24);

fn target_to_db(t: ReportTarget) -> DbTarget {
    match t {
        ReportTarget::Conversation => DbTarget::Conversation,
        ReportTarget::Message => DbTarget::Message,
        ReportTarget::ShareLink => DbTarget::ShareLink,
        ReportTarget::User => DbTarget::User,
    }
}

fn target_from_db(t: DbTarget) -> ReportTarget {
    match t {
        DbTarget::Conversation => ReportTarget::Conversation,
        DbTarget::Message => ReportTarget::Message,
        DbTarget::ShareLink => ReportTarget::ShareLink,
        DbTarget::User => ReportTarget::User,
    }
}

fn reason_to_db(r: ReportReason) -> DbReason {
    match r {
        ReportReason::Spam => DbReason::Spam,
        ReportReason::Harassment => DbReason::Harassment,
        ReportReason::Illegal => DbReason::Illegal,
        ReportReason::Sexual => DbReason::Sexual,
        ReportReason::Other => DbReason::Other,
    }
}

fn reason_from_db(r: DbReason) -> ReportReason {
    match r {
        DbReason::Spam => ReportReason::Spam,
        DbReason::Harassment => ReportReason::Harassment,
        DbReason::Illegal => ReportReason::Illegal,
        DbReason::Sexual => ReportReason::Sexual,
        DbReason::Other => ReportReason::Other,
    }
}

fn status_to_db(s: ReportStatus) -> DbStatus {
    match s {
        ReportStatus::Open => DbStatus::Open,
        ReportStatus::Resolved => DbStatus::Resolved,
        ReportStatus::Dismissed => DbStatus::Dismissed,
    }
}

fn status_from_db(s: DbStatus) -> ReportStatus {
    match s {
        DbStatus::Open => ReportStatus::Open,
        DbStatus::Resolved => ReportStatus::Resolved,
        DbStatus::Dismissed => ReportStatus::Dismissed,
    }
}

fn action_to_db(a: ReportAction) -> DbAction {
    match a {
        ReportAction::None => DbAction::None,
        ReportAction::RevokeShare => DbAction::RevokeShare,
        ReportAction::DisableUser => DbAction::DisableUser,
    }
}

fn action_from_db(a: DbAction) -> ReportAction {
    match a {
        DbAction::None => ReportAction::None,
        DbAction::RevokeShare => ReportAction::RevokeShare,
        DbAction::DisableUser => ReportAction::DisableUser,
    }
}

/// The id inside a target's public id, which must have the prefix of its kind.
fn target_uuid(kind: ReportTarget, id: &str) -> Option<Uuid> {
    fn of<K: IdKind>(id: &str) -> Option<Uuid> {
        id.parse::<PublicId<K>>().ok().map(|p| p.uuid())
    }
    match kind {
        ReportTarget::Conversation => of::<ConversationKind>(id),
        ReportTarget::Message => of::<MessageKind>(id),
        ReportTarget::ShareLink => of::<ShareKind>(id),
        ReportTarget::User => of::<UserKind>(id),
    }
}

/// A report as its reporter sees it: no ids of people, no admin fields.
fn reporter_view(r: &AbuseReportRow) -> Report {
    Report {
        id: ReportId::from_uuid(r.id),
        object: "report".to_owned(),
        reporter_id: None,
        target_kind: target_from_db(r.target_kind),
        target_id: r.target_id.clone(),
        reason: reason_from_db(r.reason),
        details: r.details.clone(),
        status: status_from_db(r.status),
        action: action_from_db(r.action),
        note: None,
        created_at: r.created_at.as_secs(),
        decided_at: r
            .resolved_at
            .map(manthan_protocol::time::UnixMillis::as_secs),
        decided_by: None,
        target_user_id: None,
        excerpt: None,
    }
}

fn admin_view(r: &AbuseReportRow, subject: Option<&ReportSubject>) -> Report {
    Report {
        reporter_id: r.reporter_id.map(UserId::from_uuid),
        note: (!r.resolution_note.is_empty()).then(|| r.resolution_note.clone()),
        decided_by: r.resolved_by.map(UserId::from_uuid),
        target_user_id: subject.and_then(|s| s.owner_id).map(UserId::from_uuid),
        excerpt: subject.map(|s| s.excerpt.clone()),
        ..reporter_view(r)
    }
}

/// The target as stored now, or `None` when it is gone (deleted chat, erased account).
async fn subject_of(
    state: &AppState,
    r: &AbuseReportRow,
) -> Result<Option<ReportSubject>, ApiError> {
    let kind = target_from_db(r.target_kind);
    let Some(id) = target_uuid(kind, &r.target_id) else {
        return Ok(None);
    };
    match state.repos.reports.subject(r.target_kind, id).await {
        Ok(s) => Ok(Some(s)),
        Err(RepoError::NotFound) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn too_long(param: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidBody)
        .param(param)
        .message(format!("`{param}` may be at most {MAX_TEXT} characters."))
}

/// `POST /v1/reports`: 201 with the report.
///
/// # Errors
/// 403 `feature_disabled` (`abuse.reports.enabled`) and `api_key_not_allowed`; 400
/// `invalid_body` for a malformed id, too long details or a report of oneself; 404 for a target
/// that does not exist; 429 `too_many_attempts` (`param` = `abuse.reports.per_day`).
pub async fn create(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(body): ApiJson<CreateReport>,
) -> Result<(StatusCode, Json<Report>), ApiError> {
    caller.jwt()?;
    let who = caller.who();
    if !state.flags.abuse_reports_enabled(&who) {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("abuse.reports.enabled"));
    }
    let details = body
        .details
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_owned();
    if details.chars().count() > MAX_TEXT {
        return Err(too_long("details"));
    }
    let target_id = body.target_id.trim();
    let uuid = target_uuid(body.target_kind, target_id).ok_or_else(|| {
        ApiError::new(ErrorCode::InvalidBody)
            .param("target_id")
            .message("`target_id` is not an id of that kind.")
    })?;
    let me = caller.principal.user.id;
    if body.target_kind == ReportTarget::User && uuid == me {
        return Err(ApiError::new(ErrorCode::InvalidBody)
            .param("target_id")
            .message("You cannot report yourself."));
    }
    let kind = target_to_db(body.target_kind);
    match state.repos.reports.subject(kind, uuid).await {
        Ok(_) => {}
        Err(RepoError::NotFound) => {
            return Err(ApiError::new(ErrorCode::NotFound).param("target_id"));
        }
        Err(e) => return Err(e.into()),
    }
    let now = state.clock.now();
    let row = AbuseReportRow {
        id: Uuid::now_v7(),
        reporter_id: Some(me),
        target_kind: kind,
        target_id: target_id.to_owned(),
        reason: reason_to_db(body.reason),
        details,
        status: DbStatus::Open,
        action: DbAction::None,
        resolved_by: None,
        resolution_note: String::new(),
        created_at: now,
        resolved_at: None,
    };
    let max = u64::from(state.flags.abuse_reports_per_day(&who));
    let since = manthan_protocol::time::UnixMillis(
        now.0 - i64::try_from(DAY.as_millis()).unwrap_or(i64::MAX),
    );
    let row = match state.repos.reports.create(row, since, max).await {
        Ok(row) => row,
        Err(RepoError::Conflict("daily_limit")) => {
            return Err(ApiError::new(ErrorCode::TooManyAttempts)
                .param("abuse.reports.per_day")
                .message("You have sent as many reports as allowed today. Try again tomorrow.")
                .retry_after(Some(DAY)));
        }
        Err(e) => return Err(e.into()),
    };
    tracing::info!(report = %ReportId::from_uuid(row.id), kind = kind.as_str(), "abuse report filed");
    metrics::counter!("manthan_abuse_reports_total", "kind" => kind.as_str()).increment(1);
    Ok((StatusCode::CREATED, Json(reporter_view(&row))))
}

/// `?status=&kind=&limit=&after=`.
#[derive(Debug, Deserialize)]
pub struct ReportQuery {
    status: Option<ReportStatus>,
    kind: Option<ReportTarget>,
    limit: Option<u32>,
    after: Option<String>,
}

/// `GET /admin/reports`: newest first; every status unless `status` is given. Admins always see
/// the queue, so reports filed before `abuse.reports.enabled` was switched off stay reachable.
///
/// # Errors
/// 400 for bad paging.
pub async fn list(
    State(state): State<AppState>,
    _: Admin,
    ApiQuery(q): ApiQuery<ReportQuery>,
) -> Result<Json<ListPage<Report>>, ApiError> {
    let page = Paging {
        limit: q.limit,
        after: q.after.clone(),
    }
    .request::<ReportKind>()?;
    let filter = ReportFilter {
        status: q.status.map(status_to_db),
        kind: q.kind.map(target_to_db),
    };
    let rows = state.repos.reports.list(filter, page).await?;
    let mut data = Vec::with_capacity(rows.items.len());
    for row in &rows.items {
        let subject = subject_of(&state, row).await?;
        data.push(admin_view(row, subject.as_ref()));
    }
    let last = rows
        .items
        .last()
        .map(|r| ReportId::from_uuid(r.id).to_string());
    Ok(Json(ListPage::new(data, rows.has_more, last)))
}

/// `POST /admin/reports/{report_id}/resolve`: decides an open report, with its action, audited
/// `report.resolve`. `disable_user` disables the person behind the target through the accounts
/// service (its own `user.update` entry, sessions revoked) before the decision is stored;
/// `revoke_share` revokes the link in the same transaction as the decision.
///
/// # Errors
/// 400 `invalid_body` for `status = open`, an action that does not fit the target or the
/// status, or a too long note; 404; 409 `already_decided`; 422 `invalid_state_change` for
/// disabling yourself or the last admin.
pub async fn resolve(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
    ApiJson(body): ApiJson<ResolveReport>,
) -> Result<Json<Report>, ApiError> {
    let id = id
        .parse::<ReportId>()
        .map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    let bad = |param: &str, message: &str| {
        ApiError::new(ErrorCode::InvalidBody)
            .param(param)
            .message(message.to_owned())
    };
    let action = body.action.unwrap_or(ReportAction::None);
    match (body.status, action) {
        (ReportStatus::Open, _) => {
            return Err(bad("status", "`status` must be `resolved` or `dismissed`."));
        }
        (ReportStatus::Dismissed, a) if a != ReportAction::None => {
            return Err(bad("action", "A dismissed report takes no action."));
        }
        _ => {}
    }
    let note = body.note.as_deref().unwrap_or_default().trim().to_owned();
    if note.chars().count() > MAX_TEXT {
        return Err(too_long("note"));
    }
    let row = state.repos.reports.get(id.uuid()).await?;
    if row.status != DbStatus::Open {
        return Err(ApiError::new(ErrorCode::AlreadyDecided));
    }
    let subject = subject_of(&state, &row).await?;
    let kind = target_from_db(row.target_kind);
    let mut revoke_share = None;
    match action {
        ReportAction::None => {}
        ReportAction::RevokeShare => {
            if kind != ReportTarget::ShareLink {
                return Err(bad("action", "Only a reported share link can be revoked."));
            }
            revoke_share = target_uuid(kind, &row.target_id);
        }
        ReportAction::DisableUser => {
            let owner = subject.as_ref().and_then(|s| s.owner_id).ok_or_else(|| {
                bad(
                    "action",
                    "The person behind this report no longer has an account.",
                )
            })?;
            let disable = UpdateUserRequest {
                status: Some(UserStatus::Disabled),
                ..UpdateUserRequest::default()
            };
            state
                .accounts
                .update_user(
                    &acting(&caller),
                    UserId::from_uuid(owner),
                    disable,
                    &caller.meta,
                )
                .await?;
        }
    }
    let details = json!({
        "status": status_to_db(body.status).as_str(),
        "action": action_to_db(action).as_str(),
        "target_kind": row.target_kind.as_str(),
        "target_id": row.target_id,
        "target_user_id": subject.as_ref().and_then(|s| s.owner_id).map(|u| UserId::from_uuid(u).to_string()),
    });
    let decision = ReportDecision {
        status: status_to_db(body.status),
        action: action_to_db(action),
        by: caller.principal.user.id,
        note,
        now: state.clock.now(),
        revoke_share,
        audit: entry(
            &state,
            &caller,
            "report.resolve",
            "report",
            id.to_string(),
            details,
        ),
    };
    let decided = match state.repos.reports.decide(id.uuid(), decision).await {
        Ok(row) => row,
        Err(RepoError::Conflict("already_decided")) => {
            return Err(ApiError::new(ErrorCode::AlreadyDecided));
        }
        Err(e) => return Err(e.into()),
    };
    Ok(Json(admin_view(&decided, subject.as_ref())))
}
