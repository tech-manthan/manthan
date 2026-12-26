-- mcp_connectors: remote MCP servers (Streamable HTTP) that an admin registered for the web chat.
--
-- name: slug used in the model's tool names (`<name>__<tool>`), unique among the rows.
-- auth_kind: 'none'; 'bearer' (a static token, sealed in secret_sealed); 'oauth_client_credentials'
--   (client id, token URL and scope in settings, the client secret sealed in secret_sealed).
-- settings: JSON object of non-secret settings: oauth fields, allowed plans and roles, the tools
--   the admin marked read-only, whether small arguments are written to the audit log.
-- tools: JSON array of the tools the server listed at the last test (name, description, input
--   schema, annotations), offered to the model without asking the server again.
-- Same portability rules as 0001_init.sql.
CREATE TABLE mcp_connectors (
    id                  TEXT    NOT NULL PRIMARY KEY,
    name                TEXT    NOT NULL,
    title               TEXT    NOT NULL,
    url                 TEXT    NOT NULL,
    enabled             BOOLEAN NOT NULL DEFAULT FALSE,
    auth_kind           TEXT    NOT NULL DEFAULT 'none'
                        CHECK (auth_kind IN ('none', 'bearer', 'oauth_client_credentials')),
    secret_sealed       TEXT,
    settings            TEXT    NOT NULL DEFAULT '{}',
    tools               TEXT    NOT NULL DEFAULT '[]',
    tools_checked_at    BIGINT,
    created_by          TEXT    REFERENCES users (id) ON DELETE SET NULL,
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    CHECK (id <> ''),
    CHECK (name <> '' AND name = lower(name)),
    CHECK (url <> ''),
    CHECK (enabled IN (TRUE, FALSE)),
    CHECK (secret_sealed IS NULL OR secret_sealed <> ''),
    CHECK (auth_kind = 'none' OR secret_sealed IS NOT NULL),
    CHECK (substr(settings, 1, 1) = '{' AND substr(settings, length(settings), 1) = '}'),
    CHECK (substr(tools, 1, 1) = '[' AND substr(tools, length(tools), 1) = ']'),
    CHECK (tools_checked_at IS NULL OR tools_checked_at BETWEEN 0 AND 253402300799999),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999)
);
CREATE UNIQUE INDEX mcp_connectors_name_uq ON mcp_connectors (name);
