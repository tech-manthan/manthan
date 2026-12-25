-- model_downloads: catalog download and Ollama import jobs (1.K, db-schema.md § model_downloads).
-- Kept so a restart can resume or report them. Rows are never deleted by the server.
CREATE TABLE model_downloads (
    id                  TEXT    NOT NULL PRIMARY KEY,
    source              TEXT    NOT NULL CHECK (source IN ('huggingface', 'ollama')),
    repo                TEXT    NOT NULL,
    revision            TEXT    NOT NULL,
    files               TEXT    NOT NULL,               -- JSON array
    model_name          TEXT    NOT NULL,
    request             TEXT    NOT NULL DEFAULT '{}',  -- JSON object
    status              TEXT    NOT NULL DEFAULT 'queued'
                        CHECK (status IN ('queued', 'running', 'verifying', 'registering', 'done',
                                          'failed', 'cancelled')),
    bytes_total         BIGINT  NOT NULL DEFAULT 0,
    bytes_done          BIGINT  NOT NULL DEFAULT 0,
    error_code          TEXT,
    error_message       TEXT,
    license             TEXT,
    license_accepted    BOOLEAN NOT NULL,
    model_id            TEXT    REFERENCES models (id),
    created_by          TEXT    REFERENCES users (id) ON DELETE SET NULL,
    created_at          BIGINT  NOT NULL,
    updated_at          BIGINT  NOT NULL,
    finished_at         BIGINT,
    -- The process running the job (server or `models` CLI) and until when it holds it.
    runner_id           TEXT,
    lease_until         BIGINT,
    CHECK (id <> '' AND repo <> '' AND revision <> '' AND model_name <> ''),
    CHECK (substr(files, 1, 1) = '[' AND substr(files, length(files), 1) = ']'),
    CHECK (substr(request, 1, 1) = '{' AND substr(request, length(request), 1) = '}'),
    CHECK (bytes_total BETWEEN 0 AND 9007199254740992),
    CHECK (bytes_done BETWEEN 0 AND 9007199254740992),
    CHECK (license_accepted = TRUE),
    CHECK (created_at BETWEEN 0 AND 253402300799999),
    CHECK (updated_at BETWEEN 0 AND 253402300799999),
    CHECK (finished_at IS NULL OR finished_at BETWEEN 0 AND 253402300799999),
    CHECK (lease_until IS NULL OR lease_until BETWEEN 0 AND 253402300799999)
);

CREATE INDEX model_downloads_status ON model_downloads (status);

-- At most one live job per model name (the API checks first; this closes the race).
CREATE UNIQUE INDEX model_downloads_live_name ON model_downloads (model_name)
    WHERE status IN ('queued', 'running', 'verifying', 'registering');
