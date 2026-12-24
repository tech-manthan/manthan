//! Client-visible server flags (ARCHITECTURE-PLAN §12.3): fetched from `GET /v1/flags` at
//! login and again when the cache is older than `server.flags_refresh_secs`, cached in
//! `<home>/flags.json`, and turned into org policy ([`OrgPolicy`]) and config overrides.
//!
//! The `agent.*` flags do not exist on the server yet (request 92); when a flag is absent the
//! local settings apply.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use manthan_agent_core::AgentConfig;
use manthan_agent_protocol::PermissionMode;
use manthan_permissions::OrgPolicy;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::CliError;
use crate::credentials;
use crate::files::{now_ms, read_json, write_json};
use crate::server::ServerClient;

/// `agent.default_permission_mode`.
pub const DEFAULT_MODE_FLAG: &str = "agent.default_permission_mode";
/// `agent.bypass_mode_allowed`.
pub const BYPASS_FLAG: &str = "agent.bypass_mode_allowed";
/// `agent.compaction.threshold` (percent).
pub const COMPACTION_FLAG: &str = "agent.compaction.threshold";

/// `<home>/flags.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlagsCache {
    /// Server the flags came from.
    #[serde(default)]
    pub server: String,
    /// When they were fetched (Unix milliseconds).
    #[serde(default)]
    pub fetched_at: i64,
    /// Etag for `If-None-Match`.
    #[serde(default)]
    pub etag: Option<String>,
    /// The flags.
    #[serde(default)]
    pub flags: BTreeMap<String, serde_json::Value>,
}

impl FlagsCache {
    /// The cache file under `home`.
    pub fn path(home: &Path) -> PathBuf {
        home.join("flags.json")
    }

    /// The cached flags of `server` (empty when cached for another server or missing).
    pub fn load(home: &Path, server: Option<&Url>) -> Self {
        let cache: Self = read_json(&Self::path(home)).unwrap_or_default();
        match server {
            Some(url) if cache.server == credentials::server_key(url) => cache,
            _ => Self::default(),
        }
    }

    /// `true` when older than `refresh_secs`.
    pub fn stale(&self, refresh_secs: u64) -> bool {
        let age = now_ms().saturating_sub(self.fetched_at);
        age < 0 || u64::try_from(age).unwrap_or(u64::MAX) / 1000 >= refresh_secs
    }

    /// Org policy from the `agent.*` flags.
    pub fn policy(&self) -> OrgPolicy {
        OrgPolicy {
            default_mode: self
                .flags
                .get(DEFAULT_MODE_FLAG)
                .and_then(|v| serde_json::from_value::<PermissionMode>(v.clone()).ok()),
            bypass_mode_allowed: self
                .flags
                .get(BYPASS_FLAG)
                .and_then(serde_json::Value::as_bool),
            ..OrgPolicy::default()
        }
    }

    /// Applies flags that set config values (`agent.compaction.threshold`).
    pub fn apply(&self, config: &mut AgentConfig) {
        if let Some(percent) = self
            .flags
            .get(COMPACTION_FLAG)
            .and_then(serde_json::Value::as_u64)
            .and_then(|p| u8::try_from(p).ok())
            .filter(|p| (1..=100).contains(p))
        {
            config.context.compact_percent = percent;
        }
    }
}

/// Fetches the flags of `server` with `access_token` and writes the cache. A 304 keeps the
/// cached flags and only renews `fetched_at`.
pub async fn fetch(home: &Path, server: &Url, access_token: &str) -> Result<FlagsCache, CliError> {
    let client = ServerClient::new(server.clone())?;
    let mut cache = FlagsCache::load(home, Some(server));
    let answer = client.flags(access_token, cache.etag.as_deref()).await?;
    if let Some(answer) = answer {
        cache.flags = answer.flags;
        cache.etag = answer.etag;
    }
    cache.server = credentials::server_key(server);
    cache.fetched_at = now_ms();
    write_json(&FlagsCache::path(home), &cache)?;
    Ok(cache)
}

/// Refreshes the cache in the background when it is stale (never blocks startup). Errors
/// are ignored: the cached flags or local settings apply meanwhile.
pub fn refresh_in_background(home: &Path, server: Option<Url>, refresh_secs: u64) {
    let Some(server) = server else { return };
    if !FlagsCache::load(home, Some(&server)).stale(refresh_secs) {
        return;
    }
    let home = home.to_path_buf();
    tokio::spawn(async move {
        let Ok(Some(login)) = credentials::StoredLogin::load(&home, &server) else {
            return;
        };
        let Ok(token) = manthan_providers::TokenSource::token(&*login).await else {
            return;
        };
        let _ = fetch(&home, &server, token.expose()).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn policy_and_config_from_flags() {
        let cache = FlagsCache {
            server: "s".into(),
            fetched_at: now_ms(),
            etag: None,
            flags: BTreeMap::from([
                (DEFAULT_MODE_FLAG.into(), json!("accept-edits")),
                (BYPASS_FLAG.into(), json!(false)),
                (COMPACTION_FLAG.into(), json!(70)),
                ("features.vision".into(), json!(true)),
            ]),
        };
        let policy = cache.policy();
        assert_eq!(policy.default_mode, Some(PermissionMode::AcceptEdits));
        assert_eq!(policy.bypass_mode_allowed, Some(false));
        let mut config = AgentConfig::default();
        cache.apply(&mut config);
        assert_eq!(config.context.compact_percent, 70);
        assert!(!cache.stale(300));
        assert!(FlagsCache::default().stale(300));
    }

    #[test]
    fn absent_or_bad_flags_change_nothing() {
        let cache = FlagsCache {
            flags: BTreeMap::from([
                (DEFAULT_MODE_FLAG.into(), json!("yolo")),
                (COMPACTION_FLAG.into(), json!(400)),
            ]),
            ..FlagsCache::default()
        };
        assert_eq!(cache.policy(), OrgPolicy::default());
        let mut config = AgentConfig::default();
        cache.apply(&mut config);
        assert_eq!(config.context.compact_percent, 85);
    }
}
