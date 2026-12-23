//! `/v1/flags` and `/admin/flags*` bodies (`docs/specs/flags.md`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::common::Role;
use crate::ids::{RuleId, UserId};

/// `GET /v1/flags`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SetOverrideRequest {
    /// New value.
    pub value: Value,
    /// Note.
    #[serde(default)]
    pub note: Option<String>,
}

/// Targeting rule condition (all present fields must match).
///
/// Unknown fields are refused: ignoring a mistyped condition would widen the rule.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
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

/// A rule id as it appears in a URL path: a DB rule (`rul_…`, editable) or a file rule
/// (`rul_file_<n>`, read-only). Handlers parse the path with this first, so PATCH/DELETE on a
/// file rule answer 409 `read_only_resource` instead of 404 or 400.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleRef {
    /// A rule stored in `flag_rules`.
    Db(RuleId),
    /// The `n`th `[[flag_rules]]` entry of `manthan.toml` (0-based).
    File(u32),
}

impl std::str::FromStr for RuleRef {
    type Err = crate::ids::IdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if let Some(n) = s.strip_prefix("rul_file_") {
            // Digits only, no sign, no leading zeros except "0".
            let canonical = !n.is_empty()
                && n.bytes().all(|b| b.is_ascii_digit())
                && (n == "0" || !n.starts_with('0'));
            return n
                .parse()
                .ok()
                .filter(|_| canonical)
                .map(Self::File)
                .ok_or(crate::ids::IdParseError::Malformed);
        }
        s.parse().map(Self::Db)
    }
}

impl std::fmt::Display for RuleRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(id) => id.fmt(f),
            Self::File(n) => write!(f, "rul_file_{n}"),
        }
    }
}

/// A targeting rule. `id` is `rul_…` or `rul_file_<n>` for file rules (parse with [`RuleRef`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LayerValue {
    /// Layer.
    pub source: FlagLayer,
    /// Value in that layer.
    pub value: Value,
}

#[cfg(test)]
mod tests {
    use super::{RuleMatch, RuleRef};

    #[test]
    fn a_mistyped_rule_condition_is_refused_not_ignored() {
        assert!(serde_json::from_str::<RuleMatch>(r#"{"percent":2500}"#).is_ok());
        let typo = r#"{"percent":2500,"role":["admin"]}"#;
        assert!(serde_json::from_str::<RuleMatch>(typo).is_err());
    }

    #[test]
    fn rule_ref_parses_file_and_db_ids() {
        assert_eq!("rul_file_0".parse::<RuleRef>(), Ok(RuleRef::File(0)));
        assert_eq!("rul_file_12".parse::<RuleRef>(), Ok(RuleRef::File(12)));
        for bad in [
            "rul_file_",
            "rul_file_01",
            "rul_file_-1",
            "rul_file_x",
            "rul_bad",
        ] {
            assert!(bad.parse::<RuleRef>().is_err(), "{bad}");
        }
        let db = "rul_01jfz3k8w6e9taq4r5s7v8x0yz".parse::<RuleRef>().unwrap();
        assert!(matches!(db, RuleRef::Db(_)));
        assert_eq!(db.to_string(), "rul_01jfz3k8w6e9taq4r5s7v8x0yz");
        assert_eq!(RuleRef::File(3).to_string(), "rul_file_3");
    }
}
