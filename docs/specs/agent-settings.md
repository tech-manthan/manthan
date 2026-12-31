# Agent settings, permissions v1 and the sandbox (Phase 4 contract)

The settings hierarchy, where every rule comes from, the OS sandbox policy, auto mode, the new
`config.toml` sections and the server flags the agent reads. Crates: `manthan-settings` (4.B),
`manthan-permissions` (4.B), `manthan-sandbox` (4.A). Decision records:
[ADR-0024](../adr/0024-settings-hierarchy.md), [ADR-0025](../adr/0025-sandbox-per-os.md).
The code is the precise form; the Phase 2 rules in
[agent-interfaces.md](agent-interfaces.md) § Permissions and § Config still hold unless this
file changes them.

## Two kinds of file

| File | What it holds | Shared? | Shape |
|---|---|---|---|
| `~/.manthan/config.toml` (`AgentConfig`) | the machine: providers, limits, timeouts, UI switches, **and the on/off switch of every new capability** | never | TOML, snake_case, unknown keys are errors |
| `settings.json` layers (`SettingsFile`) | policy that can be shared: permission rules, mode, model, env, hooks, sandbox rules, plugins, MCP approvals, output style, status line | project files are committed | JSON, camelCase, unknown keys are errors |

A capability runs only when its `config.toml` switch is on **and** settings do not forbid it.
Settings can never switch on something `config.toml` has off.

## Settings hierarchy

Highest first (`SettingsSource`, `manthan_settings::SettingsSource::ALL`):

| # | Source | Where | Notes |
|---|---|---|---|
| 1 | `managed` | `/Library/Application Support/Manthan/managed-settings.json` (macOS), `/etc/manthan/managed-settings.json` (Linux), `%ProgramData%\Manthan\managed-settings.json` (Windows); `MANTHAN_CLI_MANAGED_SETTINGS` replaces the path | written by an administrator; may lock parts (below) |
| 2 | `org` | the org policy from Manthan Server: client-visible `agent.*` flags (§ Server flags) and, when the server offers it, `GET /v1/agent/policy` (a `SettingsFile` body; server side in 4.B's request 366) | cached in `<home>/flags.json` / `<home>/policy.json` |
| 3 | `cli_flag` | `--allow`, `--ask`, `--deny`, `--mode`, `--model`, `--settings <file or JSON>` | this run only |
| 4 | `local` | `<project>/.manthan/settings.local.json` | git-ignored; "always allow" answers go here |
| 5 | `project` | `<project>/.manthan/settings.json` | committed |
| 6 | `user` | `~/.manthan/settings.json` | |
| 7 | `plugin` | an enabled plugin's hooks and MCP servers | below every file |
| — | `session` | approvals "for this session" (memory only) | the permission engine's own `RuleSource::Session` |

Merging (`Layers::merge` → `EffectiveSettings`, implemented in the skeleton):
- **Scalars** (`model`, `defaultMode`, `outputStyle`, `statusLine`, `autoMemory`, `checkpoints`,
  `enableAllProjectMcpServers`, …): the highest layer that sets the key wins.
- **Lists** (`allow`, `ask`, `deny`, `additionalDirectories`, MCP approvals): merged from every
  layer, highest first, each entry with its source; a duplicate keeps the higher source.
- **Maps** (`env`, `enabledPlugins`, `extraKnownMarketplaces`): per key, highest wins.
- **Hooks**: every matcher of every layer runs (highest first). `disableAllHooks: true` turns off
  hooks of its own layer and every lower one.
- **Sandbox**: scalars first-set-wins; `allowedDomains` merged; a `deniedDomains` entry from any
  layer wins over every allow.
- **Managed locks**: `allowManagedPermissionRulesOnly` drops rules from every other layer
  (session approvals still ask-only); `allowManagedHooksOnly` drops other hooks;
  `allowedMcpServers` / `deniedMcpServers` limit which MCP servers any layer may add;
  `permissions.disableBypassMode` from managed, org or user removes `bypass`.
- **Trust** (unchanged from Phase 2): while a project folder is not trusted, `project` and
  `local` may only tighten (deny and ask rules, `plan` mode); their `model`, `env`, hooks,
  MCP servers, `sandbox.excludedCommands`, `allowedDomains` and `enabledPlugins` are ignored.
  A new project MCP server additionally needs its name in `enabledMcpjsonServers` (or
  `enableAllProjectMcpServers`) from a trusted layer.

`/permissions` and `/status` show each rule and setting with its source; `/config` shows
`config.toml` values with "default / file / env / flag" as their origin.

### settings.json keys

```json
{
  "permissions": {
    "allow": ["Bash(npm test:*)", "Edit(src/**)", "mcp__tracker__list_issues"],
    "ask": ["Bash(git push:*)"],
    "deny": ["Read(./.env)", "mcp__tracker__delete_issue"],
    "defaultMode": "accept-edits",
    "additionalDirectories": ["../shared-lib"],
    "disableBypassMode": true
  },
  "model": "manthan/<model id>",
  "env": {"CARGO_TERM_COLOR": "never"},
  "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "./scripts/check.sh", "timeout": 30}]}]},
  "disableAllHooks": false,
  "sandbox": {
    "enabled": true,
    "autoAllowBashIfSandboxed": true,
    "allowUnsandboxedCommands": true,
    "excludedCommands": ["docker:*"],
    "writableRoots": ["~/.cache/pip"],
    "network": {"allowedDomains": ["crates.io", "*.crates.io"], "deniedDomains": [], "allowLocalBinding": false}
  },
  "enabledPlugins": {"review-kit@acme": true},
  "extraKnownMarketplaces": {"acme": {"source": "git", "url": "https://git.example.org/acme/plugins.git"}},
  "enabledMcpjsonServers": ["tracker"],
  "disabledMcpjsonServers": [],
  "enableAllProjectMcpServers": false,
  "outputStyle": "concise",
  "statusLine": {"command": "~/.manthan/statusline.sh", "refreshMs": 1000},
  "autoMemory": true,
  "checkpoints": true
}
```

Managed-only keys: `allowManagedHooksOnly`, `allowManagedPermissionRulesOnly`,
`allowedMcpServers`, `deniedMcpServers` (ignored with a warning elsewhere).

**Migration note:** until 4.B moves `manthan-permissions` onto `manthan-settings`, the Phase 2
loader (`manthan_permissions::SettingsFile`) still reads settings files and rejects the new keys.
4.B makes `manthan_permissions::SettingsFile` a re-export of `manthan_settings::SettingsFile`.

## Permissions v1 (4.B)

Order, unchanged in shape (ARCHITECTURE-PLAN §11.4), with the new inputs placed:

1. `PreToolUse` hooks (4.D) run first: a hook `deny` denies; a hook `ask` forces a prompt; a
   hook `allow` skips the prompt but never passes steps 2–3; `updatedInput` is targeted and
   checked again.
2. Org policy (managed + org sources) deny/ask rules.
3. Deny rules, then ask rules (every layer).
4. Allow rules and session approvals.
5. Mode default, now with `auto`.

- **Audit**: every decision is appended to `<home>/projects/<key>/audit.jsonl` (0600): time,
  thread, tool, target summary, decision, deciding rule and its source, hook names, approver
  (`user`, `rule`, `mode`, `hook`, `policy`). Config `[permissions] audit = true` (new
  `PermissionsConfig` in core, default on: it changes no behaviour the user sees). Never the
  tool input's file contents.
- **MCP tools**: rule names `mcp__<server>__<tool>` and `mcp__<server>` (every tool of a
  server); default for an MCP tool is ask once per tool per session in `default` and
  `accept-edits`; `plan` allows only tools whose server marked them read-only **and** that an
  allow rule names (hints alone never allow).
- **New tools**: `ask_user`, `todo`, skill and tool-search tools are `internal`; LSP queries are
  `read`; LSP rename is `edit`; web search is `network` with target `url` of the provider host;
  browser control is `network` + asks per navigation domain; notebook edit is `edit`.

### Auto mode

`PermissionMode::Auto` (`"auto"`) is added by 4.B (pre-approved, request 360: a new enum value
in `manthan-agent-protocol` plus every match in permissions and the CLI). Semantics
(ARCHITECTURE-PLAN §11.3):

- Allowed only when the sandbox is enabled and available (`SandboxStatus::Available`);
  `set_mode(Auto)` fails with `ModeNotAllowed` otherwise, and Shift+Tab skips it. Org flag
  `agent.auto_mode_allowed` (default true) can remove it.
- Inside auto: reads, edits inside writable roots, and `bash` run without asking **inside the
  sandbox**; deny and ask rules still apply; the built-in "always ask" list still asks: commands
  matched as outward-facing or destructive (`git push`, `git reset --hard`, `rm -r` outside temp,
  package publish, deploy tools, `curl -X POST/PUT/DELETE`, `ssh`, `scp`, `docker push`,
  `kubectl apply/delete`, `gh pr create/merge`, sending mail), anything outside the project, and
  MCP tools not allowed by a rule.
- A command the sandbox blocked (file write outside roots, a refused host) comes back with
  `is_error: true` and a marker; core then asks "Run outside the sandbox?" with the command and
  what was blocked (only when `allowUnsandboxedCommands` is not false). The answer is an
  ordinary approval; `allow_session` keeps the rule for unsandboxed runs of that command.
- `sandbox.autoAllowBashIfSandboxed` gives the same "run sandboxed without asking" for `bash`
  in `default` and `accept-edits`.

## Sandbox (4.A)

`SandboxPolicy` (in `manthan-agent-protocol`, JSON in
`crates/manthan-agent-protocol/tests/fixtures/sandbox-policies.json`):

| Field | Meaning |
|---|---|
| `mode` | `off` (no sandbox), `read_only`, `workspace_write` |
| `writable_roots` | absolute; besides the project root in `workspace_write` (`additionalDirectories`, `sandbox.writableRoots`) |
| `deny_read` | absolute paths unreadable even where reads are allowed: the built-in sensitive list (keys, `.env*`, `~/.ssh`, `~/.aws`, the Manthan credentials and `sessions.db`) |
| `allow_temp` | the per-user temp directory is writable (`$TMPDIR` on macOS, a private `/tmp` on Linux, `%TEMP%` on Windows) |
| `network` | `none`, `proxy {allow_domains}`, `full` |

Core builds the policy per command from the effective settings: `sandbox.enabled` and the
`config.toml` switch → `workspace_write` (`read_only` in `plan`), `allow_temp: true`, network
`proxy` with the merged `allowedDomains` (`none` when the list is empty), `deny_read` from the
sensitive list. Writes to `.manthan/settings*.json`, `.manthan/mcp*.json`, `.git/hooks` and
`.git/config` inside the project stay read-only in the sandbox even in `workspace_write`.

`Sandbox` trait (`manthan-sandbox`): `mechanism()`, `status() -> SandboxStatus`,
`wrap(CommandSpec, &SandboxPolicy, Option<&ProxyHandle>) -> CommandSpec`. The `bash` tool starts
its persistent shell through `wrap`, so every command in it is confined; hooks and stdio MCP
servers are started the same way. `EgressProxy`: `start(DomainAllowList)`, `update`, `refused`,
`stop`; it listens on `127.0.0.1` with an OS-chosen port and handles `CONNECT` (HTTPS, host
from the request line, checked against the list; no TLS interception) and plain HTTP (host from
the absolute URI). `DomainAllowList` semantics are implemented in the skeleton: exact host, or
`*.example.org` for subdomains only; denied beats allowed; case and trailing dot ignored.

Per OS:

| OS | Mechanism | How |
|---|---|---|
| macOS | Seatbelt | `/usr/bin/sandbox-exec -p <profile>`; the profile is generated per policy: `(deny default)`, allow process exec/fork, reads everywhere except `deny_read` (as `(deny file-read* (subpath …))`), writes to roots and temp, network only to `localhost:<proxy port>` |
| Linux | bubblewrap | `bwrap` when on `PATH` and user namespaces work: read-only bind of `/`, writable binds of roots and a private `/tmp`, `--unshare-net` plus the proxy reached through a bind-mounted unix socket bridge, `--die-with-parent`, `--new-session` |
| Linux | Landlock + seccomp | the `manthan` binary's hidden `sandbox-exec` subcommand: applies a Landlock ruleset (read everywhere but `deny_read` where the ABI allows, write to roots), a seccomp filter (no `ptrace`, no new user namespaces, no raw or non-loopback sockets except to the proxy, no `mount`), then `exec`s the command. Needs kernel ≥ 5.13; older kernels report `Unavailable` |
| Windows | AppContainer + restricted token | the hidden `sandbox-exec` subcommand creates an AppContainer profile per project, grants it the roots by ACL (through `manthan-os`), starts the command with a restricted token in a Job Object (kill on close), network capability off with the proxy reached on loopback (loopback exemption for the container) |

`[sandbox]` in `config.toml` (`SandboxConfig`): `enabled = false`, `linux_mechanism = "auto"`
(`bubblewrap` | `landlock`), `fail_closed = true`, `egress_proxy = true`,
`proxy_max_body_bytes = 67108864`. Server flags: `agent.sandbox.required` (bool, default false:
when true the CLI refuses `bash` unless the sandbox is available), `agent.sandbox.network_allowlist`
(list, merged into `allowedDomains` as org entries).

Testing: macOS locally and in CI; Linux in CI and locally in a Linux container (tests only,
never inference); Windows built and tested in CI only. The escape suite list is in
`crates/manthan-sandbox/tests/escape/README.md`.

## config.toml sections added

All added to `AgentConfig` in the contract step with these defaults; owners tune their own
sections' extra keys through requests.

| Section | Type (crate) | Keys and defaults |
|---|---|---|
| `[sandbox]` | `SandboxConfig` (sandbox) | as above |
| `[mcp]` | `McpConfig` (mcp) | `enabled = false`, `startup_timeout_secs = 30`, `tool_timeout_secs = 600`, `deferred_tools_threshold = 40`, `max_output_bytes = 30000`, `sampling = false`, `elicitation = true`, `prompts_as_commands = true` |
| `[hooks]` | `HooksConfig` (extensibility) | `enabled = false`, `default_timeout_secs = 60`, `max_output_bytes = 1048576`, `http = true` |
| `[skills]` | `SkillsConfig` (extensibility) | `enabled = false`, `max_listed = 50`, `max_description_chars = 1024` |
| `[commands]` | `CommandsConfig` (extensibility) | `enabled = false`, `shell_expansion = true` |
| `[plugins]` | `PluginsConfig` (extensibility) | `enabled = false`, `require_signature = true`, `trusted_keys = []` |
| `[subagents]` | `SubagentsConfig` (core) | `enabled = false`, `max_parallel = 4`, `max_depth = 1`, `max_steps = 100`, `worktrees = true`, `background_tasks = false`, `max_background_tasks = 8`, `scheduled_tasks = false` |
| `[checkpoints]` | `CheckpointsConfig` (core) | `enabled = false`, `keep = 100`, `max_file_bytes = 10485760` |
| `[memory]` | `MemoryConfig` (core) | `auto_memory = false`, `index_max_bytes = 25600`, `org_memory = false`, `semantic_recall = false`, `embedding_model` unset, `recall_dirs = []` (Markdown folders recall searches besides the memory entries; relative to the project root or absolute), `recall_top_k = 3`, `recall_min_similarity = 30` (percent), `recall_max_files = 200` (request 481) |
| `[media]` | `MediaConfig` (media) | `enabled = false`, `max_image_side = 1568`, `max_images = 20`, `max_file_bytes = 104857600`, `pdf_default_pages = 20`, `table_default_rows = 200`, `pdfium_library`/`ffmpeg`/`whisper`/`whisper_model` unset, `video_frame_interval_secs = 2.0`, `video_max_frames = 24`, `vision_fallback = false`, `vision_model` unset, `transcription_model` unset (`<provider>/<model>` of a transcription endpoint; else `whisper-cli`), `program_timeout_secs = 300` |
| `[app_server]` | `AppServerConfig` (core) | `enabled = false`, `websocket = false`, `local_socket = true`, `max_threads_per_connection = 16`, `max_queued_events = 10000` |
| `[context]` (4.F adds, request 481) | `ContextConfig` (core) | `micro_compact_inputs = false` (micro-compaction also shortens long text inside old file-writing tool calls); `reasoning_last_step_only = false` (only the latest model step's reasoning is sent back; request 583); `[context.models."<provider>/<model>"]` or `[context.models."<model>"]` (`ContextOverrides`, the first match wins): any of `micro_compact_percent`, `compact_percent`, `reserve_output_tokens`, `keep_recent_turns`, `summary_max_tokens` for that model, unset keys from `[context]` |
| `[ui]` (4.K adds) | `UiConfig` (core) | each new terminal feature gets a switch, default as the checklist says (pre-approved for 4.K, request 369); 4.F adds `rewind_command = true` (`/rewind`, request 481) |
| `[tools]` (4.I adds) | `ToolsConfig` (tools) | `lsp`, `web_search`, `browser`, `notebook_edit`, `ask_user` switches, all off |
| `[permissions]` (4.B adds) | `PermissionsConfig` (core) | `audit = true`, `auto_mode = false` |

Each key is also settable as `MANTHAN_CLI_<SECTION>__<KEY>`, as before. The docs page
`docs/site/src/content/docs/cli/settings.md` lists every key (each owner adds its rows).

## Server flags the agent reads

Client-visible flags in the server catalogue (`crates/manthan-flags`), fetched from
`GET /v1/flags`. The three Phase 2 names (`agent.default_permission_mode`,
`agent.bypass_mode_allowed`, `agent.compaction.threshold`) and these are added by 4.B
(pre-approved, request 366, including the catalogue count test, `docs/flags.md` and the docs
site):

| Flag | Type | Default | Meaning |
|---|---|---|---|
| `agent.auto_mode_allowed` | bool | true | auto mode may be chosen |
| `agent.sandbox.required` | bool | false | refuse unsandboxed `bash` |
| `agent.sandbox.network_allowlist` | list | `[]` | org-wide allowed hosts |
| `agent.mcp.allowed_servers` | list | `[]` (no limit) | MCP server names users may add |
| `agent.mcp.denied_servers` | list | `[]` | MCP server names nobody may use |
| `agent.hooks.managed_only` | bool | false | only managed/org hooks run |
| `agent.plugins.allowed_marketplaces` | list | `[]` (no limit) | marketplace names or URLs allowed |
| `agent.subagents.max_parallel` | int | 4 | cap on parallel subagents |
| `agent.media.vision_model` | string | `""` | default vision fallback model (`<provider>/<model>`) |
| `agent.memory.org_memory` | string | `""` | org memory text pushed to every session |

Flags are policy: they can only tighten what local config allows, except `agent.media.vision_model`
and `agent.memory.org_memory`, which supply defaults.
