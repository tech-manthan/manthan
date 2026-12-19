-- Manthan Server: initial schema (Phase 0.C contract; see docs/specs/db-schema.md).
--
-- PORTABILITY RULES (ADR-0005): this one file must apply unchanged on SQLite (>= 3.35) and
-- Postgres (>= 14). Therefore:
--   * ids are TEXT: canonical lowercase hyphenated UUIDv7 strings (36 chars, ADR-0006).
--   * timestamps are BIGINT: Unix epoch MILLISECONDS, UTC. Columns end in `_at`. No DB defaults
--     for time; the application sets them through the `Clock` trait.
--   * booleans are BOOLEAN with TRUE/FALSE literals (SQLite stores 0/1; sqlx decodes both).
--   * JSON is TEXT holding a JSON document (no jsonb / json1 operators in queries).
--   * secrets are never stored; only lowercase hex SHA-256 digests (64 chars) or PHC strings.
--   * no AUTOINCREMENT/SERIAL, no COLLATE NOCASE/citext, no ON CONFLICT in DDL, no triggers.
--   * enumerations are TEXT with CHECK constraints.
--   * partial indexes (`WHERE ...`) are used; both engines support them.
--   * SQLite needs `PRAGMA foreign_keys = ON` per connection (sqlx's SQLite driver enables it
--     by default).

-- ---------------------------------------------------------------------------------------------
-- plans: quota bundles assigned to users.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE plans (
    id                  TEXT    NOT NULL PRIMARY KEY,
    name                TEXT    NOT NULL,               -- slug, e.g. 'free'; referenced by flags
    display_name        TEXT    NOT NULL,
    description         TEXT    NOT NULL DEFAULT '',
    rpm                 INTEGER NOT NULL,               -- requests per minute per user
    tokens_per_day      BIGINT  NOT NULL,               -- prompt + completion tokens, UTC day
    concurrent_streams  INTEGER NOT NULL,               -- in-flight requests per user
    max_context         INTEGER NOT NULL,               -- prompt + max_tokens cap, tokens
    max_output_tokens   INTEGER NOT NULL,               -- default and cap for max_tokens
    allowed_models      TEXT    NOT NULL DEFAULT '["*"]', -- JSON array of model names; "*" = all
    priority_max        TEXT    NOT NULL DEFAULT 'interactive'
                        CHECK (priority_max IN ('interactive', 'agent', 'batch')),
    builtin             BOOLEAN NOT NULL DEFAULT FALSE, -- seeded plans cannot be deleted
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    deleted_at          BIGINT,
    CHECK (rpm >= 0 AND tokens_per_day >= 0 AND concurrent_streams >= 0
           AND max_context > 0 AND max_output_tokens > 0)
);
CREATE UNIQUE INDEX plans_name_uq ON plans (name) WHERE deleted_at IS NULL;

-- ---------------------------------------------------------------------------------------------
-- users
-- ---------------------------------------------------------------------------------------------
CREATE TABLE users (
    id                  TEXT    NOT NULL PRIMARY KEY,
    email               TEXT    NOT NULL,               -- as entered (display)
    email_normalized    TEXT    NOT NULL,               -- trimmed + lowercased; uniqueness key
    display_name        TEXT    NOT NULL DEFAULT '',
    role                TEXT    NOT NULL CHECK (role IN ('admin', 'member')),
    plan_id             TEXT    NOT NULL REFERENCES plans (id),
    status              TEXT    NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    signup_source       TEXT    NOT NULL
                        CHECK (signup_source IN ('open', 'invite', 'waitlist', 'admin', 'cli')),
    invited_by          TEXT    REFERENCES users (id) ON DELETE SET NULL,
    email_verified_at   BIGINT,
    last_login_at       BIGINT,
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    deleted_at          BIGINT                          -- soft delete; row kept for audit/usage
);
CREATE UNIQUE INDEX users_email_uq ON users (email_normalized) WHERE deleted_at IS NULL;
CREATE INDEX users_plan_idx ON users (plan_id);
CREATE INDEX users_created_idx ON users (created_at);

-- ---------------------------------------------------------------------------------------------
-- credentials_password: one Argon2id PHC string per user (ADR-0008).
-- ---------------------------------------------------------------------------------------------
CREATE TABLE credentials_password (
    user_id             TEXT    NOT NULL PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    password_hash       TEXT    NOT NULL,               -- '$argon2id$v=19$m=...,t=...,p=...$...'
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL
);

-- ---------------------------------------------------------------------------------------------
-- sessions: one row per opaque refresh token (ADR-0007). Rotation creates a new row in the same
-- family and sets `rotated_at` on the old one. Presenting a rotated token = reuse -> the whole
-- family is revoked.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE sessions (
    id                  TEXT    NOT NULL PRIMARY KEY,
    family_id           TEXT    NOT NULL,               -- id of the first row of the chain
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    token_hash          TEXT    NOT NULL CHECK (length(token_hash) = 64),
    parent_id           TEXT    REFERENCES sessions (id) ON DELETE SET NULL,
    client_kind         TEXT    NOT NULL CHECK (client_kind IN ('browser', 'cli', 'device')),
    user_agent          TEXT    NOT NULL DEFAULT '',
    ip                  TEXT    NOT NULL DEFAULT '',
    created_at          BIGINT  NOT NULL,
    expires_at          BIGINT  NOT NULL,               -- idle: last rotation + refresh_idle_ttl
    family_expires_at   BIGINT  NOT NULL,               -- absolute: family start + refresh_max_lifetime
    last_used_at        BIGINT,
    rotated_at          BIGINT,                         -- set when exchanged for a new token
    revoked_at          BIGINT,
    revoked_reason      TEXT    CHECK (revoked_reason IS NULL OR revoked_reason IN
                        ('logout', 'reuse_detected', 'password_changed', 'admin', 'user_disabled',
                         'expired'))
);
CREATE UNIQUE INDEX sessions_token_hash_uq ON sessions (token_hash);
CREATE INDEX sessions_family_idx ON sessions (family_id);
CREATE INDEX sessions_user_idx ON sessions (user_id, revoked_at);
CREATE INDEX sessions_expires_idx ON sessions (expires_at);

-- ---------------------------------------------------------------------------------------------
-- api_keys: 'mk_live_' + base62(32 random bytes) (~43 chars). Stored: SHA-256 of the full key +
-- lookup prefix (first 12 chars after 'mk_live_'). The full key is shown once (ADR-0007).
-- ---------------------------------------------------------------------------------------------
CREATE TABLE api_keys (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name                TEXT    NOT NULL,
    prefix              TEXT    NOT NULL CHECK (length(prefix) = 12),
    key_hash            TEXT    NOT NULL CHECK (length(key_hash) = 64),
    scopes              TEXT    NOT NULL DEFAULT '["inference","flags:read","me:read"]', -- JSON
    priority            TEXT    NOT NULL DEFAULT 'interactive'
                        CHECK (priority IN ('interactive', 'agent', 'batch')),
    created_at          BIGINT  NOT NULL,
    expires_at          BIGINT,                         -- NULL = never
    last_used_at        BIGINT,                         -- updated at most once per minute
    last_used_ip        TEXT,
    revoked_at          BIGINT
);
CREATE UNIQUE INDEX api_keys_prefix_uq ON api_keys (prefix);
CREATE UNIQUE INDEX api_keys_hash_uq ON api_keys (key_hash);
CREATE INDEX api_keys_user_idx ON api_keys (user_id, revoked_at);

-- ---------------------------------------------------------------------------------------------
-- invites: code = 'mki_' + 26 base62 chars (>= 128 bits); only its SHA-256 is stored.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE invites (
    id                  TEXT    NOT NULL PRIMARY KEY,
    code_hash           TEXT    NOT NULL CHECK (length(code_hash) = 64),
    code_hint           TEXT    NOT NULL,               -- first 4 chars of the random part
    created_by          TEXT    REFERENCES users (id) ON DELETE SET NULL, -- NULL = system/CLI
    role                TEXT    NOT NULL CHECK (role IN ('admin', 'member')),
    plan_id             TEXT    NOT NULL REFERENCES plans (id),
    max_uses            INTEGER NOT NULL CHECK (max_uses >= 1),
    uses_count          INTEGER NOT NULL DEFAULT 0 CHECK (uses_count >= 0),
    email_lock          TEXT,                           -- normalized email, or NULL
    note                TEXT    NOT NULL DEFAULT '',
    source              TEXT    NOT NULL DEFAULT 'admin'
                        CHECK (source IN ('admin', 'member', 'cli', 'waitlist')),
    created_at          BIGINT  NOT NULL,
    expires_at          BIGINT  NOT NULL,
    revoked_at          BIGINT,
    CHECK (uses_count <= max_uses)
);
CREATE UNIQUE INDEX invites_code_hash_uq ON invites (code_hash);
CREATE INDEX invites_created_by_idx ON invites (created_by, created_at);
CREATE INDEX invites_expires_idx ON invites (expires_at);

CREATE TABLE invite_redemptions (
    id                  TEXT    NOT NULL PRIMARY KEY,
    invite_id           TEXT    NOT NULL REFERENCES invites (id) ON DELETE CASCADE,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    ip                  TEXT    NOT NULL DEFAULT '',
    redeemed_at         BIGINT  NOT NULL
);
CREATE UNIQUE INDEX invite_redemptions_uq ON invite_redemptions (invite_id, user_id);
CREATE INDEX invite_redemptions_user_idx ON invite_redemptions (user_id);

-- ---------------------------------------------------------------------------------------------
-- waitlist: people asking for access. Approval creates a single-use, email-locked invite.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE waitlist (
    id                  TEXT    NOT NULL PRIMARY KEY,
    email               TEXT    NOT NULL,
    email_normalized    TEXT    NOT NULL,
    display_name        TEXT    NOT NULL DEFAULT '',
    message             TEXT    NOT NULL DEFAULT '',    -- free text from the requester (<= 1000)
    status              TEXT    NOT NULL DEFAULT 'pending'
                        CHECK (status IN ('pending', 'approved', 'denied')),
    ip                  TEXT    NOT NULL DEFAULT '',
    created_at          BIGINT  NOT NULL,
    decided_at          BIGINT,
    decided_by          TEXT    REFERENCES users (id) ON DELETE SET NULL,
    decision_note       TEXT    NOT NULL DEFAULT '',
    invite_id           TEXT    REFERENCES invites (id) ON DELETE SET NULL
);
CREATE UNIQUE INDEX waitlist_pending_email_uq ON waitlist (email_normalized)
    WHERE status = 'pending';
CREATE INDEX waitlist_status_idx ON waitlist (status, created_at);

-- ---------------------------------------------------------------------------------------------
-- models: registry entries. source='config' rows are upserted from manthan.toml at startup and
-- are read-only through the admin API; source='admin' rows are created via /admin/models.
-- Runtime toggles (enabled, plans, load_mode, idle_unload, max_context) are FLAGS
-- (`models.<name>.*`); the columns below are the default layer for those flags.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE models (
    id                  TEXT    NOT NULL PRIMARY KEY,
    name                TEXT    NOT NULL,               -- OpenAI-visible id, ^[a-z0-9][a-z0-9._-]{0,63}$
    display_name        TEXT    NOT NULL DEFAULT '',
    source              TEXT    NOT NULL CHECK (source IN ('config', 'admin')),
    backend             TEXT    NOT NULL CHECK (backend IN ('llama_server', 'openai_compat', 'mock')),
    capabilities        TEXT    NOT NULL DEFAULT '["chat","completions"]', -- JSON: chat|completions|embeddings|tools|vision|json_schema
    path                TEXT,                           -- GGUF path relative to backends.models_dir
    sha256              TEXT    CHECK (sha256 IS NULL OR length(sha256) = 64),
    mmproj_path         TEXT,
    mmproj_sha256       TEXT    CHECK (mmproj_sha256 IS NULL OR length(mmproj_sha256) = 64),
    url                 TEXT,                           -- openai_compat base URL
    settings            TEXT    NOT NULL DEFAULT '{}',  -- JSON: parallel, gpu_layers, jinja, pooling, cache types, extra_args...
    ctx_size            INTEGER NOT NULL,
    max_context         INTEGER NOT NULL,
    max_output_tokens   INTEGER NOT NULL,
    load_mode           TEXT    NOT NULL DEFAULT 'on_demand' CHECK (load_mode IN ('always', 'on_demand')),
    idle_unload_ms      BIGINT  NOT NULL DEFAULT 600000,
    memory_estimate_mb  INTEGER NOT NULL DEFAULT 0,
    allowed_plans       TEXT    NOT NULL DEFAULT '["*"]', -- JSON array of plan names
    enabled             BOOLEAN NOT NULL DEFAULT TRUE,
    owned_by            TEXT    NOT NULL DEFAULT 'manthan',
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    deleted_at          BIGINT
);
CREATE UNIQUE INDEX models_name_uq ON models (name) WHERE deleted_at IS NULL;

CREATE TABLE model_aliases (
    id                  TEXT    NOT NULL PRIMARY KEY,
    alias               TEXT    NOT NULL,               -- e.g. 'manthan-fast'
    model_id            TEXT    NOT NULL REFERENCES models (id) ON DELETE CASCADE,
    source              TEXT    NOT NULL CHECK (source IN ('config', 'admin')),
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL
);
CREATE UNIQUE INDEX model_aliases_alias_uq ON model_aliases (alias);
CREATE INDEX model_aliases_model_idx ON model_aliases (model_id);

-- ---------------------------------------------------------------------------------------------
-- flag_overrides: layer 4 (runtime override, global). One row per flag key at most.
-- flag_rules: layer 5 (targeting). History of both lives in audit_log (old -> new).
-- ---------------------------------------------------------------------------------------------
CREATE TABLE flag_overrides (
    id                  TEXT    NOT NULL PRIMARY KEY,
    flag_key            TEXT    NOT NULL,
    value_json          TEXT    NOT NULL,               -- JSON value matching the flag's type
    note                TEXT    NOT NULL DEFAULT '',
    updated_by          TEXT    REFERENCES users (id) ON DELETE SET NULL,
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL
);
CREATE UNIQUE INDEX flag_overrides_key_uq ON flag_overrides (flag_key);

CREATE TABLE flag_rules (
    id                  TEXT    NOT NULL PRIMARY KEY,
    flag_key            TEXT    NOT NULL,
    priority            INTEGER NOT NULL DEFAULT 100,   -- lower runs first; first match wins
    match_json          TEXT    NOT NULL,               -- JSON condition, see docs/specs/flags.md
    value_json          TEXT    NOT NULL,
    enabled             BOOLEAN NOT NULL DEFAULT TRUE,
    description         TEXT    NOT NULL DEFAULT '',
    created_by          TEXT    REFERENCES users (id) ON DELETE SET NULL,
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL
);
CREATE INDEX flag_rules_key_idx ON flag_rules (flag_key, priority);

-- ---------------------------------------------------------------------------------------------
-- usage_events: one row per model request (written in batches). Append-only.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE usage_events (
    id                  TEXT    NOT NULL PRIMARY KEY,
    request_id          TEXT    NOT NULL,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    api_key_id          TEXT    REFERENCES api_keys (id) ON DELETE SET NULL,
    model_id            TEXT    REFERENCES models (id) ON DELETE SET NULL,
    model_name          TEXT    NOT NULL,               -- resolved model name (kept if model deleted)
    requested_model     TEXT    NOT NULL,               -- what the client sent (alias or name)
    endpoint            TEXT    NOT NULL CHECK (endpoint IN ('chat', 'completions', 'embeddings')),
    stream              BOOLEAN NOT NULL,
    priority            TEXT    NOT NULL CHECK (priority IN ('interactive', 'agent', 'batch')),
    status              TEXT    NOT NULL CHECK (status IN ('ok', 'error', 'cancelled', 'rejected')),
    error_code          TEXT,                           -- errors.md code when status != 'ok'
    prompt_tokens       INTEGER NOT NULL DEFAULT 0,
    completion_tokens   INTEGER NOT NULL DEFAULT 0,
    cached_tokens       INTEGER NOT NULL DEFAULT 0,
    queue_ms            INTEGER NOT NULL DEFAULT 0,
    ttft_ms             INTEGER,
    duration_ms         INTEGER NOT NULL DEFAULT 0,
    created_at          BIGINT  NOT NULL                -- request arrival time
);
CREATE INDEX usage_events_user_idx ON usage_events (user_id, created_at);
CREATE INDEX usage_events_key_idx ON usage_events (api_key_id, created_at);
CREATE INDEX usage_events_model_idx ON usage_events (model_name, created_at);
CREATE INDEX usage_events_created_idx ON usage_events (created_at);

-- ---------------------------------------------------------------------------------------------
-- audit_log: append-only. No FKs on purpose: entries must survive deletion of what they name.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE audit_log (
    id                  TEXT    NOT NULL PRIMARY KEY,
    occurred_at         BIGINT  NOT NULL,
    actor_kind          TEXT    NOT NULL CHECK (actor_kind IN ('user', 'api_key', 'system', 'cli', 'anonymous')),
    actor_user_id       TEXT,
    actor_api_key_id    TEXT,
    action              TEXT    NOT NULL,               -- dotted verb, e.g. 'flag.override.set'
    target_kind         TEXT    NOT NULL DEFAULT '',    -- 'user' | 'invite' | 'flag' | ...
    target_id           TEXT    NOT NULL DEFAULT '',    -- public id or flag key
    outcome             TEXT    NOT NULL CHECK (outcome IN ('success', 'failure')),
    ip                  TEXT    NOT NULL DEFAULT '',
    user_agent          TEXT    NOT NULL DEFAULT '',
    request_id          TEXT    NOT NULL DEFAULT '',
    details             TEXT    NOT NULL DEFAULT '{}'   -- JSON (old/new values; never secrets)
);
CREATE INDEX audit_log_occurred_idx ON audit_log (occurred_at);
CREATE INDEX audit_log_actor_idx ON audit_log (actor_user_id, occurred_at);
CREATE INDEX audit_log_target_idx ON audit_log (target_kind, target_id, occurred_at);
CREATE INDEX audit_log_action_idx ON audit_log (action, occurred_at);

-- ---------------------------------------------------------------------------------------------
-- email_tokens: single-use, expiring tokens for email verification and password reset.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE email_tokens (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    purpose             TEXT    NOT NULL CHECK (purpose IN ('verify_email', 'password_reset')),
    token_hash          TEXT    NOT NULL CHECK (length(token_hash) = 64),
    email               TEXT    NOT NULL,               -- address the link was sent to
    created_at          BIGINT  NOT NULL,
    expires_at          BIGINT  NOT NULL,
    used_at             BIGINT
);
CREATE UNIQUE INDEX email_tokens_hash_uq ON email_tokens (token_hash);
CREATE INDEX email_tokens_user_idx ON email_tokens (user_id, purpose);

-- ---------------------------------------------------------------------------------------------
-- device_codes: OAuth 2.0 Device Authorization Grant (RFC 8628) for the CLI.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE device_codes (
    id                  TEXT    NOT NULL PRIMARY KEY,
    device_code_hash    TEXT    NOT NULL CHECK (length(device_code_hash) = 64),
    user_code           TEXT    NOT NULL,               -- 8 chars, BCDFGHJKLMNPQRSTVWXZ, no dash
    client_id           TEXT    NOT NULL,               -- e.g. 'manthan-cli'
    scopes              TEXT    NOT NULL DEFAULT '[]',  -- JSON array
    status              TEXT    NOT NULL DEFAULT 'pending'
                        CHECK (status IN ('pending', 'approved', 'denied', 'consumed', 'expired')),
    user_id             TEXT    REFERENCES users (id) ON DELETE CASCADE, -- set on approve/deny
    interval_secs       INTEGER NOT NULL,
    ip                  TEXT    NOT NULL DEFAULT '',
    created_at          BIGINT  NOT NULL,
    expires_at          BIGINT  NOT NULL,
    decided_at          BIGINT,
    last_polled_at      BIGINT
);
CREATE UNIQUE INDEX device_codes_hash_uq ON device_codes (device_code_hash);
CREATE UNIQUE INDEX device_codes_user_code_pending_uq ON device_codes (user_code)
    WHERE status = 'pending';
CREATE INDEX device_codes_expires_idx ON device_codes (expires_at);
CREATE INDEX device_codes_ip_idx ON device_codes (ip, status);   -- auth.device_flow.max_pending_per_ip

-- ---------------------------------------------------------------------------------------------
-- Seed data: the three built-in plans named by flags `plans.open_signup` / `plans.invited`.
-- Fixed UUIDv7 ids (timestamp 2026-12-19T00:00:00Z) so every install has the same ids.
-- ---------------------------------------------------------------------------------------------
INSERT INTO plans (id, name, display_name, description, rpm, tokens_per_day, concurrent_streams,
                   max_context, max_output_tokens, allowed_models, priority_max, builtin,
                   created_at, updated_at)
VALUES
    ('01a28b99-2800-7000-8000-000000000001', 'free', 'Free', 'Open sign-up default',
     10, 50000, 1, 8192, 1024, '["*"]', 'interactive', TRUE, 1797638400000, 1797638400000),
    ('01a28b99-2800-7000-8000-000000000002', 'member', 'Member', 'Invited users default',
     30, 300000, 2, 16384, 4096, '["*"]', 'interactive', TRUE, 1797638400000, 1797638400000),
    ('01a28b99-2800-7000-8000-000000000003', 'admin', 'Admin', 'Operators',
     120, 2000000, 4, 32768, 8192, '["*"]', 'interactive', TRUE, 1797638400000, 1797638400000);
