-- usage_rejections: refused requests (status 'rejected': rate limits, full queues, quotas,
-- oversized prompts) counted per minute instead of one usage_events row each
-- (docs/specs/db-schema.md § usage_rejections). A flood of refusals used to write millions of rows
-- an hour. One row per bucket: who, which key, org and team, which model, which error, which
-- minute. The server adds to a bucket's row (upsert on the id, which is derived from the bucket),
-- so a bucket stays one row however many writes or replicas count it.
--
-- user_id NULL is the "other" bucket: when one write would hold too many distinct buckets, the
-- rest are counted per model, error and minute only. The readers of usage_events add these counts
-- in, so totals stay exact. Pruned with usage_events (privacy.usage_retention_days).
-- Same portability rules as 0001_init.sql.
CREATE TABLE usage_rejections (
    id                  TEXT    NOT NULL PRIMARY KEY,
    created_at          BIGINT  NOT NULL,               -- start of the minute (UTC, ms)
    user_id             TEXT    REFERENCES users (id) ON DELETE RESTRICT,
    api_key_id          TEXT    REFERENCES api_keys (id) ON DELETE SET NULL,
    org_id              TEXT    REFERENCES organizations (id) ON DELETE SET NULL,
    team_id             TEXT    REFERENCES teams (id) ON DELETE SET NULL,
    model_name          TEXT    NOT NULL,
    error_code          TEXT,                           -- errors.md code
    requests            BIGINT  NOT NULL,
    CHECK (id <> ''),
    CHECK (requests BETWEEN 1 AND 9007199254740991),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (created_at % 60000 = 0)
);
CREATE INDEX usage_rejections_created_idx ON usage_rejections (created_at);
CREATE INDEX usage_rejections_user_idx ON usage_rejections (user_id, created_at);
CREATE INDEX usage_rejections_org_idx ON usage_rejections (org_id, created_at);
