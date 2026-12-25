//! `leader_leases`: which replica runs a background job ([`LeaderElection`]).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use manthan_protocol::time::{Clock, UnixMillis};
use uuid::Uuid;

use super::{Result, SqlRepos, Tx, args};
use crate::cluster::{LeaderElection, Leadership};
use crate::pool::Database;

/// [`LeaderElection`] over the `leader_leases` table, for replicas that share one database.
///
/// Times are this replica's clock, so replicas need synchronised clocks (NTP); a skew much
/// smaller than the lease is fine. Each process is a new holder.
pub struct SqlLeader {
    repos: SqlRepos,
    holder: String,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for SqlLeader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlLeader")
            .field("holder", &self.holder)
            .finish_non_exhaustive()
    }
}

impl Database {
    /// The lease election of this process: holder `<node>-<random>` (or just random).
    #[must_use]
    pub fn leader(&self, node: &str, clock: Arc<dyn Clock>) -> SqlLeader {
        let random = Uuid::now_v7().simple().to_string();
        let random = &random[random.len() - 12..];
        let holder = if node.is_empty() {
            format!("node-{random}")
        } else {
            format!("{node}-{random}")
        };
        SqlLeader {
            repos: SqlRepos(self.clone()),
            holder,
            clock,
        }
    }
}

const TAKE: &str = "INSERT INTO leader_leases (name, holder, lease_until, acquired_at, term)
    VALUES ($1, $2, $3, $4, 1)
    ON CONFLICT (name) DO UPDATE SET
        term = CASE WHEN leader_leases.holder = excluded.holder
            THEN leader_leases.term ELSE leader_leases.term + 1 END,
        acquired_at = CASE WHEN leader_leases.holder = excluded.holder
            THEN leader_leases.acquired_at ELSE excluded.acquired_at END,
        holder = excluded.holder,
        lease_until = excluded.lease_until
    WHERE leader_leases.holder = excluded.holder OR leader_leases.lease_until <= $4";

const RENEW: &str = "UPDATE leader_leases SET lease_until = $3
    WHERE name = $1 AND holder = $2 AND lease_until > $4";

impl SqlLeader {
    /// Who holds `job` after the write, in the same transaction.
    async fn state(&self, tx: &mut Tx, job: &str, now: UnixMillis) -> Result<Leadership> {
        let sql = "SELECT holder, lease_until, term FROM leader_leases WHERE name = $1";
        let rows = tx.rows(sql, args![job]).await?;
        let Some(row) = rows.first() else {
            return Ok(Leadership::Follower { holder: None });
        };
        let holder: String = row.get("holder")?;
        let until: UnixMillis = row.get("lease_until")?;
        let term: u64 = row.get("term")?;
        Ok(if holder == self.holder && until > now {
            Leadership::Leader { until, term }
        } else {
            Leadership::Follower {
                holder: (until > now).then_some(holder),
            }
        })
    }

    async fn write(&self, sql: &'static str, job: &str, ttl: Duration) -> Result<Leadership> {
        let now = self.clock.now();
        let until = now.saturating_add(ttl);
        let mut tx = self.repos.begin().await?;
        // Both statements: $1 job, $2 holder, $3 new end, $4 now.
        let args = args![job, self.holder.as_str(), until, now];
        tx.execute(sql, args).await?;
        let state = self.state(&mut tx, job, now).await?;
        tx.commit().await?;
        Ok(state)
    }
}

#[async_trait]
impl LeaderElection for SqlLeader {
    fn holder(&self) -> &str {
        &self.holder
    }

    async fn acquire(&self, job: &str, ttl: Duration) -> Result<Leadership> {
        self.write(TAKE, job, ttl).await
    }

    async fn renew(&self, job: &str, ttl: Duration) -> Result<Leadership> {
        self.write(RENEW, job, ttl).await
    }

    async fn release(&self, job: &str) -> Result<()> {
        // The row stays, so the next holder gets a higher term.
        let sql = "UPDATE leader_leases SET lease_until = 0 WHERE name = $1 AND holder = $2";
        self.repos
            .execute(sql, args![job, self.holder.as_str()])
            .await?;
        Ok(())
    }
}
