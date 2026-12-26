//! Cluster mode (`docs/specs/server-v1.md` § Cluster mode): what several replicas of Manthan
//! Server share besides the database.
//!
//! - [`Valkey`]: a small client of our own (RESP2, TLS, pub/sub).
//! - [`ValkeyRateLimitStore`]: the router's rate limits and token counters for every replica.
//! - [`AuthBus`], [`SharedCredentialCache`], [`SharedAttemptLimiter`]: revocations, cache
//!   invalidations and login-throttle counts told to every replica at once.
//! - [`ValkeyFlagChangeFeed`]: flag changes applied on every replica within a second.
//! - [`ChatStops`]: "stop" on a web chat answer reaches the replica writing it.
//! - [`Cluster::announce`] and [`Cluster::nodes`]: which replicas run, and whether they share the
//!   signing and sealing keys (for `doctor`).
//! - [`S3FileStore`]: uploads in an S3-compatible bucket, the same for every replica.
//!
//! One server uses none of it.

pub mod bus;
pub mod chat;
mod nodes;
pub mod rate_limit;
pub mod s3;
#[cfg(test)]
mod s3_tests;
#[cfg(feature = "valkey-tests")]
pub mod testing;
pub mod valkey;
#[cfg(all(test, feature = "valkey-tests"))]
mod valkey_tests;

use std::time::Duration;

use manthan_config::ClusterConfig;
use tokio_util::sync::CancellationToken;

pub use bus::{
    AuthBus, AuthEvent, AuthTargets, SharedAttemptLimiter, SharedCredentialCache,
    ValkeyFlagChangeFeed, listen_auth,
};
pub use chat::{ChatStops, listen_chat_stops};
pub use nodes::NodeInfo;
pub use rate_limit::ValkeyRateLimitStore;
pub use s3::{S3FileStore, S3Settings};
pub use valkey::{Reply, Subscription, Valkey, ValkeyError};

/// The shared parts of one replica: its Valkey connection, its subscription to the event
/// channels, and the auth publisher. Everything stops with [`Cluster::stop`].
pub struct Cluster {
    /// Commands.
    pub valkey: Valkey,
    /// This replica's id in messages and leases.
    pub node_id: String,
    /// The event channels.
    pub subscription: Subscription,
    /// Auth events to the other replicas.
    pub bus: AuthBus,
    stop: CancellationToken,
}

impl std::fmt::Debug for Cluster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cluster")
            .field("node_id", &self.node_id)
            .finish_non_exhaustive()
    }
}

impl Cluster {
    /// Connects to `cluster.valkey_url` (one `PING`, so a wrong URL or password stops startup)
    /// and subscribes to the event channels.
    ///
    /// # Errors
    /// No URL, a malformed one, or Valkey cannot be reached.
    pub async fn connect(config: &ClusterConfig) -> Result<Self, ValkeyError> {
        let url = config
            .valkey_url
            .as_ref()
            .ok_or(ValkeyError::Url("not set"))?;
        let valkey = Valkey::new(url, &config.key_prefix, config.valkey_timeout)?;
        valkey.ping().await?;
        let node_id = if config.node_id.is_empty() {
            let id = uuid::Uuid::now_v7().simple().to_string();
            format!("node-{}", &id[id.len() - 12..])
        } else {
            config.node_id.clone()
        };
        let stop = CancellationToken::new();
        let subscription = valkey.subscribe(
            &[bus::AUTH_CHANNEL, bus::FLAGS_CHANNEL, chat::CHAT_CHANNEL],
            stop.clone(),
        );
        // Messages sent before the subscription is confirmed would be lost; wait for it briefly.
        let deadline = tokio::time::Instant::now() + config.valkey_timeout;
        while !subscription.is_connected() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let bus = AuthBus::start(valkey.clone(), node_id.clone(), stop.clone());
        Ok(Self {
            valkey,
            node_id,
            subscription,
            bus,
            stop,
        })
    }

    /// Chat stops of this replica (see [`listen_chat_stops`] for the receiving side).
    #[must_use]
    pub fn chat_stops(&self) -> ChatStops {
        ChatStops::new(self.valkey.clone(), self.node_id.clone())
    }

    /// The flag feed over the subscription.
    #[must_use]
    pub fn flag_feed(&self) -> ValkeyFlagChangeFeed {
        ValkeyFlagChangeFeed::start(self.valkey.clone(), &self.subscription, self.stop.clone())
    }

    /// A token that is cancelled by [`Self::stop`].
    #[must_use]
    pub fn stop_token(&self) -> CancellationToken {
        self.stop.clone()
    }

    /// Stops the subscription, the publisher and the announcement.
    pub fn stop(&self) {
        self.stop.cancel();
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
