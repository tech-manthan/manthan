# Agent interfaces (Phase 2 contract)

The types and traits the Phase 2 workstreams build against (`docs/phases/PHASE-2-agent-cli-mvp.md`
§ 2.0). They exist as code, without logic, in the crates named below, with in-memory fakes in a
`testing` module behind each crate's `test-util` feature. **The code is the precise form; this
file says what each piece is for, who owns it, and what each workstream adds.** Changing a type
or trait here needs a row in `docs/phases/requests.md` and the coordinator's approval.

Decision record: [ADR-0018](../adr/0018-agent-architecture.md).

Conventions (as in [interfaces.md](interfaces.md)):
- Async traits use `#[async_trait::async_trait]` and are held as `Arc<dyn Trait>`; every trait is
  `Send + Sync + 'static`. Nothing blocks the async runtime: file walks, PTY reads and SQLite
  calls go to `spawn_blocking` or tokio.
- Each crate's errors are a `thiserror` enum. Messages never contain API keys or tokens.
- Time is `UnixMillis` from a `Clock` (`manthan_protocol::time`, re-exported by the protocol
  crate). Tests use `FakeClock`.
- Ids are prefixed UUIDv7 public ids (ADR-0006): `thr_`, `turn_`, `item_`, `apr_`. Tool call ids
  are the provider's strings.
- JSON: enums are internally tagged with `"type"` in `snake_case` (permission modes are
  `kebab-case`: `accept-edits`). Optional fields may be `null` or absent. `null` and absent are
  equal when comparing.
- **No hard-coded domains, ports or model names.** Provider base URLs, the server URL and model
  ids come only from config (§ Config and settings files). Test fixtures may use made-up ones.

## Crate homes

![agent-interfaces diagram 1](img/agent-interfaces-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart BT
    MP["manthan-protocol<br/>(Phase 1: ids, UnixMillis, OpenAI wire types)"]
    AP["manthan-agent-protocol<br/>threads · turns · items · events · ops"]
    PR["manthan-providers<br/>ModelProvider"]
    TO["manthan-tools<br/>Tool"]
    PE["manthan-permissions<br/>PermissionEngine · ApprovalUi"]
    ST["manthan-store<br/>SessionStore · TranscriptStore · MemoryLoader"]
    CO["manthan-agent-core<br/>Agent · ThreadHandle · AgentConfig"]
    CLI["manthan-cli<br/>binary manthan"]
    AP --> MP
    PR --> AP
    PR --> MP
    TO --> AP
    PE --> AP
    ST --> AP
    CO --> PR & TO & PE & ST
    CLI --> CO
```

</details>

| Crate | Owns | Internal dependencies | Owner |
|---|---|---|---|
| `manthan-agent-protocol` | `Thread`, `Turn`, `TurnStatus`, `ModelRef`, `ForkPoint`, `Item`, `ItemKind`, `UserContent`, `ToolCall`, `ToolResult`, `ToolOutput`, `Truncation`, `ApprovalRequest`, `ApprovalPrompt`, `ApprovalDetail`, `ApprovalDecision`, `ApprovalOutcome`, `ContextSummary`, `TodoItem`, `TodoStatus`, `EventEnvelope`, `Event`, `ItemDelta`, `Op`, `ThinkingLevel`, `UserInput`, `AgentError`, `AgentErrorCode`, `Usage`, `ContextUsage`, `PermissionMode`, `ToolSpec`, `ToolKind`, `PermissionTarget`, `PathAccess`, ids | `manthan-protocol` only | coordinator |
| `manthan-providers` | `ModelProvider`, `ModelCapabilities`, `PromptCache`, `ModelInfo`, `TokenCount`, `ProviderStream`, `ChatRequest`, `Message`, `Role`, `ContentBlock`, `CachePoint`, `ToolChoice`, `ReasoningEffort`, `ProviderEvent`, `StopReason`, `ProviderError`, `ProviderConfig`, `ProviderKind`, `ModelOverrides` | agent-protocol, `manthan-protocol` (OpenAI wire types) | 2.A |
| `manthan-tools` | `Tool`, `ToolContext`, `ToolError`, `ToolsConfig`, built-in tools | agent-protocol, (`manthan-os` when needed) | 2.B |
| `manthan-permissions` | `PermissionEngine`, `ApprovalUi`, `PermissionRequest`, `PermissionDecision`, `AskPrompt`, `DenyReason`, `Rule`, `RuleEffect`, `RuleSource`, `PermissionError`, `SettingsFile`, `PermissionSettings`, `SettingsLayer` | agent-protocol, (`manthan-os`) | 2.C |
| `manthan-store` | `SessionStore`, `TranscriptStore`, `MemoryLoader`, `SessionMeta`, `NewSession`, `SessionPatch`, `SessionFilter`, `SearchHit`, `TranscriptEntry`, `MemoryFile`, `MemoryScope`, `ManthanHome`, `ProjectKey`, `StoreError` | agent-protocol, (`manthan-os`) | 2.D |
| `manthan-agent-core` | `Agent`, `ThreadHandle`, `AgentDeps`, `ThreadOptions`, `AgentConfig`, `ServerConfig`, `ContextConfig`, `UiConfig`, prompts in `prompts/` | providers, tools, permissions, store | 2.E |
| `manthan-cli` | binary `manthan`, TUI, `exec`, `login`, config loading, `ApprovalUi` impl | agent-core (and any agent crate below it, to build the parts) | 2.F |
| `evals/` | task suite, runner, baselines | runs the `manthan` binary | 2.G |

Rules: the graph stays a DAG. Providers, tools, permissions and store never depend on each other
or on core; what they share lives in `manthan-agent-protocol`. No agent crate depends on a
server crate other than `manthan-protocol` (and `manthan-os` for OS glue, ADR-0017).

Each crate lists the pre-approved external dependencies its workstream will use in a
`reserved_deps` module (`use x as _;`), so `Cargo.lock` already holds them and parallel
workstreams do not race on it. Delete a line once the dependency is really used.

## Protocol (`manthan-agent-protocol`)

**Thread** = one session in one working directory (`project_root`, `cwd`, `title`, `model`,
`mode`, `forked_from`). **Turn** = one user request and all the work for it (`status`:
`in_progress`, `completed`, `interrupted`, `failed`; `model`; summed `usage`; `error`). **Item**
= `{id, turn_id, created_at}` plus one kind, flattened next to them:

| `type` | Fields | Meaning |
|---|---|---|
| `user_message` | `content: [UserContent]` (`text`, `mention {path}`) | What the user typed, or a steer |
| `assistant_text` | `text` | Markdown for the user |
| `reasoning` | `text`, `signature?` | Visible thinking; the signature goes back to the provider unchanged |
| `tool_call` | `call_id`, `tool`, `input` | The model asked for a tool |
| `tool_result` | `call_id`, `output {content, is_error, truncation?}`, `duration_ms` | What the model gets back; `truncation {handle, total_lines, omitted_lines, total_bytes}` when spilled |
| `approval_request` | `approval_id`, `call_id`, `prompt` | What the user was asked |
| `approval_decision` | `approval_id`, `call_id`, `decision` | The answer (`allow_once`, `allow_session {rule}`, `allow_always {rule}`, `edit_then_allow {input}`, `deny {note?}`) |
| `error` | `error {code, message}` | A failure shown to the user |
| `context_summary` | `text`, `replaces_through`, `tokens_before`, `tokens_after` | Compaction replaced older items in the model's context |

`ApprovalPrompt` = `{tool, kind, target, summary, reason, detail, suggested_rules}`; `detail` is
`command {command, cwd}`, `file_change {path, diff}`, `fetch {url}` or `input {input}`.

**Events** travel as `EventEnvelope {thread_id, seq, at, event}`; `seq` starts at 0 per thread
and has no gaps. Kinds: `thread_started`, `turn_started`, `item_started`, `item_delta` (`text`,
`reasoning`, `tool_input`, `tool_output`), `item_completed`, `approval_requested`, `todos_updated`,
`token_usage {last, turn_total, context {used_tokens, limit_tokens, exact}}`, `compacted`,
`mode_changed`, `model_changed`, `warning`, `turn_completed {status, usage, error?}`. Per item:
`item_started`, deltas, `item_completed` (non-streamed items may send only `item_completed`).
Every turn ends with exactly one `turn_completed`. `manthan exec --output stream-json` prints one
envelope per line. `manthan exec` exits `2` when the turn failed with `provider_auth` (a login or
API key the provider rejected), the same as for a missing login; the error ends with the next
step (`run manthan login to sign in again`, `check the API key in <VAR>`, or set `api_key_env`).

**Ops** (client to thread): `start_turn {input}`, `steer {input}`, `interrupt`, `approve
{approval_id, decision}`, `set_mode`, `set_model`, `compact {instructions?}`, `clear`.

**Shared tool vocabulary**: `ToolSpec {name, description, input_schema}`; `ToolKind` = `read`,
`edit`, `execute`, `network`, `internal`; `PermissionTarget` = `none`, `paths {paths, access:
read|write}`, `command {command, cwd}`, `url {url}`.

JSON samples of every kind: `crates/manthan-agent-protocol/tests/fixtures/`; the round-trip test
fails if a tag is renamed or a kind has no sample.

### Codex mapping (Phase 4 app-server)

The Phase 4 JSON-RPC app-server maps these types one to one onto the Codex app-server (v2) thread
/turn/item protocol; Manthan keeps snake_case JSON internally and the adapter renames. Names below
are Codex's as of the v2 docs; re-check them when Phase 4 starts.

| Manthan | Codex app-server |
|---|---|
| `Agent::start_thread` / `resume_thread` / `fork_thread` | `thread/start`, `thread/resume`, `thread/fork` |
| `Op::StartTurn` / `Steer` / `Interrupt` | `turn/start`, `turn/steer`, `turn/interrupt` |
| `Event::ThreadStarted`, `TurnStarted`, `TurnCompleted` | `thread/started`, `turn/started`, `turn/completed` |
| `Event::ItemStarted` / `ItemCompleted` | `item/started`, `item/completed` |
| `ItemDelta::Text` / `Reasoning` / `ToolOutput` | `item/agentMessage/delta`, `item/reasoning/textDelta`, `item/commandExecution/outputDelta` |
| `ItemKind::UserMessage`, `AssistantText`, `Reasoning` | items `userMessage`, `agentMessage`, `reasoning` |
| `ToolCall` + `ToolResult` of `bash` | item `commandExecution` (command, output, exit status) |
| `ToolCall` + `ToolResult` of `write`/`edit` | item `fileChange` |
| other tools (and MCP tools in Phase 4) | item `mcpToolCall` / dynamic tool call |
| `ContextSummary` | item `contextCompaction` |
| `Event::ApprovalRequested` + `Op::Approve` | server request `item/commandExecution/requestApproval` or `item/fileChange/requestApproval` and its response |
| `ApprovalDecision::AllowOnce` / `AllowSession` / `Deny` | `accept` / `acceptForSession` / `decline` (`AllowAlways`, `EditThenAllow` are Manthan extensions) |
| `Event::TokenUsage`, `TodosUpdated` | `thread/tokenUsage/updated`, `turn/plan/updated` |

The ACP adapter (Phase 5) maps the same way: `start_turn` = `session/prompt`, `item_delta` =
`session/update` chunks, `approval_requested` = `session/request_permission`.

## Providers (`manthan-providers`, 2.A)

`ModelProvider`: `name()`, `list_models()`, `capabilities(model)`, `stream_chat(ChatRequest) ->
ProviderStream`, `count_tokens(&ChatRequest) -> TokenCount {tokens, exact}`.

- `ChatRequest {model, system: [String], messages: [Message], tools: [ToolSpec], tool_choice,
  max_output_tokens?, temperature?, reasoning?, cache_points: [CachePoint]}`. `Message {role:
  user|assistant, content: [ContentBlock]}`; blocks `text`, `reasoning {text, signature?}`,
  `tool_use {id, name, input}`, `tool_result {id, content, is_error}`.
- `ProviderEvent`: `text_delta`, `reasoning_delta`, `reasoning_signature`, `tool_call_start
  {index, id, name}`, `tool_call_delta {index, json}`, `tool_call_end {index}`, `usage`, `stop
  {reason}`. `StopReason`: `end_turn`, `tool_use`, `max_tokens`, `stop_sequence`,
  `content_filter`, `other {reason}`. Exactly one `stop` ends a successful stream.
- Retries: `providers.<name>.max_retries` is the one retry count (`0` = no retry at all). The
  provider retries failures before the first event (408/429/5xx, `Retry-After`, connection
  errors) inside `stream_chat`. The agent retries only a stream that broke after it started and
  before anything was shown, and never a call that already failed before streaming;
  `[agent] stream_retries` is optional and, when set, overrides the count for broken streams only.
  A stream event that does not parse is `ProviderError::Protocol`: not transient, never retried,
  and its message quotes the start of what came. A stream cut off before its end (no
  `finish_reason` / `message_stop`) is `Unavailable` and may be retried. Dropping the stream
  cancels the request.
- `ModelCapabilities {context_window, max_output_tokens, vision, tool_calling,
  parallel_tool_calls, reasoning, prompt_cache: none|automatic_prefix|breakpoints}`; provider
  values with `[providers.<name>.models."<id>"]` overrides applied.
- Token counting: Manthan Server `POST /tokenize` (exact), Anthropic `count_tokens` (exact),
  OpenAI and others an estimate (`exact: false`) until a tokenizer endpoint is configured.
- `ProviderError`: `Auth`, `RateLimited {retry_after}`, `Unavailable`, `ContextLength`,
  `InvalidRequest`, `UnknownModel`, `Protocol`, `Unsupported`, `Config`.
- 2.A adds: `pub fn build(name: &str, config: &ProviderConfig, credentials: &Credentials) ->
  Result<Arc<dyn ModelProvider>, ProviderError>` (the `Credentials` type is 2.A's: the stored
  device-login token for `manthan-server`, else the env variable named by `api_key_env`).
- SSE: write a bounded incremental decoder in the crate, following
  `crates/manthan-backends/src/sse.rs` (data-only is enough: Anthropic repeats the event name in
  the JSON `type`). No SSE crate was added (see § Dependencies).
- Fake: `testing::ScriptedProvider` (replays scripted event lists, records requests, estimates
  tokens as chars / 4).

## Tools (`manthan-tools`, 2.B)

`Tool`: `name()`, `description()`, `input_schema()`, `kind()`, `is_read_only()` (default: kind
is `read`), `permission_target(&input, &ctx) -> PermissionTarget`, `preview(&input, &ctx) ->
Option<ApprovalDetail>` (default `None`; `edit`/`write` return the diff, `bash` the command),
`run(input, ctx) -> Result<ToolOutput, ToolError>`, `spec()`.

- `ToolContext {thread_id, call_id, project_root, cwd, spill_dir, cancel, progress, todos,
  config}`. `cancel` fires on interrupt; `progress` carries live output for `ItemDelta::ToolOutput`.
- Errors the model can act on (file not found, non-unique `edit` match) are `Ok(ToolOutput
  {is_error: true})` with a message written for the model. `ToolError` (`InvalidInput`,
  `Cancelled`, `Timeout`, `Internal`) is for the rest; core turns it into an error result.
- Built-in tools and their kind / target: `read` (read / paths read), `write` and `edit` (edit /
  paths write), `glob` and `grep` (read / paths read: the search root), `bash` (execute /
  command), `web_fetch` (network / url), `todo` (internal / none).
- Output discipline: above `tools.max_output_bytes` the output is saved under `spill_dir`; the
  model gets `head_lines` + `tail_lines` + "N lines omitted, read with handle X", and
  `ToolOutput.truncation` is set. `read` accepts the handle.
- 2.B adds: `pub fn builtin(config: Arc<ToolsConfig>) -> Vec<Arc<dyn Tool>>`.
- Fake: `testing::FakeTool`, `testing::context(root)`.

## Permissions (`manthan-permissions`, 2.C)

`PermissionEngine` (sync, in memory): `check(&PermissionRequest) -> PermissionDecision`,
`record(&request, &ApprovalDecision)`, `mode()`, `set_mode(mode)`, `rules()`, `remove_rule(&rule)`.
`ApprovalUi` (async): `ask(ApprovalRequest) -> ApprovalDecision`; dropping the future abandons the
question.

- `PermissionRequest {tool, kind, target, input, project_root}`. `PermissionDecision` = `Allow
  {rule?}` | `Ask(AskPrompt {reason, suggested_rules})` | `Deny(DenyReason {message, rule?})`.
- Order (§11.4): org policy (server flags, below) → deny rules → ask rules → allow rules and
  session approvals → mode default. Deny always wins. A `command` target is split into its
  sub-commands (`&&`, `||`, `;`, `|`, subshells, `$(...)`); the call is allowed only if every
  sub-command is; any denied sub-command denies the call. Unparseable commands ask.
- Mode defaults (§11.1, §11.3): `plan` allows `read`/`internal` and denies the rest; `default`
  allows reads inside the project and `internal`, asks for everything else; `accept-edits` also
  allows `edit` inside the project; `bypass` allows everything except deny rules and sensitive
  paths. Sensitive paths (`.env*`, `~/.ssh`, key chains, credential files including
  `~/.manthan/credentials.json`) are denied by built-in rules unless an allow rule names them.
- `record`: `allow_session` keeps the rule for the session; `allow_always` appends it to
  `<project>/.manthan/settings.json` (§11.2); the others change nothing.
- `set_mode(Bypass)` fails with `ModeNotAllowed` unless `MANTHAN_CLI_ALLOW_BYPASS=1` is set and
  the server flag `agent.bypass_mode_allowed` is not false.
- 2.C adds: `pub fn load(home: &Path, project_root: &Path, cli: CliRules, policy: OrgPolicy) ->
  Result<Arc<dyn PermissionEngine>, PermissionError>` (`CliRules` and `OrgPolicy` are 2.C's types).
- Fakes: `testing::StaticPermissionEngine`, `testing::ScriptedApprovalUi`.

### Rule syntax

`Tool` or `Tool(specifier)`; tool names match case-insensitively (`Bash` = `bash`).

| Rule | Matches |
|---|---|
| `Bash(npm test)` | exactly that command (after whitespace normalisation) |
| `Bash(npm test:*)` | the command `npm test` with any further arguments |
| `Edit(src/**)`, `Write(...)`, `Read(./.env)` | paths, gitignore-style globs (globset); relative to the project root, `~/` = home, `//` = absolute |
| `WebFetch(domain:example.org)` | URLs on that host (and subdomains when written `*.example.org`) |
| `Glob`, `Grep`, `Todo`, ... | every call of that tool |

`Edit(...)` also covers `write`. A path rule matches the normalised absolute path (no `..`); a
target outside the project and outside `additionalDirectories` never matches a project-relative
allow rule.

## Store (`manthan-store`, 2.D)

`SessionStore`: `create`, `get`, `list(filter)`, `update(id, patch)`, `fork(ForkPoint, new_id,
at)`, `search(query, filter) -> [SearchHit]`, `index(id, items)`. `TranscriptStore`:
`append(thread, entries)`, `load(thread)`. `MemoryLoader`: `load(project_root)`,
`load_directory(project_root, dir, already)`.

- Layout (`ManthanHome`, root `~/.manthan` or `MANTHAN_CLI_HOME`; created owner-only through
  `manthan-os`): `config.toml`, `settings.json`, `AGENTS.md`, `credentials.json`, `sessions.db`
  (SQLite + FTS5 over user and assistant text), `projects/<project-key>/sessions/<thread-id>.jsonl`,
  `projects/<project-key>/outputs/` (spilled tool outputs). `ProjectKey` = slug of the root's
  last component + `-` + the first 8 hex chars of SHA-256 of the absolute root path.
- Transcript: one `TranscriptEntry` JSON object per line, append-only, first line `thread`;
  then `turn_started`, `item`, `turn_completed`, `mode_changed`. A `turn_completed` entry may
  carry `context` (`used_tokens`, `limit_tokens`, `exact`), the fill the turn last reported;
  `manthan resume` fills the context meter from it, and older transcripts without it still load.
  A torn last line is skipped with a warning. The transcript is the source of truth; the database is an index that can be rebuilt.
- Memory (§10.3): user `~/.manthan/AGENTS.md`, project `<root>/AGENTS.md` and `<root>/CLAUDE.md`,
  directory `AGENTS.md` files when the agent first touches a directory. `@path` imports are
  expanded inline, relative to the importing file, at most `context.max_import_depth` deep, cycles
  cut with a note, imports outside the project and home refused.
- 2.D adds: `SqliteSessionStore::open(&ManthanHome)`, `JsonlTranscriptStore::new(ManthanHome)`,
  `FsMemoryLoader::new(ManthanHome, max_import_depth)`, `ProjectKey::for_root(&Path)`.
- Fakes: `testing::MemoryStore` (both store traits), `testing::StaticMemoryLoader`.

## Agent core (`manthan-agent-core`, 2.E)

`Agent`: `start_thread(ThreadOptions)`, `resume_thread(id, options)`, `fork_thread(ForkPoint,
options)`, each returning `Arc<dyn ThreadHandle>`. `ThreadHandle`: `id()`, `submit(Op)`,
`subscribe() -> stream of EventEnvelope`, `shutdown()`. `ThreadOptions {cwd, project_root, model,
mode}`. `AgentDeps {providers, tools, permissions, approvals, sessions, transcripts, memory,
clock, home, config}`.

- Loop per ARCHITECTURE-PLAN §2.2: assemble context → `stream_chat` → for each tool call:
  `permission_target` → `PermissionEngine::check` → on `Ask`, `preview` + `ApprovalUi::ask` +
  `record` → `run` → append → repeat until the model stops. Read-only calls of one response run in
  parallel; the others run in order. Every call and answer is an item in the transcript.
- Context order, byte-stable across turns: system prompt (from `prompts/`), tool specs, memory
  files, compaction summary + pinned todos, then turns. Cache points after tools, system and the
  last compacted message.
- Token meter: `count_tokens` after each append; thresholds from `[context]`
  (`micro_compact_percent`, `compact_percent`) of the model's `context_window` minus
  `reserve_output_tokens`.
- `Op::Interrupt` cancels the stream and `ToolContext::cancel`, records what finished, and ends
  the turn `interrupted`. `Op::Steer` is queued and sent at the next model call.
- 2.E adds: `pub struct CoreAgent` with `CoreAgent::new(AgentDeps) -> Self` implementing `Agent`.
- Fakes: `testing::ScriptedAgent`, `testing::ScriptedThread`.

## CLI (`manthan-cli`, 2.F)

`manthan` (TUI), `manthan exec "<task>" [--output text|json|stream-json] [--allow RULE]...
[--deny RULE]... [--mode MODE]`, `manthan login [<server-url>]`, `manthan logout`, `manthan
status`, `manthan resume [<thread-id>]`, `manthan sessions list|search <query>`. Approvals in
`exec` come from rules and flags only (an `Ask` is a deny with a note). The CLI fetches
client-visible flags from `GET /v1/flags` at login and every `server.flags_refresh_secs`.

TUI answer keys (findings F6/F7, 2026-12-24): in the approval prompt only an unmodified `y`
allows once (`s` session, `a` always, `n`/Esc deny, `d` deny with a note, `e` edit; Ctrl+C
interrupts); Enter and Ctrl/Alt-modified letters answer nothing, and Enter shows "press y to
allow, n to deny". At "Trust this folder?" only an unmodified `y` trusts; `n`, Esc, Ctrl+C and
Ctrl+D are "don't trust" (stored like `n`). When the project's settings are not trusted, `a` is
recorded as `allow_session`, nothing is written, and the prompt says "This folder isn't
trusted, so 'always in this project' will last for this session only." In a trusted root with
no stored answer (no settings files yet, or `--trust-project`), writing the first "always" rule
to `.manthan/settings.local.json` also stores "trusted" for the root, so the user's own rule
does not cause a trust question next time.

## Config and settings files

Every setting below is configurable; none has a built-in endpoint, port or model.

**`~/.manthan/config.toml`** (`AgentConfig`, unknown keys are errors). Loaded by 2.F in this
order, later wins: built-in defaults → file → `MANTHAN_CLI_*` environment variables (e.g.
`MANTHAN_CLI_MODEL=manthan/<model-id>`; the server's config loader ignores this prefix, request
87) → command-line flags.

```toml
model = { provider = "manthan", model = "<model id from the server>" }   # no default

[server]
url = "https://<your server's public_url>"   # written by `manthan login <url>`
flags_refresh_secs = 300

[providers.manthan]
kind = "manthan-server"
base_url = "https://<your server's public_url>/v1"

[providers.anthropic]
kind = "anthropic"
base_url = "<Anthropic API base URL>"
api_key_env = "ANTHROPIC_API_KEY"
max_retries = 4
first_byte_timeout = 120              # seconds

[providers.anthropic.models."<model id>"]
context_window = 200000               # override what the provider reports

[context]
micro_compact_percent = 60
compact_percent = 85
reserve_output_tokens = 4096
keep_recent_turns = 2
max_import_depth = 5

[tools]
read_default_lines = 2000
read_max_line_chars = 2000
max_output_bytes = 30000
head_lines = 100
tail_lines = 100
bash_timeout_secs = 120
bash_max_timeout_secs = 600
# shell = "/bin/zsh"                  # default: $SHELL, else /bin/sh
web_fetch_max_bytes = 5242880
web_fetch_timeout_secs = 30
max_results = 500

[ui]
show_reasoning = true
color = true                          # NO_COLOR also turns colour off
```

**`settings.json` layers** (§11.5; `SettingsFile`, camelCase keys, unknown keys are errors):
`~/.manthan/settings.json` (user) → `<project>/.manthan/settings.json` (project, committed) →
`<project>/.manthan/settings.local.json` (local, git-ignored). Scalars: later layer wins. Rule
lists: merged from every layer, then session rules, then `--allow`/`--deny`. `/permissions`
lists each rule with its source.

```json
{
  "permissions": {
    "allow": ["Bash(npm test:*)", "Edit(src/**)"],
    "ask": ["Bash(git push:*)"],
    "deny": ["Read(./.env)", "WebFetch(domain:internal.example.org)"],
    "defaultMode": "default",
    "additionalDirectories": ["../shared-lib"]
  },
  "model": "manthan/<model id>",
  "env": { "CARGO_TERM_COLOR": "never" }
}
```

**Environment**: `MANTHAN_CLI_HOME` (home directory, default `~/.manthan`),
`MANTHAN_CLI_ALLOW_BYPASS=1` (permits `bypass` mode), `MANTHAN_CLI_*` config keys, the provider
key variables named by `api_key_env`, `NO_COLOR`.

**Server flags** (org policy, fetched from `GET /v1/flags`, client-visible): `agent.default_permission_mode`,
`agent.bypass_mode_allowed`, `agent.compaction.threshold` (ARCHITECTURE-PLAN §12.3). They do not
exist on the server yet (request 92); until they do, the CLI uses its local settings.

**Credentials**: `~/.manthan/credentials.json`, owner-only, one entry per server URL (access and
refresh token from the device flow). Never printed, logged or placed in a transcript.

## Dependencies

Pre-approved in the root `[workspace.dependencies]` for Phase 2 (2.0). `cargo deny check` passes
with all of them in the graph; new build scripts were read and listed in `deny.toml`.

| Crate | Version | Licence | User | Why |
|---|---|---|---|---|
| ratatui | 0.30 | MIT | 2.F | Terminal UI widgets and layout; the standard Rust TUI library |
| crossterm | 0.29 | MIT | 2.F | Terminal backend for ratatui (raw mode, keys, Windows console) |
| pulldown-cmark | 0.13 | MIT | 2.F | Parse streamed markdown for rendering (default features off) |
| similar | 3.3 | Apache-2.0 | 2.B, 2.F | Unified diffs for edit previews and the diff view |
| portable-pty | 0.9 | MIT | 2.B | Persistent shell in a PTY on macOS, Linux and Windows (ConPTY) |
| strip-ansi-escapes | 0.2 | Apache-2.0 OR MIT | 2.B | Clean PTY output before the model sees it |
| grep-searcher, grep-regex, grep-matcher | 0.1.17, 0.1.14, 0.1.9 | Unlicense OR MIT | 2.B | ripgrep's search libraries for `grep` (newest releases need Rust 1.96; workspace MSRV is 1.94) |
| ignore | 0.4 | Unlicense OR MIT | 2.B | gitignore-aware parallel walking for `glob` and `grep` |
| globset | 0.4 | Unlicense OR MIT | 2.B, 2.C | Glob patterns for `glob` and path rules |
| tree-sitter, tree-sitter-bash | 0.27, 0.25 | MIT | 2.C | Full bash grammar to split commands into sub-commands (Codex does the same); compiles bundled C |
| htmd | 0.8 | Apache-2.0 | 2.B | HTML to markdown for `web_fetch` (html5ever based) |
| schemars | 1.2 | MIT | 2.B | Derive tool input JSON Schemas from the input structs |
| reqwest (existing) | 0.13 | MIT OR Apache-2.0 | 2.A, 2.B, 2.F | HTTP with rustls and streaming bodies |
| sqlx (existing, SQLite bundled) | 0.9 | MIT OR Apache-2.0 | 2.D | Session index; the bundled SQLite has FTS5 (`manthan-store/tests/fts5.rs`) |
| tokio, tokio-util, futures, async-trait, serde, serde_json, thiserror, url, figment, toml, clap, sha2, tracing, tracing-subscriber (existing) | | MIT / Apache-2.0 | all | As in Phase 1 |

New duplicate versions, each skipped in `deny.toml` with a reason: `bitflags` 1 and `thiserror` 1
(via portable-pty), `itertools` 0.14 (via ratatui).

Considered and not added: `eventsource-stream` (pulls `nom` 7 beside `nom` 8; a 100-line decoder
is enough), `rusqlite` (a second `libsqlite3-sys` conflicts with sqlx's `links`), `insta` (more
duplicates; golden files + `pretty_assertions` do), `keyring` (needs D-Bus system libraries on
Linux; credentials use an owner-only file), `html2md` (GPL), `tiktoken-rs` (exact counts come
from the provider; others estimate).
