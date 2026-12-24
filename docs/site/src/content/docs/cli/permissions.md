---
title: Permissions and rules
description: Allow, ask and deny rules for the manthan agent's tools, and how approvals are remembered.
sidebar:
  order: 5
---

:::note[Coming in a later release]
The rule engine is implemented and tested; you will use it through the CLI when it ships.
:::

Rules decide, before the mode does, whether a tool call is allowed, needs your approval, or is
refused. They live in the `permissions` part of the [settings files](../settings/) and can be
added per run with `--allow` and `--deny`.

## Order

Deny rules → ask rules → allow rules (and approvals given this session) → the mode's default.
**Deny always wins.**

A shell command is split into its parts (`a && b`, `a | b`, `;`, `$(...)`, backticks,
subshells), and wrappers such as `env`, `sudo`, `xargs`, `sh -c` and `timeout` are looked
through. The command runs only if every part is allowed; one denied part denies it. Anything the
parser does not understand is asked about. Redirections (`> file`) count as writes.

## Rule syntax

`Tool` or `Tool(specifier)`. Tool names ignore case.

| Rule | Matches |
|---|---|
| `Bash(npm test)` | exactly that command |
| `Bash(npm test:*)` | `npm test` with any further arguments |
| `Edit(src/**)` | edits and writes to paths matching the glob, relative to the project root |
| `Read(./.env)` | reading that file |
| `Read(~/notes/**)`, `Read(//etc/hosts)` | `~/` is your home folder, `//` an absolute path |
| `WebFetch(domain:example.org)` | URLs on that host; `domain:*.example.org` includes subdomains |
| `Glob`, `Grep`, `Todo` | every call of that tool |

Paths are compared after resolving `..` and symlinks. A path outside the project (and outside
`additionalDirectories`) never matches a project-relative allow rule.

## Sensitive files

`.env*` files, `~/.ssh`, private keys, keychains and credential files (including
`~/.manthan/credentials.json`) are denied by built-in rules. Only an allow rule naming the exact
path overrides one.

## Answering an approval

When the agent asks, you can allow once, allow for the rest of the session, allow always in this
project (the rule is written to `<project>/.manthan/settings.json`), deny with a note for the
model, or edit the proposed action and then allow it.

## Example

```json
{
  "permissions": {
    "allow": ["Bash(npm test:*)", "Edit(src/**)"],
    "ask": ["Bash(git push:*)"],
    "deny": ["Read(./.env)", "WebFetch(domain:internal.example.test)"]
  }
}
```
