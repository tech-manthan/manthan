//! The replicas that run right now, each announced under `node:<id>` with a short expiry, for
//! `doctor`: same version, same JWT signing key, same sealing key.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::Cluster;
use crate::valkey::{Reply, ValkeyError};

/// How long an announcement lives without a refresh.
const TTL: Duration = Duration::from_secs(30);
/// How often it is refreshed.
const EVERY: Duration = Duration::from_secs(10);

/// What a replica announces. Keys are given by their public ids only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeInfo {
    /// `cluster.node_id` (or the random id).
    pub node_id: String,
    /// The server version.
    pub version: String,
    /// The `kid` of the JWT signing key (published in the JWKS anyway).
    pub jwt_kid: String,
    /// The id of the sealing key that seals (8 hex digits of its SHA-256); empty without one.
    pub sealing_key_id: String,
    /// When it started (Unix milliseconds).
    pub started_at: i64,
}

impl Cluster {
    /// Announces this replica now and every 10 s until stopped.
    pub fn announce(&self, info: NodeInfo) {
        let valkey = self.valkey.clone();
        let stop = self.stop_token();
        let key = valkey.key(&format!("node:{}", info.node_id));
        tokio::spawn(async move {
            let Ok(body) = serde_json::to_vec(&info) else {
                return;
            };
            let ttl = TTL.as_secs().to_string();
            loop {
                let set = valkey
                    .cmd(&[b"SET", key.as_bytes(), &body, b"EX", ttl.as_bytes()])
                    .await;
                if let Err(error) = set {
                    tracing::debug!(%error, "replica announcement not refreshed");
                }
                tokio::select! {
                    () = stop.cancelled() => break,
                    () = tokio::time::sleep(EVERY) => {}
                }
            }
            let _ = valkey.cmd(&[b"DEL", key.as_bytes()]).await;
        });
    }

    /// Every replica announced within the last 30 s, sorted by id.
    ///
    /// # Errors
    /// Valkey cannot be reached.
    pub async fn nodes(&self) -> Result<Vec<NodeInfo>, ValkeyError> {
        let pattern = self.valkey.key("node:*");
        let mut cursor = "0".to_owned();
        let mut keys = Vec::new();
        loop {
            let reply = self
                .valkey
                .cmd(&[
                    b"SCAN",
                    cursor.as_bytes(),
                    b"MATCH",
                    pattern.as_bytes(),
                    b"COUNT",
                    b"100",
                ])
                .await?;
            let Reply::Array(parts) = reply else {
                return Err(ValkeyError::Protocol);
            };
            let [next, Reply::Array(found)] = parts.as_slice() else {
                return Err(ValkeyError::Protocol);
            };
            for key in found {
                if let Some(key) = key.text()? {
                    keys.push(key);
                }
            }
            cursor = next.text()?.unwrap_or_default();
            if cursor == "0" || keys.len() > 10_000 {
                break;
            }
        }
        let mut nodes = Vec::new();
        for key in keys {
            if let Some(text) = self.valkey.cmd(&[b"GET", key.as_bytes()]).await?.text()?
                && let Ok(info) = serde_json::from_str::<NodeInfo>(&text)
            {
                nodes.push(info);
            }
        }
        nodes.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        Ok(nodes)
    }
}
