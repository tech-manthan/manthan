---
title: Modes
description: The five permission modes of the manthan agent and what each one allows without asking.
sidebar:
  order: 5
---

A mode sets what the agent may do **without asking you**. Rules ([Permissions](../permissions/))
are checked first, and a deny rule always wins.

| Mode | Without asking | Asks for | Refuses |
|---|---|---|---|
| `plan` | reading and searching | — | edits, commands and everything else |
| `default` | reading inside the project | edits, commands, web fetches, anything outside the project | — |
| `accept-edits` | reading, and editing files inside the project | commands, web fetches, anything outside the project | — |
| `auto` | reading, editing inside the project, and commands run in the OS sandbox | outward-facing commands (push, publish, deploy, ssh, ...), anything outside the project, web fetches, MCP tools | — |
| `bypass` | everything | — | only what deny rules and the built-in sensitive-file rules forbid |

`bypass` is refused unless the environment variable `MANTHAN_CLI_ALLOW_BYPASS=1` is set, and
when managed settings, the server policy or your user settings set `disableBypassMode`, or the
server flag `agent.bypass_mode_allowed` is off. A default mode can be set with
`permissions.defaultMode` in a settings file or `--mode` on the command line; in the terminal
interface Shift+Tab (default → accept-edits → plan → auto, when auto is available) or `/mode`
switches it. `/mode` lists the modes and says why one is not available.

## Auto mode

Auto mode is off by default. It can be chosen only when all three hold:

- `[permissions] auto_mode = true` in `config.toml`;
- the server does not forbid it (flag `agent.auto_mode_allowed`);
- the OS sandbox is available, so commands cannot write outside the project or reach the network
  beyond the allowed hosts.

In auto mode a shell command runs without asking unless it is outward-facing (`git push`,
`git reset --hard`, `npm publish`, `docker push`, `kubectl apply`, `terraform apply`, `gh pr
create`, `ssh`, `curl -X POST`, ... the list is built in), is listed in
`sandbox.excludedCommands` (it runs outside the sandbox), changes to or reads a folder outside
the project, writes outside the project and the temporary folder, deletes a directory tree
outside the temporary folder, or uses paths only known when it runs (`$VAR`, `$(...)`). Those ask
as in `default` mode. Deny and ask rules apply as always. If the sandbox stops being available,
commands ask again. `defaultMode: "auto"` that cannot be honoured starts in `default` with a
note.

`sandbox.autoAllowBashIfSandboxed: true` in a settings file gives the same for shell commands in
`default` and `accept-edits` mode, while the sandbox is available.
