# manthan-store

Agent persistence: the session index in SQLite (via sqlx, bundled SQLite with FTS5 for
search), one append-only JSONL transcript per session, memory files (`AGENTS.md`, `CLAUDE.md`,
`@path` imports with cycle protection, directory memory) and the `~/.manthan` layout
(`ManthanHome`).

Fakes (`MemoryStore`, `StaticMemoryLoader`) are in `testing`, behind the `test-util` feature.

Owner: workstream 2.D. Contract: `docs/specs/agent-interfaces.md` § Store.
