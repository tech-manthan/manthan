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

A `PreToolUse` hook's `deny` → deny rules → ask rules → a hook's `ask` → allow rules (and
approvals given this session) → a hook's `allow` → the mode's default. **Deny always wins.**
Managed and server-policy rules are checked before everyone else's.

A hook's `allow` skips only the mode's question: deny and ask rules, the server policy, plan mode
and commands that cannot be checked (unreadable syntax, programs named by a variable) still
apply. A hook's `ask` asks even when a rule or the mode would allow, and a hook's `deny` denies
with the hook's reason. Hooks are set up in the [settings files](../settings/) (`hooks`).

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
| `WebSearch(domain:example.org)`, `Browser(domain:example.org)` | searches or browser pages on that host |
| `Edit` | every edit, write, notebook edit and language-server rename (`lsp_rename`) |
| `Read` | every file read and language-server lookup (`lsp`) |
| `NotebookEdit`, `Lsp`, `LspRename`, `Glob`, `Grep`, `Todo` | every call of that tool |
| `mcp__tracker__list_issues` | that tool of the MCP server `tracker` |
| `mcp__tracker`, `mcp__tracker__*` | every tool of the MCP server `tracker` |

`WebFetch(domain:...)` rules apply to every tool that opens a URL (web fetch, web search, the
browser); `WebSearch` and `Browser` rules only to their own tool. MCP names are compared exactly
(`mcp__track_er` is another server), and a built-in tool's rule never covers an MCP tool.
Without a rule, an MCP tool asks the first time in a session and then runs; in plan mode only
read-only MCP tools that an allow rule names run.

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

## Seeing and removing rules

`/permissions` lists every rule in force, numbered, with where it comes from (managed settings,
server policy, the command line, `.manthan/settings.local.json`, `.manthan/settings.json`,
`~/.manthan/settings.json`, this session or the built-in rules), the settings that were not
applied and why (for example a project setting in a folder you have not trusted), and where the
audit log is.

`/permissions remove <number or rule>` removes one of your own rules: from
`~/.manthan/settings.json` or `.manthan/settings.local.json` (the file is rewritten, its other
keys kept), from the command line or from this session. Managed, server-policy and built-in rules
are fixed, and so are the shared project file's rules: edit that file in the repository.

## Policy from the server

When you are signed in to Manthan Server, its `agent.*` flags and its policy
(`GET /v1/agent/policy`, a settings file your administrator writes) form the `server policy`
layer, above your own files. Its deny and ask rules always apply. With
`allowManagedPermissionRulesOnly`, only managed and server rules apply: your own allow rules are
ignored and approvals last for one call. The policy is cached in `~/.manthan/policy.json`; a
cached policy that is not a valid settings file stops the CLI with an error rather than being
ignored.

## Audit log

Every permission decision and every answer you give is appended to
`~/.manthan/projects/<project>/audit.jsonl` (owner-only), one JSON object per line: the time,
the session and call, the tool, what it touches (the command, the paths, the URL without its
query), the decision, the deciding rule and its source, the hooks that answered, and who decided
(`rule`, `policy`, `mode`, `hook` or `user`). Tool inputs and file contents are never written.
`[permissions] audit = false` in `config.toml` turns it off.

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
