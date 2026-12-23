# manthan-agent-protocol

The agent's shared vocabulary: threads (sessions), turns, items, streaming events, client
operations, ids, usage, permission modes, and the tool/permission-target types that tools,
permissions and providers all use. Types only, no logic.

Modelled on the Codex app-server thread/turn/item protocol so the Phase 4 JSON-RPC app-server
and the ACP adapter are thin mappings. Contract and mapping: `docs/specs/agent-interfaces.md`.
JSON samples for every type are in `tests/fixtures/` and round-trip in `tests/fixtures.rs`.

Depends only on `manthan-protocol` (prefixed ids, `UnixMillis`, `Clock`). Owner: coordinator
(changes go through `docs/phases/requests.md`).
