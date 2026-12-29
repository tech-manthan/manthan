# manthan-permissions

The permission engine (ARCHITECTURE-PLAN §11): every tool call is checked here before it runs.
Contract: `docs/specs/agent-interfaces.md` § Permissions.

- **Entry points**: `load(home, project_root, CliRules, OrgPolicy)` (reads the environment:
  `MANTHAN_CLI_ALLOW_BYPASS`, the user's home) and `RuleEngine::load(LoadOptions, ..)` (everything
  explicit; tests use it so they never touch the real home). `default_manthan_home()` honours
  `MANTHAN_CLI_HOME`.
- **From settings**: `RuleEngine::from_settings(LoadOptions, &EffectiveSettings, EnginePolicy)`
  builds the engine from the merged `manthan-settings` layers (managed, org, command line, local,
  project, user); every rule keeps its source (`RuleSource`, with `label()` and `removable()`).
  `EnginePolicy` carries `--mode`, `[permissions] auto_mode` and whether the sandbox is
  available (also `PermissionEngine::set_sandbox_available` later).
- **Modes**: `plan` (reads and read-only commands inside the project), `default` (asks for
  edits, other commands, network, reads outside the project), `accept-edits` (also edits inside
  the project), `auto` (also commands, run in the OS sandbox, except outward-facing ones, those
  reaching outside the project and the ones only known at run time: `auto.rs`), `bypass`
  (refused unless `MANTHAN_CLI_ALLOW_BYPASS=1` and no policy layer disables it).
- **Order**: a `PreToolUse` hook's deny, deny rules (policy first, plus built-in sensitive-path
  denies), ask rules, a hook's ask, allow rules and session approvals, a hook's allow (skips
  only the mode's question), mode default. Deny always wins. Core passes the hook answer in
  `CheckContext` to `check_with`; engines without hook knowledge get `apply_hook`.
- **Tools**: MCP rules `mcp__server__tool`, `mcp__server`, `mcp__server__*` (exact names; an MCP
  tool asks once per session without a rule); `WebSearch(domain:)`, `Browser(domain:)`, and
  `WebFetch(domain:)` for every URL tool; bare `Edit` covers notebook edits.
- **Locks**: with `allowManagedPermissionRulesOnly` only managed and org rules apply and no
  approval outlives its call (`rules_locked()`).
- **Audit** (`audit.rs`): `Audited` wraps any engine and appends every decision and answer to
  an owner-only `audit.jsonl` (`AuditLog`), never tool inputs or file contents.
- **Settings files**: unknown keys and invalid rules are errors naming the file. "Always allow"
  writes to `ALWAYS_ALLOW_LAYER`; `remove_rule` rewrites the user or local file.
- **Shell commands** (`shell.rs`, `commands.rs`): parsed with tree-sitter-bash into every simple
  command, including `&&`, `||`, `;`, `|`, subshells, groups, `$(...)`, backticks, `<(...)`,
  control flow and function bodies. Quotes and escapes are removed, `~`/`$HOME`/`$PWD`
  expanded, `cd` followed. Wrappers (`env`, `sudo`, `xargs`, `sh -c`, `bash -c`, `eval`,
  `nohup`, `timeout`, `command`, `exec`, `find -exec`, `watch`, ...) are unwrapped and the
  inner command checked too. Deny rules match by program base name ignoring case, with short
  flags split and compared as a set. Anything not understood asks; it is never allowed by the
  mode.
- **Paths**: normalised, symlinks resolved and shell globs expanded on disk
  (`LoadOptions::inspect_fs`), compared case-insensitively for denies. Built-in denies cover
  `.env*`, keys (`~/.ssh`, `*.pem`, `id_*`), key chains and credential files; only an allow
  rule naming the exact path overrides one.

- **Untrusted projects**: `LoadOptions::trust_project_settings = false` makes the project's
  own settings files only tighten (deny/ask rules, plan mode); allow rules from them never
  unlock a built-in secret deny in any case. Accept-edits asks before writing
  `.git`, `.manthan`, `.claude`, `.vscode`, `.idea` and the Manthan home.

Known limits (until the sandbox lands): a path is checked when the call is checked, so a
symlink swapped in between check and run is not seen (TOCTOU; the sandbox closes it); recursive reads of a directory that contains a
secret (`grep -r x .`), interpreters reading files (`python -c 'open(".env")'`) and shell state
carried between calls of the persistent shell.

Fakes (`StaticPermissionEngine`, `ScriptedApprovalUi`) are in `testing`, behind `test-util`.
Tests: `tests/engine.rs` (table-driven, over a thousand command/rule/mode combinations) and
`tests/v1.rs` (settings layers, auto mode, hooks, MCP and new-tool rules, locks, removal, audit).
