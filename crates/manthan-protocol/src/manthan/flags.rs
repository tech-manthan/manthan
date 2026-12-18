//! `/v1/flags` and `/admin/flags*` bodies (`docs/specs/flags.md`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::common::Role;
use crate::ids::UserId;

/// `GET /v1/flags`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientFlags {
    /// `flags`.
    pub object: String,
    /// Entity tag for `If-None-Match`.
    pub etag: String,
    /// Client-visible flags evaluated for the caller.
    pub flags: BTreeMap<String, Value>,
}

/// Evaluation layer that decided a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagLayer {
    /// Built-in default (or model definition for templated flags).
    Default,
    /// `manthan.toml` `[flags]`.
    File,
    /// `MANTHAN_FLAG_*`.
    Env,
    /// DB override.
    Override,
    /// Targeting rule.
    Rule,
}

/// Flag value type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagType {
    /// `true`/`false`.
    Bool,
    /// Integer.
    Int,
    /// One of `allowed`.
    Enum,
    /// Text.
    String,
    /// Duration string.
    Duration,
    /// List of strings.
    List,
    /// Any JSON.
    Json,
}

/// Scope a targeting rule may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagScope {
    /// Overrides only.
    Global,
    /// Match by role.
    Role,
    /// Match by plan.
    Plan,
    /// Match by user.
    User,
    /// Percentage rollout.
    Percent,
}

/// The current DB override of a flag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlagOverride {
    /// Value.
    pub value: Value,
    /// Note.
    pub note: String,
    /// Who set it.
    #[serde(default)]
    pub updated_by: Option<UserId>,
    /// Unix seconds.
    pub updated_at: i64,
}

/// One flag in the admin API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct FlagView {
    /// Dotted key.
    pub key: String,
    /// Type.
    #[serde(rename = "type")]
    pub flag_type: FlagType,
    /// Allowed values for enums.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed: Option<Vec<String>>,
    /// Default value.
    pub default: Value,
    /// Global effective value.
    pub value: Value,
    /// Layer that decided `value`.
    pub source: FlagLayer,
    /// DB override, if any.
    #[serde(default)]
    pub r#override: Option<FlagOverride>,
    /// Allowed rule scopes.
    pub scopes: Vec<FlagScope>,
    /// Returned by `/v1/flags`.
    pub client_visible: bool,
    /// Changes need a restart.
    pub restart_required: bool,
    /// An override is stored but not yet in effect.
    pub pending_restart: bool,
    /// Description.
    pub description: String,
    /// Rules (only on `GET /admin/flags/{key}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<FlagRule>>,
}

/// `PUT /admin/flags/{key}/override`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetOverrideRequest {
    /// New value.
    pub value: Value,
    /// Note.
    #[serde(default)]
    pub note: Option<String>,
}

/// Targeting rule condition (all present fields must match).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleMatch {
    /// User ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub users: Option<Vec<UserId>>,
    /// Roles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<Role>>,
    /// Plan names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plans: Option<Vec<String>>,
    /// Basis points 0–10000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u16>,
}

/// A targeting rule. `id` is `rul_…` or `rul_file_<n>` for file rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlagRule {
    /// Rule id.
    pub id: String,
    /// Flag key.
    pub flag: String,
    /// Lower first.
    pub priority: i32,
    /// Condition.
    #[serde(rename = "match")]
    pub condition: RuleMatch,
    /// Value when matched.
    pub value: Value,
    /// Enabled.
    pub enabled: bool,
    /// Description.
    pub description: String,
    /// `db` | `file`.
    pub source: String,
    /// Creator.
    #[serde(default)]
    pub created_by: Option<UserId>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
}

/// `POST /admin/flags/{key}/rules` and PATCH body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleRequest {
    /// Condition.
    #[serde(rename = "match", default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<RuleMatch>,
    /// Value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// Priority (default 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    /// Enabled (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `GET /admin/flags/{key}/explain`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlagExplanation {
    /// Flag key.
    pub key: String,
    /// Effective value for the context.
    pub value: Value,
    /// Deciding layer.
    pub source: FlagLayer,
    /// Deciding rule, if `source = rule`.
    #[serde(default)]
    pub rule_id: Option<String>,
    /// Every layer that has a value, lowest first.
    pub layers: Vec<LayerValue>,
}

/// One layer's value in an explanation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerValue {
    /// Layer.
    pub source: FlagLayer,
    /// Value in that layer.
    pub value: Value,
}
