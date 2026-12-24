---
title: Modes
description: The four permission modes of the manthan agent and what each one allows without asking.
sidebar:
  order: 4
---

:::note[Coming in a later release]
The modes are implemented in the permission engine; switching them in the terminal interface
(Shift+Tab, `/mode`) and with `--mode` arrives with the CLI.
:::

A mode sets what the agent may do **without asking you**. Rules ([Permissions](../permissions/))
are checked first, and a deny rule always wins.

| Mode | Without asking | Asks for | Refuses |
|---|---|---|---|
| `plan` | reading and searching | — | edits, commands and everything else |
| `default` | reading inside the project | edits, commands, web fetches, anything outside the project | — |
| `accept-edits` | reading, and editing files inside the project | commands, web fetches, anything outside the project | — |
| `bypass` | everything | — | only what deny rules and the built-in sensitive-file rules forbid |

`bypass` is refused unless the environment variable `MANTHAN_CLI_ALLOW_BYPASS=1` is set. A
default mode can be set with `permissions.defaultMode` in a settings file.
