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
| `evals/` | task suite, runner (`evals/runner`, crate `manthan-evals`), baselines | agent-core and the crates below it (agent-protocol, providers, permissions, store), driven as a library the way `manthan exec` does, which gives exact per-event counts; running the `manthan exec` binary stays a later option (request 113) | 2.G |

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
`suggested_rules` has one rule per sub-command that needed approval (`a && b`), but
`allow_session` and `allow_always` carry one `rule`. The TUI answers with the first rule and
records the others with the engine itself (`PermissionEngine::record`, request rebuilt from the
prompt), so the same command does not ask again (request 117; a `rules: [String]` field is left
for later, § Left for later).

Tool call ids: a call id that the provider leaves empty or repeats within a thread is replaced
by core with `<id>_<item id>`, and results pair by that id. Mentions (`@path`) attach regular
files only, read up to `tools.max_output_bytes`, after a `read` permission check (a denied path
is not attached). The attached text lives in memory only: after `resume_thread` or
`fork_thread` the model no longer sees it (request 111, § Left for later).

**Events** travel as `EventEnvelope {thread_id, seq, at, event}`; `seq` starts at 0 per thread
and has no gaps. Kinds: `thread_started`, `turn_started`, `item_started`, `item_delta` (`text`,
`reasoning`, `tool_input`, `tool_output`), `item_completed`, `approval_requested`, `todos_updated`,
`token_usage {last, turn_total, context {used_tokens, limit_tokens, exact}}`, `compacted`,
`mode_changed`, `model_changed`, `output_style_changed {name}`, `warning`, `turn_completed {status, usage, error?}`. Per item:
`item_started`, deltas, `item_completed` (non-streamed items may send only `item_completed`).
Every turn ends with exactly one `turn_completed`. `manthan exec --output stream-json` prints one
envelope per line. `manthan exec` exits `2` when the turn failed with `provider_auth` (a login or
API key the provider rejected), the same as for a missing login; the error ends with the next
step (`run manthan login to sign in again`, `check the API key in <VAR>`, or set `api_key_env`).

**Ops** (client to thread): `start_turn {input}`, `steer {input}`, `interrupt`, `approve
{approval_id, decision}`, `set_mode`, `set_model`, `set_output_style {name}`, `compact {instructions?}`, `clear`.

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
- Token counting: Manthan Server `POST <base_url>/tokenize` (exact, reads `prompt_tokens`),
  Anthropic `count_tokens` (exact), OpenAI and others an estimate (`exact: false`) until a
  tokenizer endpoint is configured. The server has no tokenize route yet (request 99, § Left for
  later): on 404 or 405 the provider estimates and stops asking for the rest of the process.
- `ProviderError`: `Auth`, `RateLimited {retry_after}`, `Unavailable`, `ContextLength`,
  `InvalidRequest`, `UnknownModel`, `Protocol`, `Unsupported`, `Config`.
- `ProviderConfig` (one `[providers.<name>]` table): `kind`, `base_url`, `api_key_env`,
  `headers`, `first_byte_timeout` (seconds, 120), `max_retries` (4), `retry_initial_backoff_ms`
  (500; doubles per attempt with jitter, a `Retry-After` replaces it), `retry_max_backoff_ms`
  (8000), `retry_max_wait_secs` (60: a longer `Retry-After` fails at once with `RateLimited
  {retry_after}`), `prompt_cache` (true: Anthropic `cache_control` at the `CachePoint`s; false
  sends none), `think_tags` (true: a `<think>…</think>` at the start of an OpenAI-format answer
  is read as reasoning), `models` (per-model overrides). `base_url` includes the API version
  path for every kind (`…/v1`, Anthropic too). `headers` may not carry secrets: `authorization`,
  `proxy-authorization`, `x-api-key`, `api-key`, `x-goog-api-key` and `cookie` are refused
  (keys come from the environment or the login).
- `Credentials` = `None` | `ApiKey(Secret)` | `Token(Arc<dyn TokenSource>)` (`token()`, and
  `refresh()` called once on a 401); `Credentials::from_env(&config)` reads `api_key_env`.
  `anthropic::API_VERSION` = `2026-10-21`; a configured `anthropic-version` header replaces it.
  Anthropic `redacted_thinking` blocks are dropped (only older models send them; current ones
  send `thinking` with signatures, which are carried). Adding them later is additive (request 101).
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

What the built-in tools do where the lines above are silent (requests 103, 105, 109):
- `read` input is `{path | handle, offset?, limit?}`; a handle passed as `path` is accepted too.
  Reading a handle has target `none`.
- Changed files (`tools.check_file_changed`, default true): `edit` and `write` refuse a file that
  changed on disk (mtime and length) since this thread last read it; a file never read is not
  checked. The state is keyed by thread inside one `builtin()` set, so `read`, `write` and `edit`
  must come from the same `builtin()` call (core's `builtin_tools` does this).
- `bash`: one shell per `thread_id`, started without rc files (`bash --noprofile --norc`, `zsh
  -f`, plain `sh`). Before every command it removes all aliases and turns alias expansion off;
  shell functions still persist between calls, which is why the permission engine asks before a
  function definition. A timeout is `Ok(is_error: true)` with the partial output and a note (the
  shell restarts in its last directory), not `ToolError::Timeout`, so the model sees what ran; a
  non-zero exit is `is_error: true` with `[exit code N]`. Variables matching
  `tools.bash_env_remove` are not passed to the shell (default `MANTHAN_*`, `*_API_KEY`,
  `*_API_TOKEN`, `*_ACCESS_TOKEN`, `*_SECRET_KEY`); core appends each provider's `api_key_env`
  (`effective_tools_config`). `BashTool::close(&ThreadId)` ends a thread's shell.
- `web_fetch` timeouts are `ToolError::Timeout`. Redirects are followed only within the same host
  and port; a redirect elsewhere is reported to the model, so a `WebFetch(domain:x)` approval
  never reaches another host. With `tools.web_fetch_allow_private_hosts = false` (default) a host
  name that resolves to a loopback, private or link-local address is refused; IP literals and
  `localhost` written in the URL still work.
- `grep` and `glob` skip secret-looking files below the search root
  (`tools.search_skip_sensitive`, default true; the permission engine only sees the root). The
  list is `manthan_tools::sensitive::{NAMES, PATHS}`, a copy of the permission engine's built-in
  denies that must be kept in step by hand (one shared list is left for later).
- A `paths` target lists the path as given and, when a symlink makes it land elsewhere, also the
  resolved path (a dangling final link followed). The permission engine allows the call only if
  every listed path is allowed.
- Tool descriptions sent to the model live in `crates/manthan-agent-core/prompts/v1/tools/*.md`;
  the `DESCRIPTION` constants in `manthan-tools` are a fallback for other users of the crate and
  should say the same.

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
  the project layer named by `ALWAYS_ALLOW_LAYER` (`SettingsLayer::Project`,
  `<project>/.manthan/settings.json`, §11.2); the others change nothing. The CLI does not use that
  target: its `approval::LocalAlways` wrapper writes "always allow in this project" to the
  git-ignored `<project>/.manthan/settings.local.json` itself and records the rule with the
  engine as a session approval, so one person's approval is never committed for the team
  (requests 93 and 115, kept as recommended in the Phase 2 report). Until the next start
  `/permissions` lists such a rule as "this session". In a folder that is not trusted, "always"
  lasts for the session only (§ CLI).
- Project trust (requests 106 and 116): `LoadOptions::trust_project_settings` (default true).
  When false, `<project>/.manthan/settings.json` and `settings.local.json` may only tighten (deny
  and ask rules, plan mode), their `model` is ignored, and `env` from them is ignored. Names for
  which `dangerous_var` is true are refused from any file. Independent of trust, an allow rule
  from a project file never unlocks a built-in sensitive deny.
- Semantics from the review (request 107): (1) a built-in sensitive deny is overridden only by an
  exact allow rule from the user file, the command line or a session approval, and only if it
  names every path form the deny matched, symlinks not followed (naming a link does not unlock
  its target); (2) `accept-edits` still asks before writing under `.git`, `.manthan`, `.claude`,
  `.vscode`, `.idea` inside the project and anywhere in the Manthan home, and a command allow
  rule does not cover a redirection there; (3) bash arithmetic on non-literal text (`(( ))`,
  `for (( ))`, `$(( name ))`, `$[ ]`, `[[ -eq/-v ]]` on non-numbers, `${!x}`, `${a[i]}`,
  `${x:off}` with names, `a[i]=`) counts as "program not known" (ask even in bypass, deny in
  plan); `printf -v`, `declare/local -n/-i`, `PATH[0]=`, aliases and function definitions are
  shell-state changes and ask; (4) one check resolves at most 1000 path words and lists at most
  20000 directory entries; later paths count as known only at run time, and an allow rule never
  covers a command whose paths are known only at run time; (5) the built-in denies include
  `*.key`, `*.p12`, `*.pfx`, `/etc/master.passwd` and `~/.vault-token`; (6) `check` reads file
  metadata and lists directories (bounded as in 4), so core may move it to `spawn_blocking` if
  a slow network file system shows up; (7) settings files spell the mode `accept-edits` only
  (Claude Code's `acceptEdits` is not accepted).
- Core computes each call's permission target right before its batch runs, after earlier
  mutating calls of the same response ran (a symlink made by an earlier `bash` call changes the
  resolved target); an `edit_then_allow` input is targeted and checked again.
- `set_mode(Bypass)` fails with `ModeNotAllowed` unless `MANTHAN_CLI_ALLOW_BYPASS=1` is set and
  the server flag `agent.bypass_mode_allowed` is not false.
- 2.C adds: `pub fn load(home: &Path, project_root: &Path, cli: CliRules, policy: OrgPolicy) ->
  Result<Arc<dyn PermissionEngine>, PermissionError>` (`CliRules` and `OrgPolicy` are 2.C's types).
- Loading (request 108): besides `load`, the crate exports `RuleEngine::load(LoadOptions, ..)`,
  where `LoadOptions` names the user home and the bypass flag explicitly (tests and the CLI pass
  them, so tests never read the real home) and `inspect_fs` (default on); also
  `ALWAYS_ALLOW_LAYER`, `settings_path` and `default_manthan_home` (`MANTHAN_CLI_HOME`, else
  `~/.manthan`). `CliRules` is `{allow, ask, deny, mode}`; `OrgPolicy` is `{deny, ask,
  default_mode, bypass_mode_allowed}`. With `inspect_fs` on, `check` reads file metadata and
  directory listings, never file contents, to resolve symlinks and expand shell globs.
- Matching details (request 108): `plan` also allows commands it recognises as read-only (`ls`,
  `cat`, `git status`, ...) inside the project; deny and ask `WebFetch(domain:x)` rules also
  cover subdomains of `x`, while an allow rule needs `*.x` for them; deny and ask `Bash(...)`
  rules match the program by base name ignoring case, flags as a set and the rule's words as a
  subsequence; a command whose program or script is not known (`$X`, `bash script.sh`,
  `curl x | sh`, `git -c`) needs an exact (not `:*`) allow rule and asks even in `bypass`;
  `bypass` also asks when a file command's path is known only at run time; `Read(dir/**)` also
  covers `dir` itself; an allow rule for a command covers its redirections only inside the
  project.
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

`Edit(...)` also covers `write`, `notebook_edit` and `lsp_rename`; `Read(...)` also covers `lsp`. A path rule matches the normalised absolute path (no `..`); a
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
  `FsMemoryLoader::new(ManthanHome, max_import_depth)`, `ProjectKey::for_root(&Path)`. Also:
  `ManthanHome::{from_env, resolve, ensure, projects_dir, transcript_file}`, `HOME_ENV`
  (`MANTHAN_CLI_HOME`), `ProjectKey::for_absolute`, `JsonlTranscriptStore::{with_sync, path_of,
  home}`, `SqliteSessionStore::{with_transcripts, transcripts, close}`,
  `DEFAULT_MAX_MEMORY_BYTES` (128 KiB); `FsMemoryLoader::with_max_bytes` and
  `JsonlTranscriptStore::with_sync` take `context.max_memory_bytes` and `store.sync_transcripts`
  (core's `open_stores(&home, &config)` applies both, request 97).
- Where the lines above are loose (request 98): `TranscriptStore::load` of an unknown thread is
  `NotFound`; an `append` that starts a new file must begin with that thread's `thread` header,
  and a `thread` header is accepted only as the first entry of an empty transcript (`Corrupt`
  otherwise). A bad line other than the last is `Corrupt`. Transcripts are locked (exclusive for
  appends, shared for loads), so two processes can share a session. `SessionFilter.limit = 0`
  means no limit. `fork` to an item not in the transcript is `StoreError::Corrupt`; the fork's
  turns and usage are counted from the copied entries.
- Imports (request 98): project and directory memory may import only inside the project root
  (a repository is untrusted: `@~/.ssh/id_rsa` must not reach a provider); user memory also from
  `~/` and the Manthan home. `credentials.json` and `sessions.db` are never imported, nor are
  `.env*` files and files under `.ssh`, `.gnupg`, `.aws`, `.git`, `.docker` or `.kube`, in any
  scope (memory does not pass through the permission engine). A refused import becomes an inline
  note plus a log warning, not `StoreError::Import`. A project or directory `AGENTS.md` that is a
  link to outside the project is not read.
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
- 2.E adds: `pub struct CoreAgent` with `CoreAgent::new(AgentDeps) -> Self` implementing `Agent`,
  plus `CoreAgent::with_thread_resources` and `setup::{builtin_tools, open_stores,
  effective_tools_config, ThreadResource}` (request 110). `builtin_tools(&config)` takes every
  tool from one `manthan_tools::builtin()` call and swaps in a concrete `BashTool`, returned as a
  `ThreadResource`; `ThreadHandle::shutdown` calls its `close_thread` (`BashTool::close`), so
  `AgentDeps` did not change (request 104).
- Behaviour (request 110): `start_turn` during a turn is a steer. `compact` and `clear` run as a
  turn of their own (`turn_started` … `turn_completed`, with a `context_summary` item; `clear` is
  a summary with empty text and also empties the todos). `thread_started` is held back until the
  first subscriber or event, so it is always `seq` 0. A lagging subscriber's `warning` repeats
  the last `seq` it saw. Core retries a model call only when nothing of it was shown yet (a
  `warning` per retry), and on `ContextLength` compacts once and retries. An interrupt or broken
  stream records the partial text, completes cut-off tool calls with their raw input (sent to the
  provider as `{}`), and gives every call without a result an error result. `todos_updated` is
  sent after every `todo` call that succeeded or changed the list. A directory's `AGENTS.md` is
  appended to the result of the tool call that first touched the directory. The compaction
  summary keeps the files changed by edit tools and the todos pinned. `shutdown` waits for work
  submitted just before it.
- Fakes: `testing::ScriptedAgent`, `testing::ScriptedThread`.

## CLI (`manthan-cli`, 2.F)

`manthan` (TUI), `manthan exec "<task>" [--output text|json|stream-json] [--allow RULE]...
[--deny RULE]... [--mode MODE]`, `manthan login [<server-url>]`, `manthan logout`, `manthan
status`, `manthan resume [<thread-id>]`, `manthan sessions list|search <query>`. Approvals in
`exec` come from rules and flags only (an `Ask` is a deny with a note). The CLI fetches
client-visible flags from `GET /v1/flags` at login and every `server.flags_refresh_secs`.

More commands and options (requests 118, 139, 147):
- `manthan config init --provider NAME [--kind --base-url --api-key-env --default-model]`
  (prompts on a terminal), `manthan config path`; `exec --resume <thread id>`; `exec -` reads the
  task from stdin; `login [URL] --client-id` (default `manthan-cli`, the server's default
  `auth.device_flow.client_ids`) `--provider` (default `manthan`, the `[providers.<name>]` it
  writes). Global: `--config PATH` (also `MANTHAN_CLI_CONFIG`), `--ask RULE`,
  `--trust-project`, `--set KEY=VALUE` (repeatable, applied after `MANTHAN_CLI_*`); hidden
  `--exit-after-first-frame` (startup measurement). `login` rewrites `config.toml` from its parsed
  form, so comments in it are lost.
- Model order: `--model` > settings `model` (local, then project if trusted, then user) >
  `config.toml` / `MANTHAN_CLI_MODEL`.
- `exec` exit codes: 0 completed, 1 failed, 2 config or usage (and `provider_auth`, above), 130
  interrupted. `--output json` prints `{thread_id, status, result, usage, error, items}`; text
  mode prints assistant text on stdout and tool calls and denials on stderr.
- Trust: when a project root has `.manthan/settings.json` or `.manthan/settings.local.json` and
  no stored answer, the TUI asks once "Trust this folder?" and stores the answer per absolute
  root in `<home>/trusted-projects.json`; until trusted the engine loads with
  `trust_project_settings = false`. `manthan exec` never asks: a root is trusted only with a
  stored "yes" or `--trust-project`. Projects without such files are not asked about.
- TUI slash commands: `/init` (asks the agent to write or improve `AGENTS.md`), `/context`,
  `/status`, `/cost` (alias `/usage`; reads `GET /v1/me` plan and `usage_today`), `/doctor`
  (`GET /readyz`, `GET /v1/me`, the provider's model list, config parse, `git --version`),
  `/config [prefix]` and `/config set ui.<key> <value>` (writes only `[ui]` keys of
  `config.toml`), `/export [file]` (never overwrites), `/copy [all]` (OSC 52), `/diff`, `/review
  [target]`, `/memory` (`$VISUAL`/`$EDITOR` on `<root>/AGENTS.md`), `/rename <title>`
  (`SessionPatch.title`; refused before the first message, because core titles a session from
  it), `/login [url]`, `/logout`, `/version`, `/release-notes`, `/terminal-setup`, `/bug`, with
  aliases `/reset`, `/settings`, `/?`; plus `/clear`, `/compact`, `/model`, `/mode`,
  `/permissions`, `/thinking`, `/resume`, `/help`, `/exit` (`/quit`). Each optional command has
  its `[ui]` switch (§ Config).
- `!command` runs through a CLI-held `BashTool` (its own shell per session) after
  `PermissionEngine::check` and the approval prompt, exactly like an agent call; its output is
  sent as a separate text part (starting `[shell command run by the user]`) before the next
  message, with no protocol change.
- Input history: `<home>/projects/<key>/input-history.jsonl` (0600, at most `ui.history_size`
  lines, secret-looking lines dropped). Shift+Tab never cycles into `bypass`.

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
retry_initial_backoff_ms = 500        # doubles per attempt, up to retry_max_backoff_ms
retry_max_backoff_ms = 8000
retry_max_wait_secs = 60              # a longer Retry-After fails at once
prompt_cache = true                   # Anthropic cache_control at the cache points
think_tags = true                     # OpenAI-format only: leading <think>…</think> is reasoning

[providers.anthropic.models."<model id>"]
context_window = 200000               # override what the provider reports

[agent]
max_steps = 200                       # model calls in one turn
# stream_retries = 2                  # default: the provider's max_retries
retry_backoff_ms = 1000               # doubles per attempt
# max_output_tokens = 8192            # default: the model's own
# reasoning = "medium"                # default: the provider's
parallel_reads = true
auto_compact = true
cancel_grace_ms = 2000

[store]
sync_transcripts = true               # fsync each transcript append

[context]
micro_compact_percent = 60
compact_percent = 85
reserve_output_tokens = 4096
keep_recent_turns = 2
max_import_depth = 5
max_memory_bytes = 131072
summary_max_tokens = 2048
directory_memory = true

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
web_fetch_allow_private_hosts = false
max_results = 500
search_skip_sensitive = true
check_file_changed = true
bash_env_remove = ["MANTHAN_*", "*_API_KEY", "*_API_TOKEN", "*_ACCESS_TOKEN", "*_SECRET_KEY"]

[ui]
show_reasoning = false
color = true                          # NO_COLOR also turns colour off
suggestions = true
file_suggestions = true
file_index_limit = 20000
mode_cycle = true
save_history = true
history_size = 1000
multiline = true
paste_collapse_lines = 10
approval_key_delay_ms = 500
shell_mode = true                     # !command
# one switch per optional slash command, all true by default:
init_command = true
context_command = true
status_command = true
cost_command = true
doctor_command = true
config_command = true
export_command = true
copy_command = true
diff_command = true
review_command = true
memory_command = true
rename_command = true
login_command = true                  # /login and /logout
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
`MANTHAN_CLI_ALLOW_BYPASS=1` (permits `bypass` mode), `MANTHAN_CLI_CONFIG` (config file path),
`MANTHAN_CLI_MODEL` (`<provider>/<model>`), other `MANTHAN_CLI_*` config keys with `__` between
levels (`MANTHAN_CLI_CONTEXT__COMPACT_PERCENT=70`), the provider key variables named by
`api_key_env`, `NO_COLOR`. `HOME`, `ALLOW_BYPASS`, `CONFIG` and `MODEL` are the only
`MANTHAN_CLI_*` names that are not config keys.

**Server flags** (org policy, fetched from `GET /v1/flags`, client-visible): `agent.default_permission_mode`,
`agent.bypass_mode_allowed`, `agent.compaction.threshold` (ARCHITECTURE-PLAN §12.3). They do not
exist on the server yet (request 92); until they do, the CLI uses its local settings.

**Credentials**: `~/.manthan/credentials.json`, owner-only, one entry per server URL (access and
refresh token from the device flow). Never printed, logged or placed in a transcript. Shape:
`{"servers": {"<url>": {access_token, refresh_token, expires_at, user, logged_in_at}}}`,
written 0600 and atomically.

**Other files under the Manthan home** (request 118): `flags.json` (cached `GET /v1/flags` with
its etag, refreshed in the background at startup when older than `server.flags_refresh_secs`,
not polled again during a long session), `trusted-projects.json` (§ CLI), `manthan.log` (TUI logs
when `RUST_LOG` is set), `projects/<key>/input-history.jsonl`.

## Left for later

Accepted, not built; each is additive unless it says otherwise.
- `POST /v1/tokenize` on Manthan Server (request 99): same auth and model access as chat, body
  the chat request's `model`, `messages`, `tools`; answer `{"object": "tokenize", "model",
  "prompt_tokens"}` counted with the model's chat template as admission does. The provider
  already calls it and estimates until it exists.
- `user_message {content, attachments: [string]}` (request 111): record the text attached for
  `@path` mentions with the message (default empty, so old transcripts load) and replay it on
  resume and fork instead of losing it.
- `ApprovalDecision::AllowSession {rules}` / `AllowAlways {rules}` (request 117), accepting the
  old single `rule` when reading transcripts; the TUI's workaround (§ Protocol) then goes away.
- A default `Tool::close_thread` hook (request 110) to replace `ThreadResource`.
- One shared sensitive-path list in `manthan-agent-protocol` for the permission engine and the
  search tools (requests 105, 107). Until then `manthan_tools::sensitive` is kept in step by
  hand; it lacks `*.key`, `*.p12`, `*.pfx` and `.vault-token`, which the engine denies.
- An option to clear shell functions between `bash` calls (request 105); today the engine asks
  before a function definition.
- A `ContextUsage` breakdown (`system`, `tools`, `memory`, `history`, `attachments` tokens) and an
  `Op` that adds context without a turn, so `!command` output can be its own item (request 140).
- `Op::SetTitle` so `/rename` works before the first message (request 147).
- Reading `acceptEdits` as well as `accept-edits` in settings files (request 107).
- A `redacted_reasoning` block, event and item for Anthropic `redacted_thinking` (request 101),
  only if older models matter.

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

## Agent v1 additions (Phase 4 contract)

Added by the Phase 4 contract step (4.0, `docs/phases/PHASE-4-status.md`). Everything above
still holds. The details live in three new specs: [app-server.md](app-server.md) (JSON-RPC
protocol, schema generation), [agent-settings.md](agent-settings.md) (settings hierarchy,
permissions v1, auto mode, sandbox, `config.toml` sections, server flags) and
[agent-extensions.md](agent-extensions.md) (hooks, skills, commands, agents, plugins, MCP,
media). Decision records: ADR-0022 to ADR-0027.

### Crate homes (v1)

![agent-interfaces diagram 2](img/agent-interfaces-2.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart BT
    AP["manthan-agent-protocol<br/>+ sandbox policy · hooks · checkpoints<br/>questions · tasks · MCP status"]
    SE["manthan-settings<br/>settings hierarchy"]
    SB["manthan-sandbox<br/>Seatbelt · Landlock · AppContainer · proxy"]
    TO["manthan-tools"]
    MC["manthan-mcp<br/>client · config · server mode"]
    EX["manthan-extensibility<br/>hooks · skills · commands · agents · plugins"]
    ME["manthan-media<br/>images · PDF · Office · audio · video"]
    PE["manthan-permissions"]
    CO["manthan-agent-core<br/>+ subagents · checkpoints · memory"]
    AS["manthan-app-server<br/>JSON-RPC"]
    CLI["manthan-cli"]
    SE --> AP
    SB --> AP
    MC --> AP & TO
    EX --> AP & SE
    PE -. "4.B" .-> SE
    CO --> SE & SB & MC & EX & ME & PE & TO
    AS --> CO
    CLI --> AS & CO
```

</details>

| Crate | Owns | Internal dependencies | Owner |
|---|---|---|---|
| `manthan-settings` | `SettingsFile`, `PermissionsSection`, `HooksSettings`, `HookMatcher`, `HookHandler`, `SandboxSettings`, `SandboxNetworkSettings`, `MarketplaceSource`, `StatusLineSettings`, `SettingsSource`, `Layers`, `EffectiveSettings`, `Sourced`, `SettingsPaths`, `managed_settings_path`, `read_settings_file`, `SettingsError` | agent-protocol | 4.B |
| `manthan-sandbox` | `Sandbox`, `Mechanism`, `CommandSpec`, `SandboxError`, `detect`, `Unsupported`, `EgressProxy`, `ProxyHandle`, `DomainAllowList`, `SandboxConfig`, `LinuxMechanism`; fakes `RecordingSandbox`, `FakeProxy` | agent-protocol (`manthan-os` when needed) | 4.A |
| `manthan-mcp` | `McpClient`, `McpConnector`, `ClientHandlers`, `McpTool`, `ToolAnnotations`, `McpContent`, `McpCallResult`, `McpResource`, `McpPrompt`, `McpNotification`, `SamplingRequest`, `McpError`, `McpFile`, `McpServerConfig`, `OAuthSettings`, `McpScope`, `ScopedServer`, `McpConfig`, `tool_name`, `parse_tool_name`; fakes `FakeMcpClient`, `FakeConnector` | agent-protocol, tools | 4.C |
| `manthan-extensibility` | `hooks::{HookInput, HookEventData, HookOutput, HookSpecificOutput, HookPermission, HookRun, HookOutcome, HookRunner}`, `skills::{Skill, SkillFrontmatter}`, `commands::{SlashCommand, CommandFrontmatter}`, `agents::{AgentDefinition, AgentFrontmatter, ToolList}`, `plugins::{PluginManifest, MarketplaceIndex, MarketplaceEntry, PluginSource, PluginSignature, InstalledPlugin, PluginStore, tree_digest}`, `frontmatter`, `Source`, `ExtensionError`, `HooksConfig`, `SkillsConfig`, `CommandsConfig`, `PluginsConfig`; fake `ScriptedHookRunner` | agent-protocol, settings | 4.D (agents module: 4.E may extend) |
| `manthan-media` | `MediaKind`, `detect`, `MediaConverter`, `VisionFallback`, `Converted`, `Part`, `Range`, `ModelLimits`, `MediaError`, `MediaConfig`; fakes `NameOnlyConverter`, `LabelVision` | none | 4.G |
| `manthan-app-server` | `jsonrpc::{Message, RequestId, ErrorObject, ErrorCode, Version}`, `methods::*` (params and results of every method, `names`), `transport::{Connection, TransportError, read_line_message, write_line_message, MAX_MESSAGE_BYTES}`, `PROTOCOL_VERSION`; fake `testing::pair` | agent-protocol, agent-core | 4.H |
| `manthan-agent-core` (added) | `SubagentsConfig`, `CheckpointsConfig`, `MemoryConfig`, `AppServerConfig`, and the new `AgentConfig` sections | + settings, sandbox, mcp, extensibility, media | 4.E, 4.F (config file: coordinator) |

Rules: the graph stays a DAG. The new leaf crates never depend on core; core composes them.
`manthan-permissions` moves onto `manthan-settings` in 4.B (dotted edge). As in Phase 2, each
crate holds the dependencies its owner will use in a `reserved_deps` module until they are
used, so `Cargo.lock` already has them.

### Protocol additions (additive)

| Type | Module | Meaning |
|---|---|---|
| ids `CheckpointId` (`ckpt_`), `InputRequestId` (`inp_`), `TaskId` (`task_`) | `ids` | checkpoints, questions, background tasks |
| `SandboxPolicy {mode, writable_roots, deny_read, allow_temp, network}`, `SandboxMode` (`off`, `read_only`, `workspace_write`), `NetworkAccess` (`none`, `proxy {allow_domains}`, `full`), `SandboxStatus` (`available {mechanism}`, `unavailable {reason}`) | `sandbox` | the OS sandbox policy and state |
| `HookEventName` (PascalCase in JSON: `SessionStart` … `SessionEnd`, `ALL`), `HookRunStatus` (`succeeded`, `blocked`, `failed`, `timed_out`) | `hook` | hook events |
| `Checkpoint {id, turn_id, created_at, through_item, files}`, `RewindScope` (`files`, `conversation`, `both`) | `checkpoint` | rewind |
| `InputRequest {id, turn_id, source, message, options, schema?}`, `InputSource` (`ask_user {call_id}`, `mcp_elicitation {server}`), `InputResponse` (`accept {content}`, `decline`, `cancel`) | `input` | questions to the user |
| `BackgroundTask {id, kind, title, status, started_at, ended_at?, exit_code?}`, `TaskKind` (`shell`, `subagent`, `scheduled`), `TaskStatus`, `SubagentRun {thread_id, parent_call_id, agent, model, background, task_id?}` | `task` | background work and subagents |
| `McpServerStatus {name, scope, state, tools, message?}`, `McpServerState` (`starting`, `ready`, `needs_auth`, `failed`, `disabled`) | `mcp` | `/mcp` and clients |
| `UserContent::Image {source}`, `ImageSource` (`path`, `base64 {media_type, data}`, `url`) | `item` | images in user messages |
| events `hook_completed`, `checkpoint_created`, `rewound`, `input_requested`, `input_resolved`, `subagent_started`, `subagent_completed`, `task_updated`, `mcp_server_updated`, `title_changed` | `event` | as named |
| ops `rewind {checkpoint_id, scope}`, `provide_input {request_id, response}`, `set_title {title}`, `kill_task {task_id}` | `op` | as named (`set_title` settles request 147) |
| op `rewind_before {checkpoint_id, scope}`; `rewound` gains `before` (default `false`, left out when `false`) | `op`, `event` | rewind to the state before a checkpoint's turn (request 484) |

Every kind has a sample in `crates/manthan-agent-protocol/tests/fixtures/` (`events.jsonl`,
`ops.json`, new `user-content.json` and `sandbox-policies.json`); the round-trip test fails if a
tag is renamed. `PermissionMode::Auto` is not in the contract code: 4.B adds it with the
engine's matches (request 360). The remaining Phase 2 "Left for later" items stay there unless
a Phase 4 checklist item takes them.

Who emits what: core (4.E/4.F) emits every new event and handles every new op; the CLI (4.K)
and the app-server (4.H) display and send them; `hook_completed` comes from core's calls into
the hook runner (4.D); `mcp_server_updated` from core's MCP manager (4.C code, called by core).

### Checkpoints and rewind (requests 481, 484)

With `[checkpoints] enabled`, core takes a checkpoint after every turn that left at least one
item (`checkpoint_created`), also when the turn changed no file:

- A checkpoint covers one turn: `through_item` is its turn's last item, `files` the project
  files its file tools changed. Right before a file tool first writes a file in a turn, the
  file's content as it was then (or "absent", or "skipped" with a reason, e.g. larger than
  `max_file_bytes`) is stored in the project's shadow git repository under
  `~/.manthan/projects/<key>/checkpoints/`; at the end of the turn those contents become one
  commit. So a checkpoint stores the **before-images** of the files its turn touched. Shell
  commands are not tracked. The project's own git repository is never touched.
- `rewind {checkpoint_id: C, scope}` restores the state **after** C's turn: every file a later
  checkpoint touched goes back to its content before the first later turn that touched it
  (files those turns created are deleted); with the conversation in scope, the items after
  C's `through_item` leave the model's context (the transcript keeps them).
- `rewind_before {checkpoint_id: C, scope}` restores the state **before** C's turn: the same
  over C and every later checkpoint, and the conversation keeps only the items before C's
  turn. On the oldest checkpoint this undoes the session's first turn (the gap of request 484):
  the files as they were when the session started (as far as file tools changed them) and an
  empty conversation.
- Afterwards the later checkpoints are gone (C too for `rewind_before`): history stays linear,
  and a new turn takes a new checkpoint. `keep` drops the oldest checkpoints beyond that many;
  a dropped checkpoint cannot be named any more (`config` error), but `rewind_before` on the
  oldest kept one still restores the state before it.
- Both are refused while a turn runs and hold the thread like work, so messages sent
  meanwhile wait. Restoring reads every saved file first, so a failure restores nothing; a file
  that cannot be written is a `warning`. The model is told with its next message which files
  changed under it (or, for the conversation scope, which files keep changes it no longer
  sees).
- Transcript: each checkpoint is a `checkpoint` entry, each rewind a `rewound {checkpoint_id,
  scope, through_item}` entry naming the last item the conversation keeps: C's own
  `through_item` for `rewind`, any other item for `rewind_before`, and the reserved item id of
  the zero UUIDv7 (`item_0000000000e008000000000000`) when nothing is kept. Resume replays these;
  the session index (`SessionStore::checkpoints`, for the `/rewind` list) keeps a copy.

### Questions to the user (requests 501, 502)

`ask_user` (with `[tools] ask_user`) and MCP elicitation (`elicitation/create`, with `[mcp]
elicitation`) take one path in core: an `input_requested` event (`InputSource::AskUser
{call_id}` with `options`, or `McpElicitation {server}` with `schema`), the answer as
`provide_input {request_id, response}` (an unknown or already answered id is an error, like
`approve`), and exactly one `input_resolved` for each question: on the answer, and when the
turn is interrupted or the thread shut down (the asker then gets `cancel`; `input_resolved`
comes before `turn_completed`).

Questions only go out when the client says it shows them: `CoreAgent::with_input_requests()`
(the terminal UI with its question prompt, the app-server). Without it `ask_user` tells the
model that nobody can answer, and an MCP server's question is declined at once with a
`warning`, so a turn never waits on a question nobody sees (`manthan exec`). Subagents never
ask: their `ask_user` gets the same "nobody can answer" and their servers' questions are
declined.

### Dependencies (agent v1)

Pre-approved in `[workspace.dependencies]` for Phase 4 (4.0). `cargo deny check` passes with all
of them; new build scripts were read and listed in `deny.toml`.

| Crate | Version | Licence | User | Why |
|---|---|---|---|---|
| rmcp | 3.17 (features `client`, `server`, `macros`, `transport-io`, `transport-async-rw`, `transport-streamable-http-client-reqwest`, `reqwest`, `elicitation`) | Apache-2.0 | 4.C | The official MCP Rust SDK: protocol types, client and server, streamable HTTP over our reqwest |
| landlock | 0.4 (Linux only) | MIT OR Apache-2.0 | 4.A | Landlock file-system rules, safe API |
| seccompiler | 0.5 (Linux only) | Apache-2.0 OR BSD-3-Clause | 4.A | seccomp-BPF filter (from Firecracker), safe API |
| yaml_serde | 0.10 | MIT OR Apache-2.0 | 4.D | YAML front matter (maintained successor of serde_yaml; pure-Rust libyaml port) |
| image | 0.25 (png, jpeg, gif, webp) | MIT OR Apache-2.0 | 4.G | Decode and resize images |
| calamine | 0.41 | MIT | 4.G | xlsx/xls/ods reading |
| zip | 9.10 (deflate) | MIT | 4.G | docx/pptx containers |
| quick-xml | 0.42 | MIT | 4.G | docx/pptx XML (the version calamine uses) |
| pdfium-render | 0.9 (`thread_safe`, `pdfium_latest`) | MIT OR Apache-2.0 | 4.G | PDF text and page images; loads a pdfium library at run time (not shipped) |
| axum `ws` feature (existing axum) | 0.8 | MIT | 4.H | WebSocket listener (tungstenite) |
| tokio-tungstenite (dev) | 0.29 | MIT | 4.H | WebSocket client in transport tests |
| ed25519-dalek, sha2, reqwest, schemars (existing) | | | 4.D, 4.H | plugin signatures, digests, HTTP hooks, JSON Schema |

New duplicate versions, each skipped in `deny.toml` with a reason: `digest` 0.10,
`block-buffer` 0.10, `crypto-common` 0.1, `cpufeatures` 0.2 (WebSocket handshake via sha1 0.10),
`nix` 0.28 and `cfg_aliases` 0.1 (portable-pty beside zip's nix 0.32), `miniz_oxide` 0.8 (png).
New build scripts allowed: `rmcp`, `pdfium-render`, `unicode-general-category`,
`constant_time_eq`, `crc32fast`, `generic-array`.

Considered and not added: rmcp's `auth` feature (oauth2 5 pulls `chrono`, which cargo deny flags
as unmaintained, plus `rand` 0.8 and `sha2` 0.10; OAuth is our own code on reqwest, sha2 and
rand), rmcp's `transport-child-process` (process-wrap; we start stdio servers ourselves so the
sandbox and process-tree kill apply), `serde_yaml`/`serde_yml` (unmaintained / unsound advisories),
`docx-rs` (zip + quick-xml cover reading), `chromiumoxide` and `lsp-types` (4.I writes small CDP
and LSP clients; a request if that proves wrong), `gix` (the `git` program does checkpoints,
worktrees and git marketplaces), `ts-rs` (TypeScript comes from the JSON Schema).

### Pre-approved changes outside a workstream's own paths

Rows 360–373 in `docs/phases/requests.md`. In short: 4.B adds `PermissionMode::Auto`, the
`agent.*` server flags and the `/v1/agent/policy` route; 4.H adds `schema` features with
`JsonSchema` derives to the protocol crates; 4.G adds the image content block to providers;
4.I and 4.K add their `[tools]` and `[ui]` keys; 4.E/4.F share `manthan-agent-core` and
`manthan-store` by module; 4.J may tune `prompts/`.
