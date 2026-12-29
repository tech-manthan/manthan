# Agent extensions: hooks, skills, commands, agents, plugins, MCP, media (Phase 4 contract)

The file formats and runtime contracts of everything users and plugins add to the agent.
Crates: `manthan-extensibility` (4.D: hooks, skills, commands, plugins; agent files parsed here
and used by 4.E), `manthan-mcp` (4.C), `manthan-media` (4.G). Decision records:
[ADR-0023](../adr/0023-mcp-library.md), [ADR-0026](../adr/0026-extension-formats.md),
[ADR-0027](../adr/0027-media-pipeline.md).

Formats deliberately follow the ones other coding agents use (hook JSON, `SKILL.md`, command
and agent Markdown with YAML front matter, `mcpServers` files), so existing files work after
moving them from `.claude/` to `.manthan/`. Differences are listed per section. The code is the
precise form; JSON field spellings below are binding.

## Hooks

Configured in settings files under `"hooks"` (shape in
[agent-settings.md](agent-settings.md)) and in plugins' `hooks/hooks.json`. Switch:
`[hooks] enabled` (default off). Types: `manthan_settings::{HookMatcher, HookHandler}`,
`manthan_extensibility::hooks::*`.

### Events

| Event (`HookEventName`) | When | Matcher on | Can block | Can add context | Other answers |
|---|---|---|---|---|---|
| `SessionStart` | a thread starts, resumes, is cleared or compacted | `startup` / `resume` / `clear` / `compact` | no | yes (stdout too) | — |
| `UserPromptSubmit` | the user sent a message, before the model sees it | — | yes: the prompt is dropped, the reason shown | yes (stdout too) | — |
| `PreToolUse` | after the model asked for a tool, before the permission check | tool name | yes (`deny`) | no | `permissionDecision` allow/deny/ask, `updatedInput` |
| `PostToolUse` | after the tool returned, before the model sees it | tool name | yes: `decision: "block"` sends the reason to the model next to the result | yes | — |
| `Notification` | an approval or question waits, or the agent has been idle 60 s | — | no | no | — |
| `Stop` | the model ended its answer; the turn is about to end | — | yes: the turn continues with the reason as a new instruction (at most `agent.max_steps`) | no | — |
| `SubagentStop` | a subagent's run is about to end | — | as `Stop`, for the subagent | no | — |
| `PreCompact` | before manual or auto compaction | `manual` / `auto` | no | no | — |
| `SessionEnd` | the thread shuts down | — | no | no | — |

Matchers: absent, `""` or `*` = all; otherwise a regular expression anchored at both ends
(`Edit|Write`, `mcp__tracker__.*`). Tool names are Manthan's (`bash`, `edit`, `write`, `read`,
…); for compatibility a matcher word written with a leading capital (`Bash`) matches
case-insensitively, as permission rules do.

### Input (stdin JSON / POST body)

Common: `session_id` (thread id), `transcript_path`, `cwd`, `permission_mode`,
`hook_event_name`; then the event's fields (`HookEventData`):

```json
{"session_id": "thr_…", "transcript_path": "…/sessions/thr_….jsonl", "cwd": "/work/demo",
 "permission_mode": "default", "hook_event_name": "PreToolUse",
 "tool_name": "bash", "tool_input": {"command": "npm test"}, "tool_use_id": "call_1"}
```

`SessionStart {source}`, `UserPromptSubmit {prompt}`, `PreToolUse {tool_name, tool_input,
tool_use_id}`, `PostToolUse {…, tool_response: {content, is_error}}`, `Notification {message}`,
`Stop {stop_hook_active}`, `SubagentStop {stop_hook_active}`, `PreCompact {trigger,
custom_instructions}`, `SessionEnd {reason}`.

### Output

Command hooks: exit 0 = success; stdout parsed as `HookOutput` when it is a JSON object,
otherwise (for `UserPromptSubmit` and `SessionStart`) added as context. Exit 2 = block, stderr
is the reason. Other exit codes = non-blocking failure (shown, the action goes on). HTTP hooks:
a 2xx body is read like stdout; any other status, a timeout or a connection error is a
non-blocking failure (HTTP hooks cannot block by status code, only by `decision`/`permissionDecision`).

`HookOutput` (camelCase, unknown fields ignored):

```json
{"continue": true, "stopReason": "…", "suppressOutput": false, "systemMessage": "…",
 "decision": "block", "reason": "…",
 "hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny",
   "permissionDecisionReason": "…", "updatedInput": {…}, "additionalContext": "…"}}
```

Combination (`HookOutcome`): matching hooks run in parallel; any block blocks; `deny` beats `ask`
beats `allow`; contexts are joined in config order; the last `updatedInput` in config order wins;
`continue: false` from any hook stops the turn with its `stopReason`.

### Running

- Command hooks run with the user's shell (`sh -c` / `cmd /C`) in the project root, env
  `MANTHAN_PROJECT_DIR`, `MANTHAN_PLUGIN_ROOT` (plugin hooks), the settings `env`, and the
  `tools.bash_env_remove` filter applied; inside the sandbox when it is on. The process tree is
  killed at the timeout (`timeout` or `hooks.default_timeout_secs`).
- HTTP hooks: `https` only (or `http` to loopback), no redirects, the tools' private-address
  guard, `headers` values may name `${VAR}` from the environment; output capped at
  `hooks.max_output_bytes`.
- A hook never sees secrets from `credentials.json`. Each run is reported as a
  `hook_completed` event (`HookRunStatus`) and in the audit log.
- Trust: hooks from an untrusted project's files are not run (listed by `/hooks` as "not
  trusted").
- Timing: `SessionStart` runs just before the thread's first work (its first message, or
  compaction), so a client that subscribes after starting the thread sees its events. After
  `/clear` and after a compaction it runs again (`clear`, `compact`) before the next work.
  `UserPromptSubmit` sees the text as typed (`/fix 42`, before a custom command is expanded);
  messages sent while a turn runs (steering) do not run it. A `PreToolUse` `allow` never skips
  an `ask` that the permission rules or mode would give; `ask` turns an engine allow into a
  question. After a `Stop` block, the next `Stop` of that turn has `stop_hook_active: true`, so
  a hook can let the turn end the second time.

## Skills

`SKILL.md` in a folder named like the skill. Places, in order (first wins on a name clash):
`<project>/.manthan/skills/<name>/`, `~/.manthan/skills/<name>/`, enabled plugins'
`skills/<name>/` (listed as `<plugin>:<name>`, never clashing). Switch: `[skills] enabled`.

```markdown
---
name: pdf-forms                # [a-z0-9-], ≤ 64, equals the folder name
description: Fill PDF forms. Use when the user asks to fill or inspect a PDF form.
allowed-tools: ["Bash(python3 scripts/fill.py:*)", "Read"]   # optional
license: MIT                    # optional
metadata: {}                    # optional, free-form
---
# Body: instructions, loaded only when the skill is used.
Run `scripts/fill.py <pdf> <json>` …
```

- **Progressive disclosure**: the system prompt lists at most `skills.max_listed` skills as
  `- <name>: <description>` (description cut to `skills.max_description_chars`). The model
  calls the `skill` tool (`internal`) with `{name}`; the result is the body with the folder path,
  so it can `read` bundled files and run bundled scripts (through the normal permission checks;
  `allowed-tools` adds session allow rules while the skill is active, never past deny rules).
- Unknown front-matter keys are an error (the skill is skipped with a warning).
- The allow rules from `allowed-tools` last until the end of the turn in which the skill was
  used; rules the session already had stay. Skills and commands of an untrusted project lose
  their `allowed-tools`.

## Slash commands

Markdown files in `<project>/.manthan/commands/` and `~/.manthan/commands/` (subfolders give a
namespace shown in the menu), MCP prompts (`/mcp__<server>__<prompt>`), and plugin commands
(`/<plugin>:<name>`). Built-in commands win over custom ones; project wins over user. Switch:
`[commands] enabled`.

Front matter (all optional, kebab-case): `description`, `argument-hint`, `allowed-tools`,
`model`, `disable-model-invocation`. Body: `$ARGUMENTS` (everything after the command), `$1`…`$9`
(words), `@path` (attached like a mention), and lines `` !`cmd` `` run before sending (each
through the permission engine like a `!` shell command; output replaces the line; off with
`commands.shell_expansion = false`). The expanded text is sent as a normal user message;
`allowed-tools` apply for that turn; `model` for that turn only. A body that uses neither
`$ARGUMENTS` nor `$1`…`$9` gets the arguments appended as `\n\nARGUMENTS: <args>`. A command
without `disable-model-invocation` can also be used by the model through the `skill` tool, as
`/<name>`, with its `!` lines left as written.

## Custom agents (subagents)

`<project>/.manthan/agents/<name>.md`, `~/.manthan/agents/<name>.md`, plugin `agents/`. The
subagent tool (4.E, `task`, kind `internal`, input `{agent, prompt, background?, isolation?:
"worktree"}`) lists them by `description`.

```markdown
---
name: explorer
description: Searches the code base and reports where things are. Use for broad searches.
tools: read, grep, glob          # or a YAML list; absent = the parent's tools minus `task`
model: inherit                   # or <provider>/<model>
color: cyan                      # optional
---
You are a code search agent. …
```

The child is its own thread (`SubagentRun`, events on its own `thread_id`, `subagent_started`
/ `subagent_completed` on the parent), with its own context, the parent's permission engine and
mode (never wider), and returns only its final summary to the parent's model. Worktree
isolation runs it in `git worktree add <home>/worktrees/<key>/<thread>`; the summary names the
branch. Background runs become a `BackgroundTask` (`task_updated` events, the monitor tool,
`Op::KillTask`).

## Plugins and marketplaces

Switch: `[plugins] enabled`. Layout of a plugin folder:

```
review-kit/
  .manthan-plugin/plugin.json      # PluginManifest
  .manthan-plugin/plugin.sig       # optional PluginSignature
  commands/*.md   agents/*.md   skills/<name>/SKILL.md
  hooks/hooks.json                 # {"hooks": {...}}, settings shape; ${MANTHAN_PLUGIN_ROOT}
  .mcp.json                        # {"mcpServers": {...}}
  output-styles/*.md
```

`plugin.json` (camelCase, unknown keys are errors): `name` (required), `version`,
`description`, `author {name, email?, url?}`, `homepage`, `repository`, `license`, `keywords`,
`commands`/`agents`/`skills`/`outputStyles` (extra relative paths), `hooks` (path or inline
`{"hooks": …}`), `mcpServers` (path or inline object).

Marketplace: a git repository, `https` URL or folder with `.manthan-plugin/marketplace.json`:
`{name, owner {name, …}, plugins: [{name, source, description?, version?, sha256?}]}`;
`source` is a relative path (`"./plugins/review-kit"`) or `{"source": "git", "url", "ref"?}` /
`{"source": "url", "url"}` / `{"source": "directory", "path"}` (`MarketplaceSource`, also used
by the settings key `extraKnownMarketplaces`).

- Install: `/plugin install <plugin>@<marketplace>` or `manthan plugin install …` copies the
  plugin to `~/.manthan/plugins/<marketplace>/<plugin>/<version>/`; enabling writes
  `enabledPlugins` in the user settings. Update keeps the enabled state; uninstall removes the
  folder and the key. Git sources are fetched with the `git` program (no git library).
  A marketplace fetched by `url` cannot use relative plugin paths (there is no folder to
  resolve them against); a plugin entry whose source is `{"source": "url"}` is cloned as a git
  repository over `https`.
- Each session start re-checks an enabled plugin's tree digest against the one recorded at
  install (and its signature when required); a changed plugin is skipped with a warning.
- MCP hand-off: the plugin's servers (from `.mcp.json` or `mcpServers`, with
  `${MANTHAN_PLUGIN_ROOT}` filled in) are collected as one `{"mcpServers": {...}}` document per
  plugin, readable by `McpFile::parse`, for the MCP client to load with scope `plugin`.
- **Signature**: `plugin.sig` = `{"key": base64 Ed25519 public key, "signature": base64}` over
  the `tree_digest` text (`<sha256 hex>  <relative path>` per regular file, sorted, without
  `plugin.sig` and `.git/`; symlinks refused). With `plugins.require_signature` (default true)
  a plugin installs only when the key is in `plugins.trusted_keys` and the signature verifies;
  otherwise `/plugin` explains and offers nothing. `sha256` in the marketplace entry, when set,
  must equal the digest's SHA-256.
- Org flag `agent.plugins.allowed_marketplaces` limits marketplaces.
- A plugin's MCP servers have scope `plugin`; its hooks have source `plugin`; its commands,
  agents and skills are namespaced `<plugin>:<name>`.

## Output styles

`output-styles/<name>.md` (project `.manthan/`, user, plugin): front matter `name`,
`description`; the body is appended to the system prompt after the tool section. Built in:
`default`, `concise`, `explanatory`. Chosen with the settings key `outputStyle` or `/output-style`.

## MCP

### Config files

| Scope (`McpScope`) | File | Notes |
|---|---|---|
| `managed` | `managed-mcp.json` next to the managed settings file | always on; cannot be removed |
| `local` | `<project>/.manthan/mcp.local.json` | git-ignored; per-user changes to project servers |
| `project` | `<project>/.manthan/mcp.json` | committed; each server needs approval (`enabledMcpjsonServers`) and a trusted folder |
| `user` | `~/.manthan/mcp.json` | |
| `plugin` | an enabled plugin's `.mcp.json` or inline `mcpServers` | |

On a name clash the first scope in that order wins. Shape (`McpFile`, implemented with tests):

```json
{"mcpServers": {
  "fs":      {"command": "mcp-fs", "args": ["--root", "."], "env": {"LOG": "1"}, "cwd": "."},
  "tracker": {"type": "http", "url": "https://mcp.example.org/mcp",
              "headers": {"Authorization": "Bearer ${TRACKER_TOKEN}"},
              "oauth": {"clientId": "…", "scopes": ["read"]}},
  "legacy":  {"type": "sse", "url": "https://legacy.example.org/sse"}
}}
```

No `"type"`: `stdio` with `command`, else `http`. Server names `[A-Za-z0-9_-]+` without `__`.
`${VAR}` and `${VAR:-default}` expand from the environment at connect time; secrets never live
in the file. `manthan mcp add|remove|list|get` and `/mcp` edit and show them. Switch:
`[mcp] enabled`.

### Client

`McpConnector::connect(&ScopedServer, Arc<dyn ClientHandlers>) -> Arc<dyn McpClient>`;
`McpClient`: `server`, `state`, `list_tools`, `call_tool(tool, args, cancel)`,
`list_resources`, `read_resource`, `list_prompts`, `get_prompt`, `close`. `ClientHandlers`
(core implements): `elicit` (→ `input_requested` with `source: mcp_elicitation`), `sample`
(only with `mcp.sampling`, each call approved), `roots` (project root + additional
directories), `notify` (list-changed, progress, logs). Fakes: `testing::{FakeMcpClient,
FakeConnector}`.

- Transports: stdio (we start the process, through the sandbox, and hand its pipes to rmcp's
  async read/write transport; the process tree is killed on close), streamable HTTP (rmcp over
  the workspace reqwest), legacy SSE (our own small client on the providers' SSE decoder,
  because the SDK no longer ships one).
- OAuth 2.1 (our own code, ADR-0023): on 401 with `WWW-Authenticate`, discover protected
  resource and authorization server metadata, register dynamically when no `oauth.clientId` is
  set, authorization code + PKCE with a loopback redirect on an OS-chosen port, tokens stored
  in `<home>/mcp-credentials.json` (0600, per server URL), refreshed on 401 once. State
  `needs_auth` until the user signs in from `/mcp`.
- Tools: agent name `mcp__<server>__<tool>` (`manthan_mcp::tool_name`, cleaned, ≤ 64 chars);
  annotations are display hints only. Results: text parts joined, images passed as image parts
  (4.G), structured content as JSON text, size capped by `mcp.max_output_bytes` and spilled
  like built-in output. Timeout `mcp.tool_timeout_secs`; interrupt sends
  `notifications/cancelled`.
- **Deferred loading**: with more MCP tools than `mcp.deferred_tools_threshold`, MCP tools are
  listed by name only and the `tool_search` tool (`internal`, `{query}` or `{names}`) returns
  their full schemas, which are then added to the request for the rest of the session.
- Resources: `@server:uri` mentions attach a resource; the `mcp_resource` tool (`read`)
  lists/reads them. Prompts: slash commands (with `mcp.prompts_as_commands`).
- Server mode: `manthan mcp serve` speaks MCP on stdio and exposes the agent's built-in tools
  (read, write, edit, glob, grep, bash, web_fetch) under the caller's permission engine and the
  sandbox, plus a `run_agent` tool that runs a full turn and returns its answer. Conformance:
  the official MCP inspector and conformance servers run in CI against client and server.

## Media (4.G)

`manthan-media`: `detect(path, head) -> MediaKind` (implemented: magic bytes, then extension),
`MediaConverter::convert(path, &Range, &ModelLimits, cancel) -> Converted {kind, parts: [Part
text | image], omitted}`, `VisionFallback::describe(image) -> String`. Fakes:
`testing::{NameOnlyConverter, LabelVision}`. Switch `[media] enabled`; keys in
[agent-settings.md](agent-settings.md).

- Entry points: `read` of a media file (instead of refusing binary), `@path` mentions, pasted
  images (`UserContent::Image`), MCP image results, `web_fetch` of an image URL.
- Providers: `ContentBlock::Image {media_type, data}` is added to `manthan-providers` (4.G,
  pre-approved request 368): OpenAI `image_url` with a data URL, Anthropic `image` blocks; a
  model without `vision` never gets one: core sends the vision fallback's text instead, or a
  note that the image could not be shown.
- Budgets: images resized to `min(model max, media.max_image_side)`, at most `media.max_images`
  per message; PDF pages `media.pdf_default_pages` unless a range is given; tables
  `media.table_default_rows`; video at most `media.video_max_frames` keyframes, one per
  `media.video_frame_interval_secs`; `omitted` tells the model how to ask for more.
- External programs (`ffmpeg`, `whisper.cpp`, optional LibreOffice for slide images) run as
  child processes under the sandbox policy with no network; missing ones give `MissingTool`
  with what to install. Audio may instead go to Manthan Server's transcription endpoint when the
  provider is Manthan Server and `whisper` is unset.
