//! Client-visible server flags (ARCHITECTURE-PLAN §12.3): fetched from `GET /v1/flags` at
//! login and again when the cache is older than `server.flags_refresh_secs`, cached in
//! `<home>/flags.json`, and turned into the org policy's flags ([`OrgFlags`]) and config
//! overrides. When a flag is absent (an older server) the local settings apply.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use manthan_agent_core::AgentConfig;
use manthan_settings::OrgFlags;
use manthan_settings::org::COMPACTION_THRESHOLD;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::CliError;
use crate::credentials;
use crate::files::{now_ms, read_json, write_json};
use crate::server::ServerClient;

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

    /// The `agent.*` flags, typed, with a warning for each flag of the wrong type.
    pub fn org_flags(&self) -> (OrgFlags, Vec<String>) {
        OrgFlags::from_flags(&self.flags)
    }

    /// Applies flags that set config values (`agent.compaction.threshold`).
    pub fn apply(&self, config: &mut AgentConfig) {
        if let Some(percent) = self
            .flags
            .get(COMPACTION_THRESHOLD)
            .and_then(serde_json::Value::as_u64)
            .and_then(|p| u8::try_from(p).ok())
            .filter(|p| (1..=100).contains(p))
        {
            config.context.compact_percent = percent;
        }
        // The org's limit on subagents at once can only lower the local one.
        if let Some(most) = self
            .flags
            .get(manthan_settings::org::SUBAGENTS_MAX_PARALLEL)
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n >= 1)
        {
            config.subagents.max_parallel = config.subagents.max_parallel.min(most);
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
    // The policy body travels with the flags; a failure keeps the cached one.
    if let Err(e) = crate::policy::fetch(home, server, access_token).await {
        tracing::debug!("agent policy not refreshed: {e}");
    }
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

    use manthan_agent_protocol::PermissionMode;
    use manthan_settings::org::{BYPASS_MODE_ALLOWED, DEFAULT_PERMISSION_MODE};

    #[test]
    fn policy_and_config_from_flags() {
        let cache = FlagsCache {
            server: "s".into(),
            fetched_at: now_ms(),
            etag: None,
            flags: BTreeMap::from([
                (DEFAULT_PERMISSION_MODE.into(), json!("accept-edits")),
                (BYPASS_MODE_ALLOWED.into(), json!(false)),
                (COMPACTION_THRESHOLD.into(), json!(70)),
                ("features.vision".into(), json!(true)),
            ]),
        };
        let (policy, warnings) = cache.org_flags();
        assert_eq!(warnings, Vec::<String>::new());
        assert_eq!(
            policy.default_permission_mode,
            Some(PermissionMode::AcceptEdits)
        );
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
                (DEFAULT_PERMISSION_MODE.into(), json!("yolo")),
                (COMPACTION_THRESHOLD.into(), json!(400)),
            ]),
            ..FlagsCache::default()
        };
        let (policy, warnings) = cache.org_flags();
        assert_eq!(policy.default_permission_mode, None);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        let mut config = AgentConfig::default();
        cache.apply(&mut config);
        assert_eq!(config.context.compact_percent, 85);
    }
}
