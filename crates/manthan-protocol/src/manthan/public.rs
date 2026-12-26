//! `GET /public/info`: what the public front page shows (`docs/specs/api.md` § Public info).
//! Everything here is public on purpose; nothing secret, per-user or internal belongs in it.

use serde::{Deserialize, Serialize};

use super::SignupMode;

/// `GET /public/info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[allow(clippy::struct_excessive_bools)]
pub struct PublicInfo {
    /// Always `public_info`.
    pub object: String,
    /// Flag `ui.brand.description`: one line of plain text, may be empty.
    pub description: String,
    /// Flag `auth.signup.mode`.
    pub signup_mode: SignupMode,
    /// Whether `POST /auth/waitlist` is open (the same value as `GET /auth/config`).
    pub waitlist_enabled: bool,
    /// `{public_url}/v1`: what OpenAI clients use as their base URL.
    pub base_url: String,
    /// Flag `features.docs`: the documentation site at `/docs` is served.
    pub docs_enabled: bool,
    /// Flag `ui.front_page.show_powered_by`: show the "Runs on Manthan" line.
    pub show_powered_by: bool,
    /// The models a new account gets, by name. Absent while `ui.front_page.show_models` is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<PublicModel>>,
}

/// One entry of [`PublicInfo::models`]: a model, never an alias.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PublicModel {
    /// Model name, as `model` in requests.
    pub id: String,
    /// `chat`, `completions`, `embeddings`, `tools`, `vision`, `json_schema`, `reasoning`.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// `ready` | `loading` | `unloaded` | `error`. `unloaded` models start on the first request.
    pub state: String,
}
