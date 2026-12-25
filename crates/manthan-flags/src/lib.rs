//! Feature flags: registry, layered evaluation, targeting rules and `OpenFeature` provider
//! (ADR-0010, `docs/specs/flags.md`).
//!
//! [`FlagService`] is the evaluator: it implements [`Flags`] and [`FlagAdmin`] over the
//! [`catalogue`], `manthan.toml`, `MANTHAN_FLAG_*` and the database. Code reads flags through the
//! typed accessors of [`FlagsExt`]; [`OpenFeatureProvider`] offers the same values to OpenFeature.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use manthan_db::{RepoError, SkippedRow};
use manthan_protocol::ids::UserId;
use manthan_protocol::manthan::Role;
use manthan_protocol::manthan::admin::LoadMode;
use manthan_protocol::manthan::flags::{
    FlagExplanation, FlagLayer, FlagRule, FlagScope, FlagType, RuleMatch,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

mod accessors;
pub mod catalogue;
pub mod change_feed;
mod models;
mod openfeature;
mod service;
mod source;
#[cfg(feature = "test-util")]
pub mod testing;
pub mod theme;
mod value;

pub use catalogue::FlagsExt;
pub use change_feed::{FeedError, FlagChange, FlagChangeFeed, LocalFlagChangeFeed};
pub use models::{estimate_memory_mb, kv_tokens, models_from_config};
pub use openfeature::OpenFeatureProvider;
pub use service::{FlagService, FlagServiceOptions, FlagStartError};
pub use source::FlagProblem;

/// Dotted flag key, validated against the registry.
pub type FlagKey = str;

/// Who a flag is evaluated for. Anonymous requests use the default (empty) context.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EvalContext {
    /// Caller.
    pub user_id: Option<UserId>,
    /// Caller's role.
    pub role: Option<Role>,
    /// Caller's plan name.
    pub plan: Option<String>,
}

/// An evaluated value and where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Evaluation {
    /// Already validated against the flag type.
    pub value: Value,
    /// Deciding layer.
    pub source: FlagLayer,
    /// Deciding rule (`rul_…` or `rul_file_<n>`).
    pub rule_id: Option<String>,
}

/// Declaration of one flag (or one per-model template, with `<name>` in the key).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlagDef {
    /// Dotted key.
    pub key: &'static str,
    /// Value type.
    pub flag_type: FlagType,
    /// Default value as JSON text.
    pub default_json: &'static str,
    /// Allowed values of an enum flag.
    pub allowed: &'static [&'static str],
    /// Inclusive minimum: the number for ints, milliseconds for durations.
    pub min: Option<u64>,
    /// Inclusive maximum, as `min`.
    pub max: Option<u64>,
    /// Which rule conditions the flag accepts.
    pub scopes: &'static [FlagScope],
    /// Returned by `GET /v1/flags`.
    pub client_visible: bool,
    /// An override takes effect at the next start.
    pub restart_required: bool,
    /// Shown in the admin UI.
    pub description: &'static str,
}

/// Immutable content of one layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerSnapshot {
    /// Key → value.
    pub values: BTreeMap<String, Value>,
    /// Targeting rules; only the file and DB layers have them.
    pub rules: Vec<FlagRule>,
}

/// One layer of values: file, env, DB overrides + rules. Defaults come from the registry.
pub trait FlagSource: Send + Sync + 'static {
    /// Which layer this is.
    fn layer(&self) -> FlagLayer;
    /// Current immutable snapshot of this layer.
    fn snapshot(&self) -> Arc<LayerSnapshot>;
    /// Bumps whenever the snapshot changes (file watcher, DB write).
    fn subscribe(&self) -> watch::Receiver<u64>;
}

/// Lock-free evaluator over registry + sources. Hot path: microseconds.
pub trait Flags: Send + Sync + 'static {
    /// Evaluates one flag.
    fn evaluate(&self, key: &FlagKey, ctx: &EvalContext) -> Result<Evaluation, FlagError>;
    /// Evaluates one flag and shows every layer's value.
    fn explain(&self, key: &FlagKey, ctx: &EvalContext) -> Result<FlagExplanation, FlagError>;
    /// All client-visible flags for `GET /v1/flags`, plus the snapshot version for the `ETag`.
    fn client_flags(&self, ctx: &EvalContext) -> (BTreeMap<String, Value>, u64);
    /// Bumps after every effective change, once `evaluate` already sees the new value.
    fn subscribe(&self) -> watch::Receiver<u64>;
}

/// Default layer of the templated `models.<name>.*` flags, from the model's definition.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct ModelFlagDefaults {
    pub name: String,
    pub enabled: bool,
    pub allowed_plans: Vec<String>,
    pub load_mode: LoadMode,
    pub idle_unload: Duration,
    pub max_context: u32,
}

/// What the admin API and the CLI need around a flag write. The write itself goes through
/// `FlagRepo`; the caller validates first, writes, then calls [`FlagAdmin::refresh`].
#[async_trait]
pub trait FlagAdmin: Flags {
    /// Every registered key with its definition, templates expanded for the known models.
    fn definitions(&self) -> Vec<(String, FlagDef)>;
    /// Checks type, range, allowed values; returns the canonical value.
    fn validate_value(&self, key: &FlagKey, value: &Value) -> Result<Value, FlagError>;
    /// Checks the condition (non-empty, only allowed scopes, percent range) and the value.
    fn validate_rule(
        &self,
        key: &FlagKey,
        condition: &RuleMatch,
        value: &Value,
    ) -> Result<Value, FlagError>;
    /// File rules of one flag (`rul_file_<n>`), read-only in the API.
    fn file_rules(&self, key: &FlagKey) -> Vec<FlagRule>;
    /// An override is stored but waits for a restart.
    fn pending_restart(&self, key: &FlagKey) -> bool;
    /// Overrides and rules in the DB that could not be read, for `doctor` and the admin UI. The flag
    /// behaves as if such a row did not exist, or still follows it if it was readable before.
    fn skipped_rows(&self) -> Vec<SkippedRow>;
    /// Re-reads overrides and rules from the DB. On return, `evaluate` uses them.
    async fn refresh(&self) -> Result<(), RepoError>;
    /// Replaces the known models (startup, and after admin model changes).
    fn set_models(&self, models: Vec<ModelFlagDefaults>);
}

/// Why a flag could not be evaluated or set.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FlagError {
    /// → 404 `flag_not_found`.
    #[error("unknown flag {0}")]
    Unknown(String),
    /// → 400 `invalid_flag_value`.
    #[error("invalid value for {key}: {reason}")]
    InvalidValue {
        /// Flag key.
        key: String,
        /// What is wrong.
        reason: String,
    },
}

macro_rules! flag_enum {
    ($(#[$meta:meta])* $name:ident { $first:ident, $($variant:ident),* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        #[allow(missing_docs)]
        pub enum $name { $first, $($variant),* }
    };
}

flag_enum! {
    /// Values of `auth.signup.captcha`.
    CaptchaProvider { Off, Turnstile, Hcaptcha }
}
flag_enum! {
    /// Values of `auth.invites.who_can_invite`.
    WhoCanInvite { Admins, Members }
}
flag_enum! {
    /// Values of `auth.login.backoff_scope`.
    BackoffScope { AccountIp, Account }
}
flag_enum! {
    /// Values of `chat.voice.mode`.
    VoiceInput { Off, Server, Browser }
}
flag_enum! {
    /// Values of `web_search.provider`.
    WebSearchKind { Off, Searxng }
}

/// Finds a key's definition: a fixed flag, or the template of `models.<name>.<leaf>`. Does not
/// check that the model exists.
pub fn definition(key: &FlagKey) -> Option<&'static FlagDef> {
    if let Some(def) = catalogue::FIXED.iter().find(|d| d.key == key) {
        return Some(def);
    }
    let (_, leaf) = split_model_key(key)?;
    catalogue::MODEL_TEMPLATES
        .iter()
        .find(|d| d.key.rsplit('.').next() == Some(leaf))
}

/// Splits `models.<name>.<leaf>`; the name may contain dots.
pub fn split_model_key(key: &FlagKey) -> Option<(&str, &str)> {
    key.strip_prefix("models.")?
        .rsplit_once('.')
        .filter(|(name, _)| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_resolve_fixed_and_dotted_model_names() {
        assert_eq!(
            definition("auth.signup.mode").unwrap().default_json,
            "\"invite_only\""
        );
        assert_eq!(
            definition("models.qwen3.5-4b.load_mode").unwrap().flag_type,
            FlagType::Enum
        );
        assert!(definition("models.x.nope").is_none());
        assert!(definition("nope").is_none());
    }
}
