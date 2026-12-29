//! The org policy body from Manthan Server (`GET /v1/agent/policy`, a settings file), fetched
//! with the flags and cached in `<home>/policy.json`. It becomes the `org` settings layer
//! together with the `agent.*` flags.
//!
//! A cached policy that is not a valid settings file is an error: a broken policy must not be
//! silently ignored. A server without the route (404) has no policy body.

use std::path::{Path, PathBuf};

use manthan_settings::{SettingsFile, parse_settings};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::CliError;
use crate::credentials;
use crate::files::{now_ms, read_json, write_json};
use crate::server::{PolicyAnswer, ServerClient};

/// `<home>/policy.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PolicyCache {
    /// Server the policy came from.
    #[serde(default)]
    pub server: String,
    /// When it was fetched (Unix milliseconds).
    #[serde(default)]
    pub fetched_at: i64,
    /// Etag for `If-None-Match`.
    #[serde(default)]
    pub etag: Option<String>,
    /// The policy body; `None` when the server has none.
    #[serde(default)]
    pub policy: Option<serde_json::Value>,
}

impl PolicyCache {
    /// The cache file under `home`.
    pub fn path(home: &Path) -> PathBuf {
        home.join("policy.json")
    }

    /// The cached policy of `server` (empty when cached for another server or missing).
    pub fn load(home: &Path, server: Option<&Url>) -> Result<Self, CliError> {
        let cache: Self = read_json(&Self::path(home))?;
        Ok(match server {
            Some(url) if cache.server == credentials::server_key(url) => cache,
            _ => Self::default(),
        })
    }

    /// The policy as a settings file. Unknown keys or wrong types are an error naming the
    /// cache file.
    pub fn settings(&self, home: &Path) -> Result<Option<SettingsFile>, CliError> {
        let Some(body) = &self.policy else {
            return Ok(None);
        };
        let origin = Self::path(home);
        parse_settings(&body.to_string(), &origin)
            .map(Some)
            .map_err(|e| CliError::Config(format!("server policy: {e}")))
    }
}

/// Fetches the policy of `server` and writes the cache. A 304 keeps the cached policy; a 404
/// clears it. A body that is not a valid settings file is refused and the cache kept.
pub async fn fetch(home: &Path, server: &Url, access_token: &str) -> Result<PolicyCache, CliError> {
    let client = ServerClient::new(server.clone())?;
    let mut cache = PolicyCache::load(home, Some(server)).unwrap_or_default();
    match client
        .agent_policy(access_token, cache.etag.as_deref())
        .await?
    {
        PolicyAnswer::NotModified => {}
        PolicyAnswer::Absent => {
            cache.policy = None;
            cache.etag = None;
        }
        PolicyAnswer::Policy { body, etag } => {
            parse_settings(&body.to_string(), Path::new("GET /v1/agent/policy"))
                .map_err(|e| CliError::Server(format!("agent policy: {e}")))?;
            cache.policy = Some(body);
            cache.etag = etag;
        }
    }
    cache.server = credentials::server_key(server);
    cache.fetched_at = now_ms();
    write_json(&PolicyCache::path(home), &cache)?;
    Ok(cache)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn url() -> Url {
        Url::parse("https://server.example").unwrap()
    }

    #[test]
    fn cached_policy_is_kept_per_server_and_checked() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        assert_eq!(
            PolicyCache::load(home, Some(&url())).unwrap(),
            PolicyCache::default()
        );
        let cache = PolicyCache {
            server: credentials::server_key(&url()),
            fetched_at: 1,
            etag: Some("\"1\"".into()),
            policy: Some(json!({"permissions": {"deny": ["Bash(curl:*)"]}})),
        };
        write_json(&PolicyCache::path(home), &cache).unwrap();
        let loaded = PolicyCache::load(home, Some(&url())).unwrap();
        let file = loaded.settings(home).unwrap().unwrap();
        assert_eq!(file.permissions.deny, ["Bash(curl:*)"]);
        let other = Url::parse("https://other.example").unwrap();
        assert_eq!(PolicyCache::load(home, Some(&other)).unwrap().policy, None);
        assert_eq!(PolicyCache::load(home, None).unwrap().policy, None);

        let bad = PolicyCache {
            policy: Some(json!({"permissions": {"nope": 1}})),
            ..cache
        };
        let err = bad.settings(home).unwrap_err().to_string();
        assert!(
            err.contains("server policy") && err.contains("policy.json"),
            "{err}"
        );
        std::fs::write(PolicyCache::path(home), "{not json").unwrap();
        assert!(PolicyCache::load(home, Some(&url())).is_err());
    }
}
