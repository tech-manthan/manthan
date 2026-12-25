//! Enums and envelopes shared across the Manthan API.

use serde::{Deserialize, Serialize};

/// Paginated list envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ListPage<T> {
    /// `list`.
    pub object: String,
    /// Items, newest first.
    pub data: Vec<T>,
    /// More items after `last_id`.
    #[serde(default)]
    pub has_more: bool,
    /// Pass as `after` to get the next page.
    #[serde(default)]
    pub last_id: Option<String>,
}

impl<T> ListPage<T> {
    /// Builds a page.
    #[must_use]
    pub fn new(data: Vec<T>, has_more: bool, last_id: Option<String>) -> Self {
        Self {
            object: "list".to_owned(),
            data,
            has_more,
            last_id,
        }
    }
}

macro_rules! closed_enum {
    ($(#[$meta:meta])* pub enum $name:ident { $( $(#[$vmeta:meta])* $variant:ident, )+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $( $(#[$vmeta])* $variant, )+ }
    };
}

closed_enum! {
    /// User role.
    pub enum Role {
        /// Operator.
        Admin,
        /// Normal user.
        Member,
    }
}

closed_enum! {
    /// User status.
    pub enum UserStatus {
        /// Can log in.
        Active,
        /// Blocked by an admin.
        Disabled,
    }
}

closed_enum! {
    /// How the user account was created.
    pub enum SignupSource {
        /// Open sign-up.
        Open,
        /// Invite redemption.
        Invite,
        /// Approved waitlist entry.
        Waitlist,
        /// Created by an admin via the API.
        Admin,
        /// Created by `manthan-server admin create-user`.
        Cli,
    }
}

closed_enum! {
    /// Queue priority class.
    pub enum Priority {
        /// Chat users.
        Interactive,
        /// Agents.
        Agent,
        /// Bulk jobs.
        Batch,
    }
}

closed_enum! {
    /// Value of flag `auth.signup.mode`.
    pub enum SignupMode {
        /// Anyone may sign up.
        Open,
        /// Sign-up goes to the waitlist.
        Approval,
        /// Only with an invite.
        InviteOnly,
        /// No sign-up at all.
        Closed,
    }
}

closed_enum! {
    /// Value of flag `ui.theme.mode`: the web UI's colour scheme.
    pub enum ThemeMode {
        /// Always light.
        Light,
        /// Always dark.
        Dark,
        /// Follow each device's own setting.
        System,
    }
}

closed_enum! {
    /// Value of flag `ui.theme.font`: the web UI's fonts (bundled sets only).
    pub enum ThemeFont {
        /// IBM Plex Sans and Plex Mono, served by the server itself.
        Plex,
        /// The device's own fonts.
        System,
    }
}

/// API key scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum ApiKeyScope {
    /// Model routes (`/v1/chat/completions`, ...).
    #[serde(rename = "inference")]
    Inference,
    /// `GET /v1/flags`.
    #[serde(rename = "flags:read")]
    FlagsRead,
    /// `GET /v1/me`.
    #[serde(rename = "me:read")]
    MeRead,
}

/// Token usage totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TokenTotals {
    /// Prompt tokens.
    pub prompt_tokens: u64,
    /// Completion tokens.
    pub completion_tokens: u64,
    /// Sum.
    pub total_tokens: u64,
}

/// `GET /healthz` and successful `GET /readyz` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HealthStatus {
    /// `ok` or `ready`.
    pub status: String,
}
