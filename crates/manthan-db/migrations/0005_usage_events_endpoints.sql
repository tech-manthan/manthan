-- usage_events: new endpoints (rerank, audio transcription, the Responses and Anthropic Messages
-- APIs, the web chat) and the org and team a request was made in, for per-org quotas and the
-- usage dashboards (docs/specs/db-schema.md § usage_events).
--
-- A CHECK cannot be changed in place on SQLite, and Postgres names the old one itself, so the
-- table is rebuilt: new table, copy, drop, rename, indexes again. No table refers to
-- usage_events, so nothing else changes. Same portability rules as 0001_init.sql.
CREATE TABLE usage_events_next (
    id                  TEXT    NOT NULL PRIMARY KEY,
    request_id          TEXT    NOT NULL,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    api_key_id          TEXT    REFERENCES api_keys (id) ON DELETE SET NULL,
    model_id            TEXT    REFERENCES models (id) ON DELETE SET NULL,
    model_name          TEXT    NOT NULL,
    requested_model     TEXT    NOT NULL,
    endpoint            TEXT    NOT NULL CHECK (endpoint IN
                        ('chat', 'completions', 'embeddings', 'rerank', 'transcriptions',
                         'responses', 'messages', 'web_chat')),
    stream              BOOLEAN NOT NULL,
    priority            TEXT    NOT NULL CHECK (priority IN ('interactive', 'agent', 'batch')),
    status              TEXT    NOT NULL CHECK (status IN ('ok', 'error', 'cancelled', 'rejected')),
    error_code          TEXT,
    prompt_tokens       BIGINT  NOT NULL DEFAULT 0,
    completion_tokens   BIGINT  NOT NULL DEFAULT 0,
    cached_tokens       BIGINT  NOT NULL DEFAULT 0,
    queue_ms            BIGINT  NOT NULL DEFAULT 0,
    ttft_ms             BIGINT,
    duration_ms         BIGINT  NOT NULL DEFAULT 0,
    created_at          BIGINT  NOT NULL,
    org_id              TEXT    REFERENCES organizations (id) ON DELETE SET NULL,
    team_id             TEXT    REFERENCES teams (id) ON DELETE SET NULL,
    CHECK (id <> ''),
    CHECK (stream IN (TRUE, FALSE)),
    CHECK (prompt_tokens BETWEEN 0 AND 4294967295),
    CHECK (completion_tokens BETWEEN 0 AND 4294967295),
    CHECK (cached_tokens BETWEEN 0 AND 4294967295),
    CHECK (queue_ms BETWEEN 0 AND 4294967295),
    CHECK (ttft_ms IS NULL OR ttft_ms BETWEEN 0 AND 4294967295),
    CHECK (duration_ms BETWEEN 0 AND 4294967295),
    CHECK (created_at BETWEEN 0 AND 253402300799999)
);

INSERT INTO usage_events_next (id, request_id, user_id, api_key_id, model_id, model_name,
                               requested_model, endpoint, stream, priority, status, error_code,
                               prompt_tokens, completion_tokens, cached_tokens, queue_ms, ttft_ms,
                               duration_ms, created_at)
SELECT id, request_id, user_id, api_key_id, model_id, model_name, requested_model, endpoint,
       stream, priority, status, error_code, prompt_tokens, completion_tokens, cached_tokens,
       queue_ms, ttft_ms, duration_ms, created_at
FROM usage_events;

DROP TABLE usage_events;
ALTER TABLE usage_events_next RENAME TO usage_events;

CREATE INDEX usage_events_user_idx ON usage_events (user_id, created_at);
CREATE INDEX usage_events_key_idx ON usage_events (api_key_id, created_at);
CREATE INDEX usage_events_model_idx ON usage_events (model_name, created_at);
CREATE INDEX usage_events_created_idx ON usage_events (created_at);
CREATE INDEX usage_events_org_idx ON usage_events (org_id, created_at);
CREATE INDEX usage_events_team_idx ON usage_events (team_id, created_at);
