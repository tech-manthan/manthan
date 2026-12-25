//! `usage_events`.

use async_trait::async_trait;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::TokenTotals;
use manthan_protocol::manthan::admin::UsageBucket;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::{Arg, FromRow, Result, Row, SqlRepos, args, limit, page, text};
use crate::repo::{RepoError, UsageRepo};
use crate::rows::{
    DAY_MS, NewUsageEvent, Page, PageReq, UsageEventRow, UsageGroupBy, UsageQuery, utc_date,
};

impl FromRow for UsageEventRow {
    fn from_row(r: &Row) -> Result<Self> {
        let request_id: String = r.get("request_id")?;
        Ok(Self {
            id: r.get("id")?,
            request_id: request_id
                .parse()
                .map_err(|_| RepoError::Database("column request_id".to_owned()))?,
            user_id: r.get("user_id")?,
            api_key_id: r.get("api_key_id")?,
            model_id: r.get("model_id")?,
            model_name: r.get("model_name")?,
            requested_model: r.get("requested_model")?,
            endpoint: r.parse("endpoint")?,
            stream: r.get("stream")?,
            priority: r.parse("priority")?,
            status: r.parse("status")?,
            // A code this build does not know (written by a newer one) must not hide the row.
            error_code: r
                .get::<Option<String>>("error_code")?
                .and_then(|c| ErrorCode::from_code(&c)),
            prompt_tokens: r.get("prompt_tokens")?,
            completion_tokens: r.get("completion_tokens")?,
            cached_tokens: r.get("cached_tokens")?,
            queue_ms: r.get("queue_ms")?,
            ttft_ms: r.get("ttft_ms")?,
            duration_ms: r.get("duration_ms")?,
            created_at: r.get("created_at")?,
            org_id: r.get("org_id")?,
            team_id: r.get("team_id")?,
        })
    }
}

impl FromRow for UsageBucket {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            bucket: r.get("bucket")?,
            requests: r.get("requests")?,
            prompt_tokens: r.get("prompt")?,
            completion_tokens: r.get("completion")?,
            errors: r.get("errors")?,
            cancelled: r.get("cancelled")?,
            rejected: r.get("rejected")?,
        })
    }
}

/// `$1..$7` of every [`UsageQuery`].
macro_rules! matching {
    () => {
        " FROM usage_events WHERE created_at >= $1 AND created_at < $2
            AND ($3 IS NULL OR user_id = $3) AND ($4 IS NULL OR model_name = $4)
            AND ($5 IS NULL OR status = $5) AND ($6 IS NULL OR org_id = $6)
            AND ($7 IS NULL OR team_id = $7) "
    };
}

/// SUM(BIGINT) is NUMERIC on Postgres, hence the casts.
macro_rules! buckets {
    ($bucket:literal) => {
        concat!(
            "SELECT ",
            $bucket,
            " AS bucket, COUNT(*) AS requests,
                CAST(COALESCE(SUM(prompt_tokens), 0) AS BIGINT) AS prompt,
                CAST(COALESCE(SUM(completion_tokens), 0) AS BIGINT) AS completion,
                COUNT(CASE WHEN status = 'error' THEN 1 END) AS errors,
                COUNT(CASE WHEN status = 'cancelled' THEN 1 END) AS cancelled,
                COUNT(CASE WHEN status = 'rejected' THEN 1 END) AS rejected",
            matching!()
        )
    };
}

fn query_args(q: &UsageQuery, from: UnixMillis, to: UnixMillis) -> Vec<Arg> {
    args![
        from,
        to,
        q.user_id,
        q.model_name.as_deref(),
        q.status.as_ref().map(text),
        q.org_id,
        q.team_id
    ]
}

impl SqlRepos {
    /// One query per day that has events, because time arithmetic does not belong in SQL.
    async fn by_day(&self, q: &UsageQuery) -> Result<Vec<UsageBucket>> {
        const NEXT: &str = concat!("SELECT MIN(created_at) AS first", matching!());
        let mut buckets = Vec::new();
        let mut from = q.from;
        loop {
            let next = self.rows(NEXT, query_args(q, from, q.to)).await?;
            let first = next.first().map(|r| r.get("first")).transpose()?.flatten();
            let Some(UnixMillis(first)) = first else {
                return Ok(buckets);
            };
            let end = UnixMillis((first.div_euclid(DAY_MS) + 1) * DAY_MS);
            let args = query_args(q, UnixMillis(first), end.min(q.to));
            let mut bucket: UsageBucket = self.one(buckets!("''"), args).await?;
            bucket.bucket = utc_date(UnixMillis(first));
            buckets.push(bucket);
            from = end;
        }
    }
}

#[async_trait]
impl UsageRepo for SqlRepos {
    async fn insert_batch(&self, events: Vec<NewUsageEvent>) -> Result<()> {
        let mut tx = self.begin().await?;
        for e in events {
            tx.execute(
                "INSERT INTO usage_events (id, request_id, user_id, api_key_id, model_id, model_name,
                    requested_model, endpoint, stream, priority, status, error_code, prompt_tokens,
                    completion_tokens, cached_tokens, queue_ms, ttft_ms, duration_ms, created_at,
                    org_id, team_id)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                    $18, $19, $20, $21)",
                args![
                    e.id,
                    e.request_id.to_string(),
                    e.user_id,
                    e.api_key_id,
                    e.model_id,
                    e.model_name,
                    e.requested_model,
                    text(&e.endpoint),
                    e.stream,
                    text(&e.priority),
                    text(&e.status),
                    e.error_code.map(ErrorCode::as_str),
                    e.prompt_tokens,
                    e.completion_tokens,
                    e.cached_tokens,
                    e.queue_ms,
                    e.ttft_ms,
                    e.duration_ms,
                    e.created_at,
                    e.org_id,
                    e.team_id,
                ],
            )
            .await?;
        }
        tx.commit().await
    }

    async fn tokens_since(&self, user_id: Uuid, since: UnixMillis) -> Result<TokenTotals> {
        let sql = "SELECT CAST(COALESCE(SUM(prompt_tokens), 0) AS BIGINT) AS prompt,
                CAST(COALESCE(SUM(completion_tokens), 0) AS BIGINT) AS completion
            FROM usage_events WHERE user_id = $1 AND created_at >= $2";
        let rows = self.rows(sql, args![user_id, since]).await?;
        let row = rows.first().ok_or(RepoError::NotFound)?;
        let (prompt_tokens, completion_tokens) = (row.get("prompt")?, row.get("completion")?);
        Ok(TokenTotals {
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens + completion_tokens,
        })
    }

    async fn aggregate(&self, q: UsageQuery) -> Result<Vec<UsageBucket>> {
        let sql = match q.group_by {
            UsageGroupBy::Day => return self.by_day(&q).await,
            UsageGroupBy::User => concat!(buckets!("user_id"), "GROUP BY user_id"),
            UsageGroupBy::Model => concat!(buckets!("model_name"), "GROUP BY model_name"),
            UsageGroupBy::ApiKey => {
                concat!(buckets!("COALESCE(api_key_id, '')"), "GROUP BY api_key_id")
            }
            UsageGroupBy::Org => concat!(buckets!("COALESCE(org_id, '')"), "GROUP BY org_id"),
            UsageGroupBy::Team => concat!(buckets!("COALESCE(team_id, '')"), "GROUP BY team_id"),
        };
        let mut rows: Vec<UsageBucket> = self.all(sql, query_args(&q, q.from, q.to)).await?;
        rows.sort_by(|a, b| a.bucket.cmp(&b.bucket)); // text order differs between the engines
        Ok(rows)
    }

    async fn events(&self, q: UsageQuery, req: PageReq) -> Result<Page<UsageEventRow>> {
        const SQL: &str = concat!(
            "SELECT *",
            matching!(),
            "AND ($8 IS NULL OR id < $8) ORDER BY id DESC LIMIT $9"
        );
        let mut args = query_args(&q, q.from, q.to);
        args.extend(args![req.after, limit(req)]);
        Ok(page(self.all(SQL, args).await?, req))
    }

    async fn totals_since(&self, since: UnixMillis) -> Result<(u64, u64)> {
        let sql = "SELECT COUNT(*) AS requests,
                CAST(COALESCE(SUM(prompt_tokens + completion_tokens), 0) AS BIGINT) AS tokens
            FROM usage_events WHERE created_at >= $1";
        let rows = self.rows(sql, args![since]).await?;
        let row = rows.first().ok_or(RepoError::NotFound)?;
        Ok((row.get("requests")?, row.get("tokens")?))
    }

    async fn delete_before(&self, before: UnixMillis) -> Result<u64> {
        self.execute(
            "DELETE FROM usage_events WHERE created_at < $1",
            args![before],
        )
        .await
    }
}
