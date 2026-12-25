-- Session index (manthan-store, workstream 2.D). The JSONL transcripts are the source of
-- truth; everything here can be rebuilt from them.

CREATE TABLE sessions (
    id                 TEXT PRIMARY KEY NOT NULL,
    project            TEXT NOT NULL,
    project_root       TEXT NOT NULL,
    cwd                TEXT NOT NULL,
    title              TEXT,
    model_provider     TEXT NOT NULL,
    model_id           TEXT NOT NULL,
    mode               TEXT NOT NULL,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL,
    turn_count         INTEGER NOT NULL DEFAULT 0,
    input_tokens       INTEGER NOT NULL DEFAULT 0,
    output_tokens      INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens  INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    forked_from_thread TEXT,
    forked_from_item   TEXT
) STRICT;

CREATE INDEX sessions_by_updated ON sessions (updated_at DESC, id DESC);
CREATE INDEX sessions_by_project ON sessions (project, updated_at DESC, id DESC);

-- Searchable text: user messages and assistant text, one row per item.
CREATE TABLE search_items (
    rowid      INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    item_id    TEXT NOT NULL,
    body       TEXT NOT NULL,
    UNIQUE (session_id, item_id)
) STRICT;

CREATE VIRTUAL TABLE search_fts USING fts5 (
    body,
    content = 'search_items',
    content_rowid = 'rowid',
    tokenize = 'porter unicode61'
);

CREATE TRIGGER search_items_ai AFTER INSERT ON search_items BEGIN
    INSERT INTO search_fts (rowid, body) VALUES (new.rowid, new.body);
END;

CREATE TRIGGER search_items_ad AFTER DELETE ON search_items BEGIN
    INSERT INTO search_fts (search_fts, rowid, body) VALUES ('delete', old.rowid, old.body);
END;
