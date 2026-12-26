---
title: Permissions and rules
description: Allow, ask and deny rules for the manthan agent's tools, and how approvals are remembered.
sidebar:
  order: 6
---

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

When the agent asks, the prompt shows the command, the diff or the URL. A file change's diff is
shown once, in the prompt (scroll it with Up/Down); the tool call above it says so, and shows
the diff again once you have answered. Press `y` to allow
once, `s` to allow for the rest of the session, `a` to allow always in this project, `n` to
deny, `d` to deny with a note for the model, or `e` to edit the proposed action and then allow
it. Only a plain `y` allows: Enter answers nothing. `Esc` denies and stops the turn.

Keys pressed while the prompt opens, or within half a second of it, do not answer it: if you
were still typing a message, the prompt says so and waits until the keyboard has been quiet for
that long. `ui.approval_key_delay_ms` sets the wait (`0` takes keys at once).

"Always" writes the rule to the git-ignored `<project>/.manthan/settings.local.json`, so your
approval is not shared with everyone who clones the project. In a folder you have not trusted,
"always" lasts only for the session.

In `manthan exec` nothing is asked: what the rules and the mode do not allow is refused, and the
model is told why.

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
