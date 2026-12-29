-- Checkpoints and the memory index (manthan-store). The JSONL transcripts stay the source of
-- truth for checkpoints; these rows let clients list a session's checkpoints without reading
-- its transcript. Embeddings are a cache keyed by the text's digest, so recall does not ask
-- the server again for text it has seen.

CREATE TABLE checkpoints (
    id           TEXT PRIMARY KEY NOT NULL,
    session_id   TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    turn_id      TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    through_item TEXT NOT NULL,
    files        TEXT NOT NULL,
    commit_id    TEXT
) STRICT;

CREATE INDEX checkpoints_by_session ON checkpoints (session_id, created_at, id);

CREATE TABLE memory_embeddings (
    model      TEXT NOT NULL,
    digest     TEXT NOT NULL,
    dims       INTEGER NOT NULL,
    vector     BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (model, digest)
) STRICT;
