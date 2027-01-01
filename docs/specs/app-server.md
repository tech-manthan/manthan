# App-server protocol (Phase 4 contract)

How programs drive the agent: the VS Code extension (Phase 5), Manthan Editor (Phase 6), the
TypeScript and Python SDKs (4.H), and anything else that wants the full agent rather than ACP's
subset. JSON-RPC 2.0 over stdio, WebSocket or a local socket. Crate: `manthan-app-server`
(owner 4.H). Decision record: [ADR-0022](../adr/0022-agent-v1-architecture.md).

**The code is the precise form**: `crates/manthan-app-server/src/{jsonrpc,methods,transport}.rs`
for the envelope and methods, `crates/manthan-agent-protocol` for every payload. This file says
what each piece is for and how it behaves. Changing a method or payload needs a row in
`docs/phases/requests.md`; additive changes raise the minor version (§ Versioning).

## Principles

- **One to one with `manthan-agent-protocol`.** A request per `Agent` method and per `Op`, one
  notification per `EventEnvelope`, a server request per thing the agent waits for. Payloads are
  the protocol crate's JSON **unchanged** (snake_case fields, `"type"` tags in snake_case,
  permission modes in kebab-case, hook event names in PascalCase). No second set of wire types:
  the JSON Schema, TypeScript and Kotlin types are generated from the same Rust types.
- Method names follow the Codex app-server style (`thread/start`, `turn/start`), so a client
  author who knows one recognises the other. Field names do not follow Codex's camelCase; a
  Codex-compatible adapter, if ever wanted, renames at the edge (§ Codex comparison).
- The server is the agent: it loads config, settings, credentials and the stores of the Manthan
  home exactly as the CLI does (`manthan app-server` is a subcommand of the `manthan` binary).
  It never asks anything on a terminal; approvals and questions go to the client.
- No hard-coded addresses: the WebSocket listener binds to what `--listen` names, loopback only,
  port `0` by default (the OS picks one; the chosen address is printed on stdout as the first
  line `{"listening": "ws://127.0.0.1:<port>"}`).

## Transports

| Transport | Start | Framing | Who may connect |
|---|---|---|---|
| stdio | `manthan app-server` (default `--listen stdio`) | one JSON message per line on stdin/stdout, UTF-8, `\n` | the parent process |
| WebSocket | `--listen ws://127.0.0.1:0` (`[app_server] websocket = true`) | one message per text frame; binary frames close the connection | loopback clients sending `Authorization: Bearer <token>`, the token read from `<home>/run/app-server.token` (created 0600 per start) |
| Local socket | `--listen unix:<path>` on macOS/Linux, `--listen pipe:<name>` on Windows (`[app_server] local_socket = true`) | one message per line | the same user: the socket file is created 0600 in an owner-only directory; the pipe `\\.\pipe\<name>` is created through `manthan-os` with a DACL granting the current user's SID alone, `PIPE_REJECT_REMOTE_CLIENTS`, and `FILE_FLAG_FIRST_PIPE_INSTANCE` on the first instance (a name another process holds is refused: `ListenError::PipeInUse`); each is refused with `Unsupported` on the other OS |

- Logs go to stderr (stdio) or `manthan.log`; stdout carries protocol messages only.
- A message longer than 16 MiB (`MAX_MESSAGE_BYTES`) closes the connection after a
  `parse_error`. A line that is not JSON gets a `parse_error` with `id: null` and the connection
  stays open.
- Several clients may connect to one WebSocket or socket server; each connection has its own
  open threads. A thread is open on at most one connection at a time (a second `thread/resume`
  of an open thread gets `turn_in_progress` if a turn runs, else takes it over and the first
  connection gets a `thread_closed` warning event).
- Backpressure: events are queued per connection up to `app_server.max_queued_events`; past it,
  the connection is closed with `shutting_down` rather than blocking the agent.

## Lifecycle

![app-server diagram 1](img/app-server-1.png)

<details><summary>Mermaid source</summary>

```mermaid
sequenceDiagram
    participant C as Client
    participant S as manthan app-server
    C->>S: initialize {client_info, protocol_version, capabilities}
    S-->>C: {server_info, protocol_version, home}
    C--)S: initialized
    C->>S: thread/start {cwd, model?, mode?}
    S-->>C: {thread}
    S--)C: thread/event {seq 0, thread_started}
    C->>S: turn/start {thread_id, input}
    S-->>C: {}
    S--)C: thread/event turn_started, item_started, item_delta ...
    S->>C: approval/request {request}
    C-->>S: {decision}
    S--)C: thread/event item_completed ..., turn_completed
    C->>S: shutdown
    S-->>C: {}
```

</details>

1. The client sends `initialize` first; anything else first gets `not_initialized`. The server
   answers, then the client sends the `initialized` notification. Requests sent before
   `initialized` are queued.
2. Threads are opened with `thread/start`, `thread/resume` or `thread/fork`; from then on every
   event of the thread arrives as a `thread/event` notification (in `seq` order, no gaps, the
   same envelopes `manthan exec --output stream-json` prints).
3. Turns run in the background: `turn/start` answers `{}` as soon as the operation is accepted;
   progress and the end come as events.
4. `shutdown` closes every open thread (a running turn is interrupted, transcripts flushed) and
   answers; then the server closes the connection (stdio: exits 0). End of input on stdio does
   the same.

## Methods

Client to server, requests (`params` → `result`):

| Method | Params | Result | Maps to |
|---|---|---|---|
| `initialize` | `InitializeParams {client_info {name, version}, protocol_version, capabilities {approvals, input_requests, opt_out_events}}` | `InitializeResult {server_info, protocol_version, home}` | — |
| `thread/start` | `ThreadStartParams {cwd, project_root?, model?, mode?, sandbox?}` | `ThreadOpened {thread}` | `Agent::start_thread` |
| `thread/resume` | `ThreadResumeParams {thread_id, cwd, …}` | `ThreadOpened` | `Agent::resume_thread` |
| `thread/fork` | `ThreadForkParams {fork {thread_id, through_item?}, cwd, …}` | `ThreadOpened` | `Agent::fork_thread` |
| `thread/list` | `ThreadListParams {project_root?, query?, limit}` | `ThreadListResult {threads}` | `SessionStore::list` / `search` |
| `thread/read` | `ThreadIdParams {thread_id}` | `ThreadReadResult {thread, turns}` | `TranscriptStore::load` |
| `thread/close` | `ThreadIdParams` | `Ack {}` | `ThreadHandle::shutdown` |
| `turn/start` | `TurnInputParams {thread_id, input}` | `Ack` | `Op::StartTurn` |
| `turn/steer` | `TurnInputParams` | `Ack` | `Op::Steer` |
| `turn/interrupt` | `ThreadIdParams` | `Ack` | `Op::Interrupt` |
| `thread/op` | `ThreadOpParams {thread_id, op}` | `Ack` | any `Op` (`set_mode`, `set_model`, `set_thinking`, `set_output_style`, `compact`, `clear`, `approve`, `rewind`, `provide_input`, `set_title`, `kill_task`, …) |
| `shutdown` | `{}` | `Ack` | shuts every open thread |

Client to server, notifications: `initialized`; `$/cancelRequest {id}` (cancels a pending
`thread/list` or `thread/read`; turns are stopped with `turn/interrupt`).

Server to client, notifications: `thread/event` with params = one `EventEnvelope`
(`{thread_id, seq, at, event}`). Event kinds a client opted out of (`opt_out_events`, by their
`type` tag, e.g. `item_delta`) are not sent; `seq` still counts them, so gaps then mean
"opted out", never "lost".

Server to client, requests (the agent waits for the answer):

| Method | Params | Result | When |
|---|---|---|---|
| `approval/request` | `ApprovalRequestParams {request: ApprovalRequest}` | `ApprovalRequestResult {decision: ApprovalDecision}` | the permission engine asks (client declared `capabilities.approvals`) |
| `input/request` | `InputRequestParams {request: InputRequest}` | `InputRequestResult {response: InputResponse}` | `ask_user` or MCP elicitation (client declared `capabilities.input_requests`) |

- The matching `approval_requested` / `input_requested` event is sent as well, so a second
  viewer can show the prompt. Without the capability the client answers with `thread/op`
  `approve` / `provide_input` instead.
- An interrupt withdraws a pending request: the server sends `$/cancelRequest {id}` for it and
  an `input_resolved` event; a late answer is ignored.
- An error response to `approval/request` counts as `deny` with no note; to `input/request` as
  `cancel`.

## Errors

Error objects are `{code, message, data?}`. Codes (`ErrorCode` in `jsonrpc.rs`):

| Code | Name | When | `data` |
|---|---|---|---|
| -32700 | `parse_error` | not JSON | — |
| -32600 | `invalid_request` | not a JSON-RPC request | — |
| -32601 | `method_not_found` | unknown method | — |
| -32602 | `invalid_params` | params do not match the method's type | `{"path": "<field>"}` |
| -32603 | `internal_error` | a bug | — |
| -32001 | `not_initialized` | a request before `initialize` | — |
| -32002 | `unsupported_version` | the client's major version differs | `{"server": "1.0"}` |
| -32003 | `thread_not_found` | no such thread, or not open on this connection | — |
| -32004 | `turn_in_progress` | `rewind`, `fork` of a running thread, `resume` of a thread open elsewhere with a turn running | — |
| -32005 | `agent_error` | the agent refused or failed (`AgentError`) | `{"agent_code": "<AgentErrorCode>"}` |
| -32006 | `shutting_down` | the server is stopping, or the client fell too far behind | `{"reason": "..."}` |

Messages are written for people and never contain keys, tokens or file contents.

## Versioning

- `PROTOCOL_VERSION` is `MAJOR.MINOR` (starts at `1.0`). The client sends its version in
  `initialize`; the server accepts any client with the same major version and answers with its
  own. A client must ignore unknown fields, unknown event kinds and unknown enum values (all
  enums that can grow are `#[non_exhaustive]` in Rust and documented as open in the schema).
- Minor: new methods, new optional params, new event kinds, new enum values, new optional
  fields. Major: anything else (renames, removals, new required fields, changed meaning).
- The schema is published per major version: `sdk/agent/schema/app-server.v1.json`.

## Schema and generated types

Owner 4.H. Generated files are committed; CI regenerates and fails on any difference.

1. **JSON Schema** from the Rust types with `schemars` (already a workspace dependency): every
   payload type in `manthan-agent-protocol` and `manthan-app-server::methods` derives
   `JsonSchema` behind a `schema` feature of each crate (pre-approved, request 362). A binary
   target `app-server-schema` in `manthan-app-server` writes one file
   `sdk/agent/schema/app-server.v1.json`: `$defs` for every type, plus a `methods` table
   (method name → params, result, direction) as a vendor extension `x-manthan-methods`.
   `PublicId` types are strings with a `pattern` of their prefix.
2. **TypeScript** (`sdk/agent/typescript/src/generated.ts`) and **Kotlin**
   (`sdk/agent/kotlin/src/main/kotlin/dev/manthan/agent/Generated.kt`, kotlinx.serialization)
   from that JSON Schema by a small generator in the same binary (`--emit ts|kotlin`): objects
   → interfaces / data classes, internally tagged enums → discriminated unions / sealed classes
   on `type`, optional fields → `?`. No npm or JVM tool is needed to generate (ADR-0022).
3. **Checks**: `just app-server-schema` regenerates; `just app-server-schema-check` (part of
   `just check` once 4.H lands) regenerates into a temporary directory and diffs. A
   compatibility test keeps the schema of the last released minor version
   (`sdk/agent/schema/released/`) and fails if a later schema removes or renames anything
   there, or makes an optional field required. Round-trip tests in TypeScript and Kotlin parse
   every fixture of `crates/manthan-agent-protocol/tests/fixtures/` and write it back.
4. **SDKs** (4.H): TypeScript (`sdk/agent/typescript`) and Python (`sdk/agent/python`, types
   generated from the same schema into `TypedDict`s/dataclasses by the generator's `--emit py`)
   are thin clients: spawn `manthan app-server` (or connect to a socket), `initialize`, open
   threads, stream events as async iterators, answer approvals with a callback. Rust users use
   `manthan-agent-core` directly. Publishing any package waits for the user.

## Remote attach (design only)

A thread can move between this machine and a Manthan Server agent runner (Phase 7): the
transcript is the state, so "teleport" is `thread/read` on one side and a resume from the copied
transcript on the other, with the checkpoints' shadow-git bundle alongside. The server side, its
auth and the `thread/export` / `thread/import` methods (additive) are Phase 7 work; nothing in
Phase 4 depends on them.

## Codex comparison

Re-checked against the Codex app-server README (2026-12-29). Codex names are camelCase and its
items are typed per tool; Manthan's are the protocol crate's.

| Manthan | Codex app-server |
|---|---|
| `initialize` / `initialized` | same |
| `thread/start`, `thread/resume`, `thread/fork`, `thread/list`, `thread/read` | same names |
| `turn/start`, `turn/steer`, `turn/interrupt` | `turn/start`; steer and interrupt are turn methods there too |
| `thread/op` | per-setting methods (`thread/settings/update`, `turn/settings/update`) |
| `thread/event` with `EventEnvelope` | one notification per kind: `thread/started`, `turn/completed`, `item/started`, `item/completed`, delta notifications |
| `approval/request` → `ApprovalDecision` | `item/commandExecution/requestApproval` → `accept` / `decline` / `cancel` |
| JSON-RPC error codes as above | -32600, -32602, -32603 with typed `data` |
