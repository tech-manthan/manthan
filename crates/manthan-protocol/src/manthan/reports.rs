//! Abuse reports and the public status summary (`docs/specs/server-v1.md` § Abuse and status).

use serde::{Deserialize, Serialize};

use crate::ids::{ReportId, UserId};

wire_enum! {
    /// What is reported.
    pub enum ReportTarget {
        /// A conversation (`cnv_…`).
        Conversation,
        /// A message (`msg_…`).
        Message,
        /// A share link (`shr_…`).
        ShareLink,
        /// A person (`usr_…`).
        User,
    }
}

wire_enum! {
    /// Why.
    pub enum ReportReason {
        /// Spam.
        Spam,
        /// Harassment.
        Harassment,
        /// Illegal content.
        Illegal,
        /// Sexual content.
        Sexual,
        /// Something else; say what in `details`.
        Other,
    }
}

wire_enum! {
    /// Where a report is.
    pub enum ReportStatus {
        /// Waiting for an admin.
        Open,
        /// Acted on.
        Resolved,
        /// No action.
        Dismissed,
    }
}

wire_enum! {
    /// What the admin did on resolving.
    pub enum ReportAction {
        /// Nothing beyond closing it.
        None,
        /// Revoked the share link.
        RevokeShare,
        /// Disabled the account.
        DisableUser,
    }
}

/// `POST /v1/reports`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateReport {
    /// What.
    pub target_kind: ReportTarget,
    /// Its public id: `cnv_…`, `msg_…`, `shr_…` (the share link's id, never its token) or
    /// `usr_…`.
    pub target_id: String,
    /// Why.
    pub reason: ReportReason,
    /// At most 2000 characters.
    #[serde(default)]
    pub details: Option<String>,
}

/// A report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Report {
    /// `rpt_…`.
    pub id: ReportId,
    /// Always `report`.
    pub object: String,
    /// Who reported; admins only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reporter_id: Option<UserId>,
    /// What.
    pub target_kind: ReportTarget,
    /// Its id.
    pub target_id: String,
    /// Why.
    pub reason: ReportReason,
    /// Details.
    pub details: String,
    /// State.
    pub status: ReportStatus,
    /// What the admin did on deciding (`none` while open).
    #[serde(default = "no_action")]
    pub action: ReportAction,
    /// Admin's note.
    #[serde(default)]
    pub note: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    #[serde(default)]
    pub decided_at: Option<i64>,
    /// The admin who decided; admins only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<UserId>,
    /// The person behind the target (the account itself, the chat's owner, the link's maker);
    /// admins only, and only while the target exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_user_id: Option<UserId>,
    /// A short text of the target (at most 500 characters): a message's text, a chat's title, a
    /// person's display name. Admins only; null once the target is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

const fn no_action() -> ReportAction {
    ReportAction::None
}

/// `POST /admin/reports/{report_id}/resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ResolveReport {
    /// `resolved` or `dismissed`.
    pub status: ReportStatus,
    /// Done together with it.
    #[serde(default)]
    pub action: Option<ReportAction>,
    /// Note for the record.
    #[serde(default)]
    pub note: Option<String>,
}

wire_enum! {
    /// Overall or per-model state on the status page.
    pub enum ServiceState {
        /// Working.
        Operational,
        /// Slow or partly down.
        Degraded,
        /// Not answering.
        Down,
        /// Maintenance mode.
        Maintenance,
    }
}

/// A model on the status page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelStatus {
    /// Public model name.
    pub name: String,
    /// State.
    pub state: ServiceState,
}

/// `GET /public/status`: nothing internal (no hosts, no queue numbers, no errors).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PublicStatus {
    /// Always `status`.
    pub object: String,
    /// Overall.
    pub state: ServiceState,
    /// Models listed in the catalog.
    pub models: Vec<ModelStatus>,
    /// Unix seconds.
    pub updated_at: i64,
    /// A note from the operator (flag `ops.status_page.message`), or the maintenance message.
    /// Absent when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
