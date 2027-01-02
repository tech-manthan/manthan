# ACP adapter (Phase 5 contract)

`manthan acp` speaks the [Agent Client Protocol](https://agentclientprotocol.com) on stdio, so
Zed, JetBrains IDEs (AI Assistant), Neovim and Emacs plugins can use the Manthan agent without a
plugin of their own. Crate: `manthan-acp` (owner 5.B). It is a second front end on the same
engine as the app-server (`docs/specs/app-server.md`): it drives `manthan_agent_core::Agent`
and `ThreadHandle` with `Op`s and reads `EventEnvelope`s; it has no engine of its own.

## Versions

| What | Pinned |
|---|---|
| ACP protocol version | **1** (the integer `protocolVersion`; v2 is a draft and is not spoken) |
| Schema the wire types follow | `agent-client-protocol-schema` **1.26.1** (Apache-2.0), stable part only |
| Rust SDK checked | `agent-client-protocol` **5.10.0** (Apache-2.0), not used as a dependency, see below |

### Why the wire types are our own

The official crates are Apache-2.0, which the licence policy allows, but both are unsuitable as
dependencies today:

1. Both turn on `serde_json`'s `preserve_order` feature. Cargo unifies features across the
   workspace, so every crate linked into `manthan` (and every `cargo test --workspace`) would
   switch `serde_json::Map` from sorted keys to insertion order. That changes the bytes of the
   committed app-server JSON Schema and generated SDK types (`just app-server-schema-check`
   would fail) and of every JSON the CLI prints.
2. The SDK crate (`agent-client-protocol`) always enables the schema crate's
   `unstable_proxy_chains` feature; unstable features are not allowed here.
3. The SDK has its own JSON-RPC runtime (`futures-concurrency`, `async-process`, `blocking`);
   Manthan already has one (`manthan_app_server::jsonrpc`, `transport`), which the adapter
   reuses.

So `crates/manthan-acp/src/wire.rs` holds the subset of the v1 schema the adapter uses, written
from `agent-client-protocol-schema` 1.26.1: camelCase fields, unknown fields ignored, optional
fields left out when empty. When the crates drop `preserve_order` (or the workspace adopts it),
switching to `agent-client-protocol-schema` is a local change inside `wire.rs`.

## Transport

- The client starts `manthan acp` as a subprocess. JSON-RPC 2.0, one UTF-8 message per line on
  stdin/stdout (the framing of `manthan_app_server::transport::LineConnection`, max 16 MiB).
- stdout carries ACP messages only. Logs go to stderr (`RUST_LOG`), warnings too.
- End of stdin closes every session (a running turn is interrupted, transcripts are flushed) and
  the process exits 0. SIGTERM / Ctrl-C do the same.
- No authentication step: the agent uses the same credentials as the CLI (`manthan login`, API
  keys from the environment). `authMethods` is empty; `authenticate` answers `{}`.

## Settings

`manthan acp` is a new command; it changes nothing for the others. It reads `config.toml`,
settings files, credentials and the stores of the Manthan home exactly as the CLI does, with the
usual global flags (`--model`, `--mode`, `--allow`, `--settings`, ...). The MCP servers a client
sends in `session/new` are used only when `[mcp] enabled = true` and pass the same
`allowedMcpServers` / `deniedMcpServers` policy as the user's own servers (they count as
`local` scope). A dedicated `[acp]` section is requested (requests.md) but not needed for v1.

## Capabilities the agent advertises

```json
{
  "loadSession": true,
  "promptCapabilities": { "image": true, "audio": false, "embeddedContext": true },
  "mcpCapabilities": { "http": true, "sse": true },
  "sessionCapabilities": { "list": {}, "close": {}, "resume": {} }
}
```

`agentInfo` is `{name: "manthan", title: "Manthan", version: <crate version>}`.

## Mapping

### Client to agent

| ACP | Manthan | Notes |
|---|---|---|
| `initialize {protocolVersion, clientCapabilities, clientInfo}` | — | Answers `protocolVersion: 1` whatever the client sent (the agent's latest; a client that cannot speak 1 disconnects). Requests before `initialize` get -32600 |
| `authenticate {methodId}` | — | `{}` (no methods are offered) |
| `session/new {cwd, mcpServers}` | `Agent::start_thread(ThreadOptions {cwd, project_root, model, mode})` | A fresh engine per session (its own permission engine, project settings, trust and MCP servers for that `cwd`). `cwd` must be absolute and a directory (-32602). Returns `sessionId` (= `thr_…`), `modes`, `configOptions`; then sends `available_commands_update` |
| `session/load {sessionId, cwd, mcpServers}` | `Agent::resume_thread` + transcript replay | Unknown id: -32002. Before answering, every stored item is sent as `session/update` (table below) |
| `session/resume {sessionId, cwd, mcpServers}` | `Agent::resume_thread` | As `load` without the replay |
| `session/list {cwd?, cursor?}` | `SessionStore::list` | Newest first, 50 per page. `cwd` filters on the project of that folder and then the exact `cwd`. `nextCursor` is opaque (the last row's `updated_at`) |
| `session/close {sessionId}` | `ThreadHandle::shutdown` | Cancels a running prompt first (it answers `cancelled`). Closing a session that is not open answers `{}` if it is stored, -32002 if it does not exist |
| `session/prompt {sessionId, prompt}` | `Op::StartTurn {input}` | Answered with `{stopReason}` after the turn's `turn_completed` and after every update of the turn. A second prompt while one runs: -32600. Unknown or closed session: -32002 |
| `session/cancel {sessionId}` | `Op::Interrupt` | Notification. Pending `session/request_permission` requests are withdrawn; the prompt answers `stopReason: cancelled` |
| `session/set_config_option {configId: "mode", value}` | `Op::SetMode` | Values: the engine's `available_modes()` (`default`, `accept-edits`, `plan`, and `auto` / `bypass` only when allowed) |
| `session/set_config_option {configId: "model", value}` | `Op::SetModel` | Value `provider/model`, one of the listed models |
| `session/set_config_option {configId: "thought_level", value}` | `Op::SetThinking` | `default`, `low`, `medium`, `high` |
| `session/set_mode {modeId}` | `Op::SetMode` | The older form of the `mode` option; kept because clients still send it |
| `$/cancel_request {id}` | — | Ignored (nothing the agent serves is long enough to cancel, prompts are stopped with `session/cancel`) |

Unknown methods: -32601. Params that do not match: -32602 with `data.path` naming the field.

### Prompt content

| ACP `ContentBlock` | Manthan `UserContent` |
|---|---|
| `text` | `Text` (a leading `/compact` or `/rename` is a command, below) |
| `resource_link {uri: file://…}` | `Mention {path}` (the core attaches the file after a `read` permission check) |
| `resource_link` with another scheme | `Text` naming the link (`[name](uri)`) |
| `resource {text, uri}` (embedded context) | `Text`: the contents in a fenced block headed by the URI |
| `resource {blob}` with an `image/*` type | `Image {Base64}`; other blobs: a text note that the attachment was left out |
| `image {data, mimeType}` | `Image {Base64 {media_type, data}}` (`uri` alone, `https:`: `Image {Url}`) |
| `audio` | not advertised; a text note says it was left out |

### Slash commands

`available_commands_update` lists the adapter's own commands and the session's custom commands
(skills and `.manthan/commands`, as the TUI menu shows them). ACP sends a command as prompt text
`/name args`.

| Command | Maps to |
|---|---|
| `/compact [instructions]` | `Op::Compact {instructions}`; the core runs it as a turn, so the prompt answers when that turn completes |
| `/rename <title>` | `Op::SetTitle`; answers `end_turn` at once and sends `session_info_update` |
| custom commands (`/name args`) | sent as text; the core expands them (`skills.rs`) |
| `/mcp__<server>__<prompt> args` | sent as text; the core renders the server prompt |

### Agent to client: `session/update`

| Manthan event | ACP `sessionUpdate` |
|---|---|
| `item_delta` `text` of an `assistant_text` item | `agent_message_chunk {content: text, messageId: item id}` |
| `item_delta` `reasoning` | `agent_thought_chunk {content: text, messageId}` |
| `item_completed` `assistant_text` / `reasoning` that streamed no delta | one chunk with the whole text |
| `item_started` `tool_call` | `tool_call {toolCallId: call id, title: tool name, kind, status: pending}` |
| `item_completed` `tool_call` (input complete) | `tool_call_update {title, kind, rawInput, locations, content}` where content is a `diff` for `write` (`oldText`: the file as it is now, `null` for a new file; `newText`: the new contents) and `edit` (`old_string` → `new_string`) |
| `item_started` `tool_result` | `tool_call_update {status: in_progress}` |
| `item_delta` `tool_output` | `tool_call_update {content: [{type: content, text: output so far}]}` (the last 64 KiB) |
| `item_completed` `tool_result` | `tool_call_update {status: completed or failed, content: output text (diff kept for edits), rawOutput: {content, is_error}}` |
| `todos_updated` | `plan {entries: [{content, priority: medium, status}]}` (the whole list each time) |
| `token_usage` | `usage_update {used: context.used_tokens, size: context.limit_tokens}` |
| `mode_changed` | `current_mode_update` and `config_option_update` |
| `model_changed`, `thinking_changed` | `config_option_update` |
| `title_changed` | `session_info_update {title}` |
| `warning` | `notice {severity: warning, title}` when the client sent `clientCapabilities.session.notices`; else only logged |
| `turn_completed` | answers the pending `session/prompt` (below) |
| `approval_requested` | `session/request_permission` (below) |
| `input_requested` (`ask_user`, MCP elicitation) | not asked: answered `cancel` at once (the tool tells the model no answer came) |
| others (`hook_completed`, `checkpoint_created`, `subagent_*`, `task_updated`, `mcp_server_updated`, `compacted`) | not sent (logged at debug) |

Tool kinds: `read` → `read`; `glob`, `grep` → `search`; `write`, `edit`, `notebook_edit` →
`edit`; `bash` → `execute`; `web_fetch`, `web_search` → `fetch`; `todo` → `think`; everything
else (MCP tools, `ask_user`, subagents) → `other`. Titles are short ("Read src/main.rs",
"Run `cargo test`"); `locations` carry the absolute path (and line for `read` with an offset).

`turn_completed` to `stopReason`:

| Turn status | `stopReason` |
|---|---|
| `completed` | `end_turn` |
| `interrupted`, or any status after `session/cancel` | `cancelled` |
| `completed` after the warning that the model hit its output limit | `max_tokens` |
| `completed` after the warning that `agent.max_steps` stopped the turn | `max_turn_requests` |
| `failed` otherwise | JSON-RPC error -32603 with the agent's message and `data.agent_code` |

### Replay (`session/load`)

| Stored item | Sent as |
|---|---|
| `user_message` | `user_message_chunk` per part (text as text, mentions as `resource_link`, images as `image` when base64) |
| `assistant_text` | `agent_message_chunk` |
| `reasoning` | `agent_thought_chunk` |
| `tool_call` + its `tool_result` | `tool_call` with the final status, content and locations |
| `approval_request`, `approval_decision`, `error`, `context_summary` | not sent |

After the replay: the last plan (if any), `available_commands_update`, then the response.

### Permissions

`approval_requested` becomes `session/request_permission {sessionId, toolCall, options}`.
`toolCall` is the tool call's current state (title, kind, content with the diff, locations,
rawInput). Options:

| optionId | kind | Manthan decision |
|---|---|---|
| `allow_once` | `allow_once` | `AllowOnce` |
| `allow_always` | `allow_always` | `AllowSession {rule}`: the first suggested rule (e.g. `Bash(npm test:*)`), else the tool name. The engine remembers it for the session; nothing is written to a settings file |
| `reject_once` | `reject_once` | `Deny` |
| `reject_always` | `reject_always` | `Deny`, and the adapter remembers the same rule: later requests it matches are denied without asking, until the session closes |

An outcome `cancelled`, an error response, or an unknown `optionId` is `Deny`. After
`session/cancel` or when the turn ends, open permission requests are withdrawn (the agent stops
waiting; a late answer is ignored).

### Modes and config options

`session/new`, `load` and `resume` answer with both forms:

- `modes {currentModeId, availableModes}`: the permission modes (`default` "Ask", `accept-edits`
  "Accept edits", `plan` "Plan", `auto` "Auto (sandboxed)", `bypass` "Bypass"), only those the
  engine allows.
- `configOptions`: `mode` (category `mode`), `model` (category `model`, the models the
  providers list, `provider/model`, plus the current one) and `thought_level` (category
  `thought_level`). `session/set_config_option` answers with all of them. The providers are
  asked for their models once per `manthan acp` process, when the first session opens (at most
  5 seconds each; a provider that fails or is slow lists only the current model).

### MCP servers from the client

| ACP `McpServer` | Manthan `McpServerConfig` |
|---|---|
| stdio `{name, command, args, env}` | `Stdio {command, args, env, cwd: None}` (started without a shell, in the sandbox when it is on) |
| `{type: http, name, url, headers}` | `Http {url, headers, oauth: None}` |
| `{type: sse, name, url, headers}` | `Sse {url, headers}` |
| `{type: acp}` | refused (-32602): MCP over ACP is unstable |

A client server with the name of one of the user's servers replaces it for the session; one the
allow or deny lists refuse shows as `disabled` (not allowed). With `[mcp] enabled = false` the
client's servers are dropped and the session gets a warning (a `notice` for clients that accept
notices). Env values and headers are never logged.

## Client file system and terminals

Not used, even when the client advertises `fs.readTextFile`, `fs.writeTextFile` or `terminal`.
Manthan's tools read and write files themselves, behind its permission engine, its
read-before-edit file state, checkpoints (the shadow repository) and, for `bash`, the OS
sandbox. Routing writes through the editor would skip the checkpoint and file-state checks, and a
client terminal runs outside the sandbox, so both would weaken what the user approved. The cost:
the agent does not see unsaved editor buffers. Revisit when the tools can take a file-system
backend that keeps those guarantees.

## Errors

| Code | When |
|---|---|
| -32700 | a line that is not JSON (the connection stays open) |
| -32600 | not a JSON-RPC request; a request before `initialize`; a second `initialize`; a prompt while one runs |
| -32601 | unknown method |
| -32602 | params that do not match (`data.path`), a relative `cwd`, an unknown config option or value, an `acp` MCP server |
| -32603 | a turn that failed, an agent or storage failure (`data.agent_code`) |
| -32002 | unknown session (never stored, or not open for `prompt`, `cancel`'s effects, `set_*`) |

## Not supported yet

| ACP feature | Why |
|---|---|
| `session/fork`, `session/rewind`, cursors, cumulative usage, quota, providers, prompt suggestions, session archive/status | unstable in the schema |
| `session/delete`, `session/set_title`, `session/options` | stable, but not needed by the editors checked; title changes go through `/rename` |
| `authenticate` methods, `logout`, `auth/status` | the CLI's own login is used; a terminal auth method (`manthan login`) is needed before the ACP registry lists the agent |
| `audio` prompts | the providers take no audio |
| `elicitation/create` for `ask_user` and MCP elicitation | needs the client's elicitation capability and a mapping of Manthan's question schema; questions are cancelled for now |
| `additionalDirectories`, `systemPrompt` in `session/new` | the core has no per-thread extra roots or system prompt override yet |
| `plan_update` / `plan_removed`, `compaction_*`, `subagent_*`, `session_message*` updates | newer optional updates behind client capabilities; `plan` and the rest cover the editors checked |
| client `fs/*` and `terminal/*` | see above |
