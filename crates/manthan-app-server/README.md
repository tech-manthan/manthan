# manthan-app-server

The agent for programs: JSON-RPC 2.0 over stdio, WebSocket or a local socket (a unix socket,
or a named pipe on Windows). Every first-party surface (the VS Code extension, the editor, the
SDKs) talks to the agent this way (ARCHITECTURE-PLAN §2.2, §7.3).

The messages map one to one onto `manthan-agent-protocol`: a request per `Agent` method and
per `Op`, one `thread/event` notification per `EventEnvelope`, and server requests for
approvals and questions. Payloads are the protocol crate's JSON unchanged, so the JSON Schema,
TypeScript and Kotlin types are generated from the same Rust types.

`manthan app-server [--listen stdio|ws://127.0.0.1:0|unix:<path>]` starts it.

Contract: `docs/specs/app-server.md`. Decision record: ADR-0022. Fakes: `testing::pair`
(feature `test-util`).
