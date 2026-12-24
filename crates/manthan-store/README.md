# manthan-store

Agent persistence (workstream 2.D). Contract: `docs/specs/agent-interfaces.md` § Store.

- `ManthanHome`: the `~/.manthan` layout (`MANTHAN_CLI_HOME` moves it; `from_env`, `ensure`
  creates it owner-only). `ProjectKey::for_root`: slug of the root's last component + 8 hex of
  SHA-256 of the resolved absolute root.
- `JsonlTranscriptStore`: one append-only JSONL file per session,
  `projects/<key>/sessions/<thread-id>.jsonl`, owner-only. Appends to one thread are serialised
  in the process and across processes by an exclusive file lock (loads take a shared one), and
  each batch is one write, so concurrent appends never interleave. A torn last line is skipped
  with a warning on load and, before every append, cut off (or completed, if it is a whole JSON
  object); a failed write is rolled back; any other bad line is `StoreError::Corrupt`. The
  thread header only starts an empty file. `with_sync(false)` skips `fsync`.
- `SqliteSessionStore`: the session index in `sessions.db` (sqlx, bundled SQLite, WAL,
  migrations embedded from `migrations/` (connect + migrate retried when another process
  creates the database at the same moment), owner-only including `-wal`/`-shm`). List newest
  first, update, fork (copies the transcript through an item, then indexes the copy), and
  FTS5 search over user and assistant text (`porter unicode61`, every word required, ranked by
  bm25; free text is quoted, so no FTS syntax reaches SQLite). `limit: 0` means no limit.
- `FsMemoryLoader`: `~/.manthan/AGENTS.md`, `<root>/AGENTS.md`, `<root>/CLAUDE.md`, and
  directory `AGENTS.md` files between the root and a touched directory. `@path` imports expand
  after their line, relative to the importing file, depth-limited, size-limited
  (`with_max_bytes`, default 128 KiB per file), cycles and repeats cut. Project and directory
  memory may import only inside the project; user memory also from `~/` and the Manthan home;
  `credentials.json`, `sessions.db`, `.env*` and files under `.ssh`, `.gnupg`, `.aws`, `.git`,
  `.docker`, `.kube` never. Files are read only up to the size limit. Every import not expanded leaves an HTML comment
  note in the text and a warning in the log.

Fakes (`MemoryStore`, `StaticMemoryLoader`) are in `testing`, behind the `test-util` feature.
