# manthan-store

Agent persistence (workstream 2.D). Contract: `docs/specs/agent-interfaces.md` § Store.

- `ManthanHome`: the `~/.manthan` layout (`MANTHAN_CLI_HOME` moves it; `from_env`, `ensure`
  creates it owner-only). `ProjectKey::for_root`: slug of the root's last component + 8 hex of
  SHA-256 of the resolved absolute root.
- `JsonlTranscriptStore`: one append-only JSONL file per session,
  `projects/<key>/sessions/<thread-id>.jsonl`, owner-only. Appends to one thread are serialised
  and each batch is one write, so concurrent appends never interleave. A torn last line is
  skipped with a warning on load and cut off (or completed, if it is a whole entry) before the
  next append; any other bad line is `StoreError::Corrupt`. `with_sync(false)` skips `fsync`.
- `SqliteSessionStore`: the session index in `sessions.db` (sqlx, bundled SQLite, WAL,
  migrations embedded from `migrations/`, owner-only including `-wal`/`-shm`). List newest
  first, update, fork (copies the transcript through an item, then indexes the copy), and
  FTS5 search over user and assistant text (`porter unicode61`, every word required, ranked by
  bm25; free text is quoted, so no FTS syntax reaches SQLite). `limit: 0` means no limit.
- `FsMemoryLoader`: `~/.manthan/AGENTS.md`, `<root>/AGENTS.md`, `<root>/CLAUDE.md`, and
  directory `AGENTS.md` files between the root and a touched directory. `@path` imports expand
  after their line, relative to the importing file, depth-limited, size-limited
  (`with_max_bytes`, default 128 KiB per file), cycles and repeats cut. Project and directory
  memory may import only inside the project; user memory also from `~/` and the Manthan home;
  `credentials.json` and `sessions.db` never. Every import not expanded leaves an HTML comment
  note in the text and a warning in the log.

Fakes (`MemoryStore`, `StaticMemoryLoader`) are in `testing`, behind the `test-util` feature.
