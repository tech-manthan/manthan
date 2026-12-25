-- Organisations and teams, sign-in methods, chat history, files, cluster state and abuse reports
-- (docs/specs/db-schema.md and docs/specs/server-v1.md).
--
-- The portability rules of 0001_init.sql apply unchanged: this one file applies on SQLite and
-- Postgres. TEXT ids (UUIDv7), BIGINT Unix milliseconds with an upper-bounded CHECK, BOOLEAN with
-- IN (TRUE, FALSE), JSON as TEXT, enumerations as TEXT + CHECK, secrets only as SHA-256 hex or as
-- sealed text (`*_sealed`: the output of the server's secret sealer, never the plain secret).
-- Every table is new except `plans` and `api_keys`, which gain nullable or defaulted columns
-- (ALTER TABLE ... ADD COLUMN works the same on both engines).

-- ---------------------------------------------------------------------------------------------
-- organizations: tenants. A user may belong to several; resources made inside an organisation
-- carry its id and are visible only to its members (ADR-0020).
-- ---------------------------------------------------------------------------------------------
CREATE TABLE organizations (
    id                      TEXT    NOT NULL PRIMARY KEY,
    slug                    TEXT    NOT NULL,           -- lowercase, unique among live orgs
    display_name            TEXT    NOT NULL,
    plan_id                 TEXT    REFERENCES plans (id), -- NULL: members keep their own plan
    require_mfa             BOOLEAN NOT NULL DEFAULT FALSE,
    budget_tokens_per_month BIGINT,                     -- NULL: no budget
    budget_alert_percent    INTEGER NOT NULL DEFAULT 80,
    budget_alerted_at       BIGINT,                     -- last alert in the current month
    settings                TEXT    NOT NULL DEFAULT '{}', -- JSON object
    created_by              TEXT    REFERENCES users (id) ON DELETE SET NULL,
    created_at              BIGINT  NOT NULL,
    updated_at              BIGINT  NOT NULL,
    deleted_at              BIGINT,
    CHECK (id <> ''),
    CHECK (slug <> '' AND slug = lower(slug)),
    CHECK (display_name <> ''),
    CHECK (require_mfa IN (TRUE, FALSE)),
    CHECK (budget_tokens_per_month IS NULL OR budget_tokens_per_month BETWEEN 0 AND 1000000000000000),
    CHECK (budget_alert_percent BETWEEN 1 AND 100),
    CHECK (budget_alerted_at IS NULL OR budget_alerted_at BETWEEN 0 AND 253402300799999),
    CHECK (substr(settings, 1, 1) = '{' AND substr(settings, length(settings), 1) = '}'),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999),
    CHECK (deleted_at IS NULL OR deleted_at BETWEEN 0 AND 253402300799999)
);
CREATE UNIQUE INDEX organizations_slug_uq ON organizations (slug) WHERE deleted_at IS NULL;

-- ---------------------------------------------------------------------------------------------
-- org_memberships: one row per (org, user) with the org role. The UNIQUE pair is the target of
-- the team_memberships foreign key, so leaving an org also leaves its teams.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE org_memberships (
    id                  TEXT    NOT NULL PRIMARY KEY,
    org_id              TEXT    NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    role                TEXT    NOT NULL CHECK (role IN ('owner', 'admin', 'member', 'viewer')),
    source              TEXT    NOT NULL DEFAULT 'manual'
                        CHECK (source IN ('manual', 'invite', 'sso', 'scim')),
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    CHECK (id <> ''),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999),
    UNIQUE (org_id, user_id)
);
CREATE INDEX org_memberships_user_idx ON org_memberships (user_id);

-- ---------------------------------------------------------------------------------------------
-- teams: groups inside an org (SCIM groups map here).
-- ---------------------------------------------------------------------------------------------
CREATE TABLE teams (
    id                  TEXT    NOT NULL PRIMARY KEY,
    org_id              TEXT    NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    slug                TEXT    NOT NULL,
    display_name        TEXT    NOT NULL,
    description         TEXT    NOT NULL DEFAULT '',
    external_id         TEXT,                           -- SCIM externalId, when provisioned
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    deleted_at          BIGINT,
    CHECK (id <> ''),
    CHECK (slug <> '' AND slug = lower(slug)),
    CHECK (display_name <> ''),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999),
    CHECK (deleted_at IS NULL OR deleted_at BETWEEN 0 AND 253402300799999),
    UNIQUE (id, org_id)
);
CREATE UNIQUE INDEX teams_slug_uq ON teams (org_id, slug) WHERE deleted_at IS NULL;

CREATE TABLE team_memberships (
    team_id             TEXT    NOT NULL,
    org_id              TEXT    NOT NULL,
    user_id             TEXT    NOT NULL,
    source              TEXT    NOT NULL DEFAULT 'manual'
                        CHECK (source IN ('manual', 'sso', 'scim')),
    created_at          BIGINT  NOT NULL,
    PRIMARY KEY (team_id, user_id),
    -- The team is in the org, and the user is a member of that same org.
    FOREIGN KEY (team_id, org_id) REFERENCES teams (id, org_id) ON DELETE CASCADE,
    FOREIGN KEY (org_id, user_id) REFERENCES org_memberships (org_id, user_id) ON DELETE CASCADE,
    CHECK (created_at BETWEEN 0 AND 253402300799999)
);
CREATE INDEX team_memberships_user_idx ON team_memberships (user_id);

-- ---------------------------------------------------------------------------------------------
-- scim_tokens: bearer tokens of an org's SCIM 2.0 client ('mks_' + base62). Only the hash.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE scim_tokens (
    id                  TEXT    NOT NULL PRIMARY KEY,
    org_id              TEXT    NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    name                TEXT    NOT NULL,
    prefix              TEXT    NOT NULL CHECK (length(prefix) = 12),
    token_hash          TEXT    NOT NULL,
    created_by          TEXT    REFERENCES users (id) ON DELETE SET NULL,
    created_at          BIGINT  NOT NULL,
    last_used_at        BIGINT,
    revoked_at          BIGINT,
    CHECK (id <> ''),
    CHECK (length(token_hash) = 64 AND ltrim(token_hash, '0123456789abcdef') = ''),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (last_used_at IS NULL OR last_used_at BETWEEN 0 AND 253402300799999),
    CHECK (revoked_at IS NULL OR revoked_at BETWEEN 0 AND 253402300799999)
);
CREATE UNIQUE INDEX scim_tokens_prefix_uq ON scim_tokens (prefix);
CREATE UNIQUE INDEX scim_tokens_hash_uq ON scim_tokens (token_hash);
CREATE INDEX scim_tokens_org_idx ON scim_tokens (org_id);

-- ---------------------------------------------------------------------------------------------
-- plans: a monthly token quota next to the daily one (0 = no monthly cap).
-- api_keys: the org a key acts in (NULL = the owner's personal context).
-- ---------------------------------------------------------------------------------------------
ALTER TABLE plans ADD COLUMN tokens_per_month BIGINT NOT NULL DEFAULT 0
    CHECK (tokens_per_month BETWEEN 0 AND 1000000000000000);
ALTER TABLE api_keys ADD COLUMN org_id TEXT REFERENCES organizations (id) ON DELETE CASCADE;
CREATE INDEX api_keys_org_idx ON api_keys (org_id);

-- ---------------------------------------------------------------------------------------------
-- identity_providers: social, OIDC, SAML and LDAP sign-in. `source = 'config'` rows are upserted
-- from manthan.toml at start (their secret comes from config); `admin` rows are made in the admin
-- UI and keep their secret sealed in `secret_sealed`. `org_id` set = an org's own SSO.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE identity_providers (
    id                  TEXT    NOT NULL PRIMARY KEY,
    slug                TEXT    NOT NULL,               -- used in /auth/sso/{slug}/...
    kind                TEXT    NOT NULL CHECK (kind IN ('oidc', 'oauth', 'saml', 'ldap')),
    preset              TEXT    CHECK (preset IS NULL OR preset IN
                        ('google', 'github', 'microsoft', 'apple', 'gitlab', 'keycloak', 'zitadel',
                         'authentik', 'entra')),
    display_name        TEXT    NOT NULL,
    org_id              TEXT    REFERENCES organizations (id) ON DELETE CASCADE,
    source              TEXT    NOT NULL CHECK (source IN ('config', 'admin')),
    enabled             BOOLEAN NOT NULL DEFAULT FALSE,
    settings            TEXT    NOT NULL DEFAULT '{}',  -- JSON: issuer, client_id, mappings, ...
    secret_sealed       TEXT,                           -- sealed client secret / bind password
    jit_provisioning    BOOLEAN NOT NULL DEFAULT FALSE,
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    deleted_at          BIGINT,
    CHECK (id <> ''),
    CHECK (slug <> '' AND slug = lower(slug)),
    CHECK (enabled IN (TRUE, FALSE)),
    CHECK (jit_provisioning IN (TRUE, FALSE)),
    CHECK (secret_sealed IS NULL OR secret_sealed <> ''),
    CHECK (source <> 'config' OR secret_sealed IS NULL),
    CHECK (substr(settings, 1, 1) = '{' AND substr(settings, length(settings), 1) = '}'),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999),
    CHECK (deleted_at IS NULL OR deleted_at BETWEEN 0 AND 253402300799999)
);
CREATE UNIQUE INDEX identity_providers_slug_uq ON identity_providers (slug) WHERE deleted_at IS NULL;

-- ---------------------------------------------------------------------------------------------
-- user_identities: a user's link to an external identity (OIDC `sub`, SAML NameID, LDAP DN,
-- social account id). One user may have several; one external identity belongs to one user.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE user_identities (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    provider_id         TEXT    NOT NULL REFERENCES identity_providers (id) ON DELETE CASCADE,
    subject             TEXT    NOT NULL,
    email               TEXT    NOT NULL DEFAULT '',    -- as the provider asserted it
    email_verified      BOOLEAN NOT NULL DEFAULT FALSE, -- the provider said it is verified
    groups              TEXT    NOT NULL DEFAULT '[]',  -- JSON array, last seen at sign-in
    created_at          BIGINT  NOT NULL,
    last_login_at       BIGINT,
    CHECK (id <> ''),
    CHECK (subject <> ''),
    CHECK (email_verified IN (TRUE, FALSE)),
    CHECK (substr(groups, 1, 1) = '[' AND substr(groups, length(groups), 1) = ']'),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (last_login_at IS NULL OR last_login_at BETWEEN 0 AND 253402300799999)
);
CREATE UNIQUE INDEX user_identities_subject_uq ON user_identities (provider_id, subject);
CREATE INDEX user_identities_user_idx ON user_identities (user_id);

-- ---------------------------------------------------------------------------------------------
-- passkeys: WebAuthn credentials. `rp_id` is the host of public_url at registration; after a
-- domain change the old passkeys stop working and the user registers again.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE passkeys (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    credential_id       TEXT    NOT NULL,               -- base64url
    public_key          TEXT    NOT NULL,               -- COSE key, base64url (not a secret)
    sign_count          BIGINT  NOT NULL DEFAULT 0,
    rp_id               TEXT    NOT NULL,
    name                TEXT    NOT NULL DEFAULT '',
    aaguid              TEXT    NOT NULL DEFAULT '',
    transports          TEXT    NOT NULL DEFAULT '[]',  -- JSON array
    backup_eligible     BOOLEAN NOT NULL DEFAULT FALSE,
    created_at          BIGINT  NOT NULL,
    last_used_at        BIGINT,
    CHECK (id <> ''),
    CHECK (credential_id <> '' AND public_key <> '' AND rp_id <> ''),
    CHECK (sign_count BETWEEN 0 AND 4294967295),
    CHECK (backup_eligible IN (TRUE, FALSE)),
    CHECK (substr(transports, 1, 1) = '[' AND substr(transports, length(transports), 1) = ']'),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (last_used_at IS NULL OR last_used_at BETWEEN 0 AND 253402300799999)
);
CREATE UNIQUE INDEX passkeys_credential_uq ON passkeys (credential_id);
CREATE INDEX passkeys_user_idx ON passkeys (user_id);

-- ---------------------------------------------------------------------------------------------
-- user_totp: one authenticator app per user. Unconfirmed until the first valid code.
-- `last_step` is the last accepted 30-second step, so a code cannot be used twice.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE user_totp (
    user_id             TEXT    NOT NULL PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    secret_sealed       TEXT    NOT NULL,
    confirmed_at        BIGINT,
    last_step           BIGINT  NOT NULL DEFAULT 0,
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    CHECK (secret_sealed <> ''),
    CHECK (confirmed_at IS NULL OR confirmed_at BETWEEN 0 AND 253402300799999),
    CHECK (last_step BETWEEN 0 AND 1000000000000),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999)
);

CREATE TABLE recovery_codes (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    code_hash           TEXT    NOT NULL,
    created_at          BIGINT  NOT NULL,
    used_at             BIGINT,
    CHECK (id <> ''),
    CHECK (length(code_hash) = 64 AND ltrim(code_hash, '0123456789abcdef') = ''),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (used_at IS NULL OR used_at BETWEEN 0 AND 253402300799999)
);
CREATE UNIQUE INDEX recovery_codes_hash_uq ON recovery_codes (user_id, code_hash);

-- ---------------------------------------------------------------------------------------------
-- auth_challenges: short-lived sign-in state: magic links, email codes, the second step after a
-- password (MFA), WebAuthn ceremonies and SSO round trips (state, nonce, PKCE verifier sealed in
-- `data`). Single use and expiring, like email_tokens.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE auth_challenges (
    id                  TEXT    NOT NULL PRIMARY KEY,
    purpose             TEXT    NOT NULL CHECK (purpose IN
                        ('magic_link', 'email_code', 'mfa', 'passkey_register', 'passkey_login',
                         'sso')),
    token_hash          TEXT    NOT NULL,
    user_id             TEXT    REFERENCES users (id) ON DELETE CASCADE,
    email_normalized    TEXT,
    data                TEXT    NOT NULL DEFAULT '{}',  -- JSON object; secrets in it are sealed
    attempts            INTEGER NOT NULL DEFAULT 0,
    ip                  TEXT    NOT NULL DEFAULT '',
    created_at          BIGINT  NOT NULL,
    expires_at          BIGINT  NOT NULL,
    used_at             BIGINT,
    CHECK (id <> ''),
    CHECK (length(token_hash) = 64 AND ltrim(token_hash, '0123456789abcdef') = ''),
    CHECK (email_normalized IS NULL OR (email_normalized <> '' AND email_normalized = lower(trim(email_normalized)))),
    CHECK (substr(data, 1, 1) = '{' AND substr(data, length(data), 1) = '}'),
    CHECK (attempts BETWEEN 0 AND 1000),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (expires_at BETWEEN 0 AND 253402300799999),
    CHECK (used_at IS NULL OR used_at BETWEEN 0 AND 253402300799999),
    CHECK (expires_at > created_at)
);
CREATE UNIQUE INDEX auth_challenges_hash_uq ON auth_challenges (token_hash);
CREATE INDEX auth_challenges_expires_idx ON auth_challenges (expires_at);
CREATE INDEX auth_challenges_email_idx ON auth_challenges (email_normalized, purpose);

-- ---------------------------------------------------------------------------------------------
-- projects: folders of chats with shared files and instructions.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE projects (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    org_id              TEXT    REFERENCES organizations (id) ON DELETE CASCADE,
    name                TEXT    NOT NULL,
    instructions        TEXT    NOT NULL DEFAULT '',
    archived_at         BIGINT,
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    CHECK (id <> ''),
    CHECK (name <> ''),
    CHECK (archived_at IS NULL OR archived_at BETWEEN 0 AND 253402300799999),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999)
);
CREATE INDEX projects_user_idx ON projects (user_id, id);

-- ---------------------------------------------------------------------------------------------
-- conversations and messages. Messages form a tree: an edit or a regenerate adds a sibling under
-- the same parent, and `current_leaf_id` is the tip of the branch the user looks at. Deleting a
-- conversation deletes everything below it (conversations are hard-deleted, not soft-deleted).
-- ---------------------------------------------------------------------------------------------
CREATE TABLE conversations (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    org_id              TEXT    REFERENCES organizations (id) ON DELETE CASCADE,
    project_id          TEXT    REFERENCES projects (id) ON DELETE SET NULL,
    title               TEXT    NOT NULL DEFAULT '',
    model               TEXT    NOT NULL DEFAULT '',    -- last model asked
    instructions        TEXT    NOT NULL DEFAULT '',    -- per-chat system prompt
    pinned              BOOLEAN NOT NULL DEFAULT FALSE,
    archived_at         BIGINT,
    current_leaf_id     TEXT,                           -- a message of this conversation
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    CHECK (id <> ''),
    CHECK (pinned IN (TRUE, FALSE)),
    CHECK (archived_at IS NULL OR archived_at BETWEEN 0 AND 253402300799999),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999)
);
CREATE INDEX conversations_user_idx ON conversations (user_id, id);
CREATE INDEX conversations_project_idx ON conversations (project_id);
CREATE INDEX conversations_updated_idx ON conversations (updated_at);

CREATE TABLE messages (
    id                  TEXT    NOT NULL PRIMARY KEY,
    conversation_id     TEXT    NOT NULL REFERENCES conversations (id) ON DELETE CASCADE,
    parent_id           TEXT,
    role                TEXT    NOT NULL CHECK (role IN ('system', 'user', 'assistant', 'tool')),
    content             TEXT    NOT NULL DEFAULT '[]',  -- JSON array of content parts
    model               TEXT,
    status              TEXT    NOT NULL DEFAULT 'complete'
                        CHECK (status IN ('complete', 'streaming', 'stopped', 'error')),
    error_code          TEXT,
    prompt_tokens       BIGINT  NOT NULL DEFAULT 0,
    completion_tokens   BIGINT  NOT NULL DEFAULT 0,
    created_at          BIGINT  NOT NULL,
    CHECK (id <> ''),
    CHECK (parent_id IS NULL OR parent_id <> id),
    CHECK (substr(content, 1, 1) = '[' AND substr(content, length(content), 1) = ']'),
    CHECK (prompt_tokens BETWEEN 0 AND 4294967295),
    CHECK (completion_tokens BETWEEN 0 AND 4294967295),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    UNIQUE (id, conversation_id),
    -- The parent is in the same conversation.
    FOREIGN KEY (parent_id, conversation_id) REFERENCES messages (id, conversation_id)
        ON DELETE CASCADE
);
CREATE INDEX messages_conversation_idx ON messages (conversation_id, id);
CREATE INDEX messages_parent_idx ON messages (parent_id);

-- artifacts: code and documents shown in the side panel; each edit is a new version.
CREATE TABLE artifacts (
    id                  TEXT    NOT NULL PRIMARY KEY,
    conversation_id     TEXT    NOT NULL REFERENCES conversations (id) ON DELETE CASCADE,
    message_id          TEXT    NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    artifact_key        TEXT    NOT NULL,               -- stable across versions
    version             INTEGER NOT NULL,
    kind                TEXT    NOT NULL CHECK (kind IN ('code', 'document', 'html', 'svg', 'diagram')),
    title               TEXT    NOT NULL DEFAULT '',
    language            TEXT    NOT NULL DEFAULT '',
    content             TEXT    NOT NULL,
    created_at          BIGINT  NOT NULL,
    CHECK (id <> '' AND artifact_key <> ''),
    CHECK (version BETWEEN 1 AND 2147483647),
    CHECK (created_at BETWEEN 0 AND 253402300799999)
);
CREATE UNIQUE INDEX artifacts_version_uq ON artifacts (conversation_id, artifact_key, version);

-- ---------------------------------------------------------------------------------------------
-- files: metadata of uploads; the bytes live in the file store under `storage_key`.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE files (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    org_id              TEXT    REFERENCES organizations (id) ON DELETE CASCADE,
    purpose             TEXT    NOT NULL CHECK (purpose IN ('chat', 'project', 'vision', 'audio', 'user_data')),
    filename            TEXT    NOT NULL,
    media_type          TEXT    NOT NULL,
    bytes               BIGINT  NOT NULL,
    sha256              TEXT    NOT NULL,
    storage_key         TEXT    NOT NULL,
    status              TEXT    NOT NULL DEFAULT 'uploaded'
                        CHECK (status IN ('uploaded', 'processed', 'error')),
    created_at          BIGINT  NOT NULL,
    expires_at          BIGINT,
    CHECK (id <> '' AND filename <> '' AND storage_key <> ''),
    CHECK (bytes BETWEEN 0 AND 9007199254740992),
    CHECK (length(sha256) = 64 AND ltrim(sha256, '0123456789abcdef') = ''),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (expires_at IS NULL OR expires_at BETWEEN 0 AND 253402300799999)
);
CREATE INDEX files_user_idx ON files (user_id, id);
CREATE UNIQUE INDEX files_storage_key_uq ON files (storage_key);

CREATE TABLE project_files (
    project_id          TEXT    NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    file_id             TEXT    NOT NULL REFERENCES files (id) ON DELETE CASCADE,
    added_at            BIGINT  NOT NULL,
    PRIMARY KEY (project_id, file_id),
    CHECK (added_at BETWEEN 0 AND 253402300799999)
);

-- ---------------------------------------------------------------------------------------------
-- share_links: read-only links to a conversation up to one message. `org` links need a signed-in
-- member of `org_id`; `public` links need nothing. Only the token's hash is stored.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE share_links (
    id                  TEXT    NOT NULL PRIMARY KEY,
    conversation_id     TEXT    NOT NULL REFERENCES conversations (id) ON DELETE CASCADE,
    created_by          TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    visibility          TEXT    NOT NULL CHECK (visibility IN ('org', 'public')),
    org_id              TEXT    REFERENCES organizations (id) ON DELETE CASCADE,
    token_hash          TEXT    NOT NULL,
    upto_message_id     TEXT    NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    created_at          BIGINT  NOT NULL,
    expires_at          BIGINT,
    revoked_at          BIGINT,
    CHECK (id <> ''),
    CHECK (length(token_hash) = 64 AND ltrim(token_hash, '0123456789abcdef') = ''),
    CHECK ((visibility = 'org') = (org_id IS NOT NULL)),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (expires_at IS NULL OR expires_at BETWEEN 0 AND 253402300799999),
    CHECK (revoked_at IS NULL OR revoked_at BETWEEN 0 AND 253402300799999),
    CHECK (expires_at IS NULL OR expires_at > created_at)
);
CREATE UNIQUE INDEX share_links_hash_uq ON share_links (token_hash);
CREATE INDEX share_links_conversation_idx ON share_links (conversation_id);

-- ---------------------------------------------------------------------------------------------
-- memory_items: what the chat remembers about a user, which the user can list and delete.
-- chat_settings: per-user custom instructions and switches.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE memory_items (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    content             TEXT    NOT NULL,
    source              TEXT    NOT NULL CHECK (source IN ('user', 'assistant')),
    conversation_id     TEXT    REFERENCES conversations (id) ON DELETE SET NULL,
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    CHECK (id <> '' AND content <> ''),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999)
);
CREATE INDEX memory_items_user_idx ON memory_items (user_id, id);

CREATE TABLE chat_settings (
    user_id             TEXT    NOT NULL PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    custom_instructions TEXT    NOT NULL DEFAULT '',
    memory_enabled      BOOLEAN NOT NULL DEFAULT FALSE,
    settings            TEXT    NOT NULL DEFAULT '{}',  -- JSON object: UI preferences
    updated_at          BIGINT  NOT NULL,
    CHECK (memory_enabled IN (TRUE, FALSE)),
    CHECK (substr(settings, 1, 1) = '{' AND substr(settings, length(settings), 1) = '}'),
    CHECK (updated_at BETWEEN 0 AND 253402300799999)
);

-- ---------------------------------------------------------------------------------------------
-- stored_responses: `/v1/responses` objects kept for `previous_response_id` (store = true).
-- ---------------------------------------------------------------------------------------------
CREATE TABLE stored_responses (
    id                  TEXT    NOT NULL PRIMARY KEY,
    user_id             TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    org_id              TEXT    REFERENCES organizations (id) ON DELETE CASCADE,
    previous_id         TEXT    REFERENCES stored_responses (id) ON DELETE SET NULL,
    model               TEXT    NOT NULL,
    body                TEXT    NOT NULL,               -- JSON: input items and output
    created_at          BIGINT  NOT NULL,
    expires_at          BIGINT  NOT NULL,
    CHECK (id <> ''),
    CHECK (substr(body, 1, 1) = '{' AND substr(body, length(body), 1) = '}'),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (expires_at BETWEEN 0 AND 253402300799999),
    CHECK (expires_at > created_at)
);
CREATE INDEX stored_responses_user_idx ON stored_responses (user_id, id);
CREATE INDEX stored_responses_expires_idx ON stored_responses (expires_at);

-- ---------------------------------------------------------------------------------------------
-- leader_leases: which replica runs a background job. A holder renews before `lease_until`;
-- another replica may take an expired lease with one conditional UPDATE.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE leader_leases (
    name                TEXT    NOT NULL PRIMARY KEY,   -- job name, e.g. 'retention'
    holder              TEXT    NOT NULL,               -- random id of the replica
    lease_until         BIGINT  NOT NULL,
    acquired_at         BIGINT  NOT NULL,
    CHECK (name <> '' AND holder <> ''),
    CHECK (lease_until BETWEEN 0 AND 253402300799999),
    CHECK (acquired_at BETWEEN 0 AND 253402300799999)
);

-- ---------------------------------------------------------------------------------------------
-- workers: inference engines that registered themselves (vLLM, SGLang, remote llama-server).
-- ---------------------------------------------------------------------------------------------
CREATE TABLE workers (
    id                  TEXT    NOT NULL PRIMARY KEY,
    name                TEXT    NOT NULL,
    engine              TEXT    NOT NULL CHECK (engine IN ('llama_server', 'vllm', 'sglang')),
    base_url            TEXT    NOT NULL,
    models              TEXT    NOT NULL DEFAULT '[]',  -- JSON array of served model names
    status              TEXT    NOT NULL DEFAULT 'ready'
                        CHECK (status IN ('ready', 'draining', 'down')),
    capacity            TEXT    NOT NULL DEFAULT '{}',  -- JSON: KV blocks, max sequences, ...
    token_hash          TEXT    NOT NULL,               -- the worker's own bearer token
    registered_at       BIGINT  NOT NULL,
    last_heartbeat_at   BIGINT  NOT NULL,
    CHECK (id <> '' AND name <> '' AND base_url <> ''),
    CHECK (length(token_hash) = 64 AND ltrim(token_hash, '0123456789abcdef') = ''),
    CHECK (substr(models, 1, 1) = '[' AND substr(models, length(models), 1) = ']'),
    CHECK (substr(capacity, 1, 1) = '{' AND substr(capacity, length(capacity), 1) = '}'),
    CHECK (registered_at BETWEEN 0 AND 253402300799999),
    CHECK (last_heartbeat_at BETWEEN 0 AND 253402300799999)
);
CREATE UNIQUE INDEX workers_name_uq ON workers (name);
CREATE UNIQUE INDEX workers_token_uq ON workers (token_hash);

-- ---------------------------------------------------------------------------------------------
-- abuse_reports: reports about content or people, for the admin's report queue.
-- ---------------------------------------------------------------------------------------------
CREATE TABLE abuse_reports (
    id                  TEXT    NOT NULL PRIMARY KEY,
    reporter_id         TEXT    REFERENCES users (id) ON DELETE SET NULL,
    target_kind         TEXT    NOT NULL CHECK (target_kind IN ('conversation', 'message', 'share_link', 'user')),
    target_id           TEXT    NOT NULL,               -- public id; no FK, the target may go
    reason              TEXT    NOT NULL CHECK (reason IN ('spam', 'harassment', 'illegal', 'sexual', 'other')),
    details             TEXT    NOT NULL DEFAULT '',
    status              TEXT    NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved', 'dismissed')),
    resolved_by         TEXT    REFERENCES users (id) ON DELETE SET NULL,
    resolution_note     TEXT    NOT NULL DEFAULT '',
    created_at          BIGINT  NOT NULL,
    resolved_at         BIGINT,
    CHECK (id <> '' AND target_id <> ''),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (resolved_at IS NULL OR resolved_at BETWEEN 0 AND 253402300799999),
    CHECK ((status = 'open') = (resolved_at IS NULL))
);
CREATE INDEX abuse_reports_status_idx ON abuse_reports (status, id);
