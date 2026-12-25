//! [`PeriodQuotas`]: tokens per UTC month for each person and monthly token budgets for each
//! organisation (`docs/specs/server-v1.md` § Plans and quotas, § Budgets).
//!
//! The counters live in the [`RateLimitStore`] under keys that name the UTC month
//! (`month:<yyyy-mm>:user:<id>`, `month:<yyyy-mm>:org:<id>`), so a new month starts at zero and a
//! cluster shares them through its store. Every request is counted, whether or not a cap applies,
//! so switching a cap on later sees the whole month. After a restart [`PeriodQuotas::seed`] puts
//! this month's usage from the database back into an empty store.

use std::sync::Arc;
use std::time::Duration;

use manthan_db::{RepoError, UsageGroupBy, UsageQuery, UsageRepo};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::time::{Clock, UnixMillis};
use uuid::Uuid;

use crate::RateLimitStore;

const DAY_MS: i64 = 86_400_000;
/// Counters outlive their month by this much, so a slow clock on one replica still finds them.
const GRACE: Duration = Duration::from_hours(48);

/// Who a request counts against, and the caps that apply to it. A cap of 0 means none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotaSubject {
    /// The person.
    pub user_id: Uuid,
    /// Their plan's `tokens_per_month` while monthly quotas are enforced, else 0.
    pub monthly_cap: u64,
    /// The organisation the request acts in, if any.
    pub org: Option<OrgBudget>,
}

/// An organisation and its monthly budget (0 = none, or budgets switched off).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrgBudget {
    /// `organizations.id`.
    pub org_id: Uuid,
    /// Tokens per UTC month.
    pub budget: u64,
}

/// Why a request was refused before it ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QuotaRefusal {
    /// The person's plan allows no more tokens this month.
    #[error("monthly tokens used up")]
    Monthly {
        /// Until the next UTC month.
        retry_after: Duration,
    },
    /// The organisation's monthly budget is spent.
    #[error("organisation budget used up")]
    Budget {
        /// Until the next UTC month.
        retry_after: Duration,
    },
}

impl QuotaRefusal {
    /// The code for the client: the same 429 as the daily quota.
    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        ErrorCode::TokensPerDayExceeded
    }

    /// The `param` of the error body, so clients can tell the limits apart.
    #[must_use]
    pub const fn param(&self) -> &'static str {
        match self {
            Self::Monthly { .. } => "tokens_per_month",
            Self::Budget { .. } => "budget_tokens_per_month",
        }
    }

    /// For `Retry-After`.
    #[must_use]
    pub const fn retry_after(&self) -> Duration {
        match self {
            Self::Monthly { retry_after } | Self::Budget { retry_after } => *retry_after,
        }
    }
}

/// See the module documentation.
pub struct PeriodQuotas {
    store: Arc<dyn RateLimitStore>,
    clock: Arc<dyn Clock>,
}

/// `(year, month)` of a UTC instant, month 1–12.
#[must_use]
pub fn utc_month(at: UnixMillis) -> (i64, u32) {
    // Howard Hinnant's `civil_from_days`.
    let z = at.0.div_euclid(DAY_MS) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, u32::try_from(month).unwrap_or(1))
}

/// Midnight UTC of the first day of `(year, month)` (`days_from_civil`).
#[must_use]
pub fn month_start(year: i64, month: u32) -> UnixMillis {
    let (y, m) = (year - i64::from(month <= 2), i64::from(month));
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    UnixMillis((era * 146_097 + doe - 719_468) * DAY_MS)
}

/// The UTC month that contains `at`, as a half-open range.
#[must_use]
pub fn month_range(at: UnixMillis) -> (UnixMillis, UnixMillis) {
    let (year, month) = utc_month(at);
    let next = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    (month_start(year, month), month_start(next.0, next.1))
}

fn month_label(at: UnixMillis) -> String {
    let (year, month) = utc_month(at);
    format!("{year:04}-{month:02}")
}

fn user_key(user: Uuid, at: UnixMillis) -> String {
    format!("month:{}:user:{user}", month_label(at))
}

fn org_key(org: Uuid, at: UnixMillis) -> String {
    format!("month:{}:org:{org}", month_label(at))
}

fn until(from: UnixMillis, to: UnixMillis) -> Duration {
    Duration::from_millis(u64::try_from(to.0 - from.0).unwrap_or(0))
}

impl PeriodQuotas {
    /// Counters in `store`, months by `clock`.
    pub fn new(store: Arc<dyn RateLimitStore>, clock: Arc<dyn Clock>) -> Self {
        Self { store, clock }
    }

    fn ttl(now: UnixMillis) -> Duration {
        until(now, month_range(now).1) + GRACE
    }

    /// Refuses a request whose estimate would pass a cap. Consumes nothing.
    ///
    /// # Errors
    /// [`QuotaRefusal`] with the time until the next UTC month.
    pub async fn check(&self, s: &QuotaSubject, estimated: u64) -> Result<(), QuotaRefusal> {
        let now = self.clock.now();
        let retry_after = until(now, month_range(now).1).max(Duration::from_secs(1));
        if s.monthly_cap > 0 {
            let spent = self.store.get_window(&user_key(s.user_id, now)).await;
            if spent.saturating_add(estimated) > s.monthly_cap {
                return Err(QuotaRefusal::Monthly { retry_after });
            }
        }
        if let Some(org) = s.org.filter(|o| o.budget > 0) {
            let spent = self.store.get_window(&org_key(org.org_id, now)).await;
            if spent.saturating_add(estimated) > org.budget {
                return Err(QuotaRefusal::Budget { retry_after });
            }
        }
        Ok(())
    }

    /// Counts what a finished request used. Returns the organisation's new monthly total.
    pub async fn record(&self, s: &QuotaSubject, tokens: u64) -> Option<u64> {
        let now = self.clock.now();
        let ttl = Self::ttl(now);
        self.store
            .add_window(&user_key(s.user_id, now), tokens, ttl)
            .await;
        match s.org {
            Some(org) => Some(
                self.store
                    .add_window(&org_key(org.org_id, now), tokens, ttl)
                    .await,
            ),
            None => None,
        }
    }

    /// Tokens the person used this UTC month.
    pub async fn user_spent(&self, user_id: Uuid) -> u64 {
        let now = self.clock.now();
        self.store.get_window(&user_key(user_id, now)).await
    }

    /// Tokens the organisation used this UTC month.
    pub async fn org_spent(&self, org_id: Uuid) -> u64 {
        let now = self.clock.now();
        self.store.get_window(&org_key(org_id, now)).await
    }

    /// Puts this month's usage from the database into counters that are still empty, so a
    /// restart does not refill the monthly quotas. A shared store keeps its counters.
    ///
    /// # Errors
    /// The repository's.
    pub async fn seed(&self, usage: &dyn UsageRepo) -> Result<(), RepoError> {
        let now = self.clock.now();
        let (from, to) = month_range(now);
        let ttl = Self::ttl(now);
        for (group_by, key) in [
            (
                UsageGroupBy::User,
                user_key as fn(Uuid, UnixMillis) -> String,
            ),
            (UsageGroupBy::Org, org_key),
        ] {
            let q = UsageQuery {
                from,
                to,
                group_by,
                user_id: None,
                model_name: None,
                status: None,
                org_id: None,
                team_id: None,
            };
            for bucket in usage.aggregate(q).await? {
                let Ok(id) = bucket.bucket.parse::<Uuid>() else {
                    continue; // personal requests in the org grouping
                };
                let spent = bucket
                    .prompt_tokens
                    .saturating_add(bucket.completion_tokens);
                let key = key(id, now);
                if spent > 0 && self.store.get_window(&key).await == 0 {
                    self.store.add_window(&key, spent, ttl).await;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use manthan_db::testing::MemoryDb;
    use manthan_protocol::time::FakeClock;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::MemoryRateLimitStore;

    #[test]
    fn months_and_their_bounds() {
        // 2027-01-15T00:00:00Z.
        let mid_january = UnixMillis(1_800_000_000_000 - 1_800_000_000_000 % DAY_MS);
        assert_eq!(utc_month(mid_january), (2027, 1));
        let (from, to) = month_range(mid_january);
        assert_eq!(utc_month(from), (2027, 1));
        assert_eq!(utc_month(UnixMillis(from.0 - 1)), (2026, 12));
        assert_eq!(utc_month(to), (2027, 2));
        assert_eq!(utc_month(UnixMillis(to.0 - 1)), (2027, 1));
        assert_eq!(to.0 - from.0, 31 * DAY_MS);
        let (feb, mar) = month_range(to);
        assert_eq!(mar.0 - feb.0, 28 * DAY_MS);
        let (dec, jan) = month_range(UnixMillis(from.0 - 1));
        assert_eq!((utc_month(dec), utc_month(jan)), ((2026, 12), (2027, 1)));
        assert_eq!(month_start(2024, 3).0 - month_start(2024, 2).0, 29 * DAY_MS);
        assert_eq!(month_start(1970, 1), UnixMillis(0));
    }

    fn quotas() -> (Arc<FakeClock>, PeriodQuotas) {
        let clock = Arc::new(FakeClock::new(UnixMillis(1_800_000_000_000)));
        let store = Arc::new(MemoryRateLimitStore::new(clock.clone()));
        (clock.clone(), PeriodQuotas::new(store, clock))
    }

    #[tokio::test]
    async fn monthly_caps_and_budgets_refuse_until_the_next_month() {
        let (clock, q) = quotas();
        let org_id = Uuid::now_v7();
        let subject = QuotaSubject {
            user_id: Uuid::now_v7(),
            monthly_cap: 100,
            org: Some(OrgBudget {
                org_id,
                budget: 150,
            }),
        };
        assert_eq!(q.check(&subject, 100).await, Ok(()));
        assert_eq!(q.record(&subject, 90).await, Some(90));
        let refused = q.check(&subject, 20).await.unwrap_err();
        assert_eq!(refused.param(), "tokens_per_month");
        assert_eq!(refused.code(), ErrorCode::TokensPerDayExceeded);
        let (_, next) = month_range(clock.now());
        assert_eq!(refused.retry_after(), until(clock.now(), next));

        // Another member of the same org spends the rest of the budget.
        let colleague = QuotaSubject {
            user_id: Uuid::now_v7(),
            ..subject
        };
        assert_eq!(q.record(&colleague, 50).await, Some(140));
        let refused = q.check(&colleague, 20).await.unwrap_err();
        assert_eq!(refused.param(), "budget_tokens_per_month");
        let personal = QuotaSubject {
            org: None,
            ..colleague
        };
        assert_eq!(q.check(&personal, 20).await, Ok(()), "outside the org");
        let uncapped = QuotaSubject {
            monthly_cap: 0,
            org: Some(OrgBudget { org_id, budget: 0 }),
            ..subject
        };
        assert_eq!(q.check(&uncapped, 1_000).await, Ok(()), "caps of 0");
        assert_eq!(q.org_spent(org_id).await, 140);
        assert_eq!(q.user_spent(subject.user_id).await, 90);

        clock.set(next);
        assert_eq!(q.check(&subject, 100).await, Ok(()), "a new month");
        assert_eq!(q.org_spent(org_id).await, 0);
    }

    #[tokio::test]
    async fn a_restart_keeps_the_month_spent() {
        use manthan_db::{NewUsageEvent, Repos, UsageEndpoint, UsageStatus};
        use manthan_protocol::manthan::{Priority, Role, SignupSource};

        let (clock, q) = quotas();
        let repos: Repos = MemoryDb::repos();
        let user = repos
            .users
            .create(
                manthan_db::NewUser {
                    id: Uuid::now_v7(),
                    email: "a@x".to_owned(),
                    email_normalized: "a@x".to_owned(),
                    display_name: String::new(),
                    role: Role::Member,
                    plan_id: manthan_db::testing::PLAN_MEMBER,
                    signup_source: SignupSource::Invite,
                    invited_by: None,
                    email_verified_at: None,
                    created_at: clock.now(),
                },
                None,
                None,
            )
            .await
            .unwrap();
        let org_id = Uuid::now_v7();
        let event = |at: UnixMillis, org_id| NewUsageEvent {
            id: Uuid::now_v7(),
            request_id: manthan_protocol::ids::RequestId::new_v7(),
            user_id: user.id,
            api_key_id: None,
            model_id: None,
            model_name: "m".to_owned(),
            requested_model: "m".to_owned(),
            endpoint: UsageEndpoint::Chat,
            stream: false,
            priority: Priority::Interactive,
            status: UsageStatus::Ok,
            error_code: None,
            prompt_tokens: 30,
            completion_tokens: 10,
            cached_tokens: 0,
            queue_ms: 0,
            ttft_ms: None,
            duration_ms: 0,
            created_at: at,
            org_id,
            team_id: None,
        };
        let (start, _) = month_range(clock.now());
        let last_month = UnixMillis(start.0 - 1);
        repos
            .usage
            .insert_batch(vec![
                event(clock.now(), None),
                event(clock.now(), Some(org_id)),
                event(last_month, Some(org_id)),
            ])
            .await
            .unwrap();
        q.seed(&*repos.usage).await.unwrap();
        assert_eq!(q.user_spent(user.id).await, 80);
        assert_eq!(q.org_spent(org_id).await, 40);
        q.seed(&*repos.usage).await.unwrap();
        assert_eq!(
            q.user_spent(user.id).await,
            80,
            "seeding twice adds nothing"
        );
    }
}
