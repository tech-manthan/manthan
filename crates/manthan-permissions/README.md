# manthan-permissions

The permission engine (ARCHITECTURE-PLAN §11): every tool call is checked here before it runs.
Contract: `docs/specs/agent-interfaces.md` § Permissions. Owner: workstream 2.C.

- **Entry points**: `load(home, project_root, CliRules, OrgPolicy)` (reads the environment:
  `MANTHAN_CLI_ALLOW_BYPASS`, the user's home) and `RuleEngine::load(LoadOptions, ..)` (everything
  explicit; tests use it so they never touch the real home). `default_manthan_home()` honours
  `MANTHAN_CLI_HOME`.
- **Modes**: `plan` (reads and read-only commands inside the project), `default` (asks for
  edits, other commands, network, reads outside the project), `accept-edits` (also edits inside
  the project), `bypass` (refused unless `MANTHAN_CLI_ALLOW_BYPASS=1` and the server allows it).
- **Order**: org policy, deny rules (plus built-in sensitive-path denies), ask rules, allow rules
  and session approvals, mode default. Deny always wins.
- **Settings**: `~/.manthan/settings.json` (user), `.manthan/settings.json` (project),
  `.manthan/settings.local.json` (local), then `--allow/--ask/--deny`. Unknown keys and invalid
  rules are errors. "Always allow" writes to `ALWAYS_ALLOW_LAYER` (project file, request 93).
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
  unlock a built-in secret deny in any case (request 106). Accept-edits asks before writing
  `.git`, `.manthan`, `.claude`, `.vscode`, `.idea` and the Manthan home.

Known limits (Phase 4 sandbox, request 109): a path is checked when the call is checked, so a
symlink swapped in between check and run is not seen (TOCTOU; the sandbox closes it); recursive reads of a directory that contains a
secret (`grep -r x .`), interpreters reading files (`python -c 'open(".env")'`) and shell state
carried between calls of the persistent shell.

Fakes (`StaticPermissionEngine`, `ScriptedApprovalUi`) are in `testing`, behind `test-util`.
Tests: `tests/engine.rs` (table-driven, over a thousand command/rule/mode combinations).
