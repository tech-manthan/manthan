---
title: Slash commands
description: Every / command of the manthan terminal interface, what it shows or does, its arguments, and how to switch it off.
sidebar:
  order: 4
---

:::note[Early release]
Commands and their output may still change before the first release.
:::

Type `/` at the start of the input to open the [commands menu](../keyboard/#the-commands-menu):
it lists every command with a one-line description, narrows as you type, and scrolls with
Up and Down. `/help` shows the same list grouped as on this page, with the keys.

Vim keys, Esc Esc to rewind, `#` notes and the other switched features are on
[Terminal features](../terminal/).

## Session

| Command | What it does |
|---|---|
| `/clear` (`/reset`) | forget the conversation; the transcript stays on disk |
| `/compact [instructions]` | summarise older turns now, optionally saying what to keep |
| `/context` | tokens the next request sends against the model's window |
| `/cost` (`/usage`) | this session's tokens, your plan's limits and today's use |
| `/resume [session id]` | list this project's sessions, or resume one |
| `/rename <title>` | name this session |
| `/rewind [<n>\|first [files\|conversation\|both]]` | list checkpoints, go back to one, or to before the first turn ([Checkpoints](../checkpoints/)) |
| `/export [file]` | write the conversation to a Markdown file |
| `/copy [all]` | copy the last answer (or the whole conversation) to the clipboard |
| `/quit` (`/exit`) | leave (also Ctrl+D on an empty input) |

### /cost

Shows the input and output tokens of this session (for a resumed session, all its turns), and,
when you are logged in to Manthan Server, what `GET /v1/me` says about your account: the plan's
name, the tokens used today (UTC) against the plan's daily limit and what is left, and the
plan's other limits (requests a minute, requests at once, context and answer size). Without a
login it says so. Your login token is used for the request and never shown.

### /rename

`/rename fix the parser` gives the session a title, shown by `/resume` and
`manthan sessions list`. A new session takes its first message as its title, so rename it after
you have sent something.

### /export

`/export` writes the conversation (your messages, the answers, each tool call with its diff or
output, warnings and errors) to `manthan-session-<session id>.md` in the working directory.
`/export notes/today.md` picks the name (relative to the working directory). An existing file is
never overwritten: give another name.

### /copy

`/copy` puts the last answer on the clipboard; `/copy all` puts the whole conversation, as
`/export` writes it.

The copy goes through your terminal with the OSC 52 escape sequence, so it also works in a
session over SSH and needs nothing installed. Some terminals ask first or need it allowed:

- iTerm2: Settings > General > Selection, "Applications in terminal may access clipboard".
- tmux: `set -g set-clipboard on` in `~/.tmux.conf` (manthan wraps the sequence for tmux).
- kitty, WezTerm, Ghostty, Windows Terminal and the VS Code terminal allow it by default.
- Apple Terminal does not support OSC 52: use `/export` instead.

Very large copies (over about 100 KB) are dropped by some terminals; `/export` has no limit.

## Model and mode

| Command | What it does |
|---|---|
| `/model [provider/model]` | list models, or switch |
| `/thinking [low\|medium\|high\|default]` (`/think`) | how much a thinking model thinks before it answers; `default` goes back to `agent.reasoning` |
| `/mode [plan\|default\|accept-edits\|bypass]` | show or set the [permission mode](../modes/) |
| `/permissions` | the active rules and where each comes from |
| `/config` (`/settings`) `[prefix]` | every setting, its value and where it comes from |
| `/config set <key> <value>` | change a `[ui]` setting in `config.toml` |
| `/output-style [name]` | list [output styles](../output-styles/), or choose one for the next sessions |

### /config

`/config` lists the effective settings, one per line: the key, the value, and where the value
comes from: `default`, `config file`, `environment` (a `MANTHAN_CLI_*` variable), `--set`, or
`server policy` (the server's flags, which can only tighten). `/config ui` shows only the keys
that start with `ui`. Values whose key looks like it holds a secret are shown as `(hidden)`.

`/config set ui.shell_mode false` writes the key into `config.toml` and applies it to the running
session where it can (`color` and `show_reasoning` apply from the next start). Only the `[ui]`
keys can be set this way; any other key is refused with the list of the keys that can. Booleans
take `true`/`false` (or `on`/`off`), numbers a whole number. If a `MANTHAN_CLI_*` variable or
`--set` gives the same key, it still wins in this run, and the command says so.

## Project

| Command | What it does |
|---|---|
| `/init` | have the agent write `AGENTS.md`, the project instructions |
| `/memory` | edit `AGENTS.md` in your editor |
| `/diff` | the project's uncommitted changes and untracked files |
| `/review [branch\|commit\|range]` | have the agent review changes |
| `/hooks` | the configured [hooks](../hooks/), where each comes from, and which are skipped |
| `/skills` | the [skills](../skills/) and [custom commands](../custom-commands/) found |
| `/agents` | the agents [subagents](../subagents/) can use, with their tools and model |
| `/tasks [kill <id>]` | background commands, subagents and schedules of the session; stop one |
| `/plugin [action]` | the [plugins](../plugins/) of this session; `/plugin install <id>` and the other `manthan plugin` actions |
| `/mcp [login <server>]` | the [MCP servers](../mcp/) with their state and tools; sign in to one |
| `/sandbox` | the [OS sandbox](../sandbox/): how commands run, files, network, proxy, refused hosts |

### /memory

Opens `AGENTS.md` at the project root (the file the agent loads into every session; see
[Sessions and memory](../sessions/)) in the editor named by `$VISUAL`, or else `$EDITOR`. The file
is created with a short heading when it does not exist. The interface steps aside while the
editor runs and comes back when it exits. With neither variable set, it shows the file's path.
The agent reads the file when a session starts, so the next session (or `/resume` of this one)
uses the change.

Set the editor in your shell profile, for example `export EDITOR=vim` or, for VS Code,
`export VISUAL="code --wait"` (`--wait` keeps the command running until you close the file).

### /diff

Shows `git diff HEAD` (staged and unstaged changes; in a repository without commits yet, the
staged and the unstaged changes) with added lines in green and removed lines in red, and the untracked
files that `.gitignore` does not exclude. It needs `git` on the `PATH` and a git repository.

### /review

Sends the agent a review task: look at the uncommitted changes (`git status`, `git diff HEAD`,
untracked files), read what it needs, and report bugs, missed edge cases, security problems,
error handling, unclear code and missing tests, ordered by severity, with file, line and a fix,
and a one-line verdict. It is asked not to edit anything; its commands still go through the
permission rules.

`/review main..HEAD`, `/review my-branch` or `/review 3f2a1c9` reviews that range, branch or
commit instead. Only names made of letters, digits and `. _ / - ~ ^ @ { } :` are accepted.

## Account

| Command | What it does |
|---|---|
| `/status` | server, login, model, mode, session, settings sources |
| `/login [server-url]` | log in to Manthan Server |
| `/logout` | log out of the server and delete the stored tokens |

### /status

The lines of `manthan status` (CLI version, home folder, config file, server, who is logged in
and for how long the access token is valid, cached server flags, the configured model, the
providers, the project and whether its settings are trusted), then this session's id, the model
and mode in use, the working directory, and the settings sources: the config file, the
`settings.json` files that exist, the names of the `MANTHAN_CLI_*` variables that are set and how
many `--set` values there are. It reads only local files.

### /login and /logout

`/login` runs the same device login as [`manthan login`](../sign-in/): it shows the address to
open and the code to enter, waits for you to approve it in the browser, stores the tokens, and
updates `config.toml`. The interface keeps working while it waits. With no URL it uses
`[server] url` from `config.toml`; the first time, give the server's address:
`/login https://your-server.example`. When the server offers several models and none is chosen
yet, the first is selected; switch with `/model`.

The agent picks the new login up when it starts, so after `/login` leave and run
`manthan resume <session id>` (the command says the id) to go on with this session.

`/logout` forgets the login of the configured server and asks the server to end it.

## Help

| Command | What it does |
|---|---|
| `/help` (`/?`) | commands by group, keys, approval answers |
| `/doctor` | check the server, the login, the model, the config file and git |
| `/terminal-setup` | how to make Shift+Enter add a new line in your terminal |
| `/version` | the CLI's version, OS and architecture |
| `/release-notes` | what is new, and where the documentation is |
| `/bug` | how to report a problem, with the details to include |

### /doctor

Runs these checks and prints each as `ok` or `FAIL`, with what it found and, for a failure, the
fix:

| Check | Passes when |
|---|---|
| config file | `config.toml` (with the `MANTHAN_CLI_*` variables and `--set`) parses, or there is none yet |
| server | `GET /readyz` on `[server] url` answers 200 |
| login | the stored login works for `GET /v1/me` (an expired access token is refreshed first) |
| model | the selected model's provider is configured and lists the model |
| git | `git --version` runs |

### /terminal-setup

Explains, for the terminal it runs in (from `TERM_PROGRAM`, `TERM` and `WT_SESSION`), how to make
Shift+Enter add a new line. Terminals with the kitty keyboard protocol (kitty, WezTerm, Ghostty,
foot) need nothing. manthan never changes your terminal's settings itself.

| Terminal | What to do |
|---|---|
| iTerm2 | Settings > Profiles > Keys > Key Mappings, +: Shift+Return, action "Send Hex Code", `0x1b 0x0d` |
| VS Code | in `keybindings.json`: `{ "key": "shift+enter", "command": "workbench.action.terminal.sendSequence", "args": { "text": "\u001b\r" }, "when": "terminalFocus" }` |
| Windows Terminal | in `settings.json` under `actions`: `{ "command": { "action": "sendInput", "input": "\u001b\r" }, "keys": "shift+enter" }` |
| Apple Terminal | it cannot tell Shift+Enter from Enter: turn on Settings > Profiles > Keyboard > "Use Option as Meta key" and use Option+Enter |

Everywhere, Alt+Enter, Ctrl+J and `\` before Enter add a new line.

### /release-notes and /bug

There is no changelog yet: `/release-notes` shows the version and the address of this
documentation on your server (`<server>/docs/cli/`). `/bug` lists what to put in a report (the
version, the session id, the model) and where the log is when manthan runs with
`RUST_LOG=debug`. Nothing is sent anywhere.

## Switching commands off

Each command that does more than show help has a `[ui]` setting, on by default. Switched off, it
is left out of the menu and `/help`, and typing it says which setting turned it off.

| Setting | Command |
|---|---|
| `init_command` | `/init` |
| `context_command` | `/context` |
| `status_command` | `/status` |
| `cost_command` | `/cost`, `/usage` |
| `doctor_command` | `/doctor` |
| `config_command` | `/config`, `/settings` |
| `export_command` | `/export` |
| `copy_command` | `/copy` |
| `diff_command` | `/diff` |
| `review_command` | `/review` |
| `memory_command` | `/memory` |
| `rename_command` | `/rename` |
| `rewind_command` | `/rewind` |
| `login_command` | `/login`, `/logout` |
| `mcp_command` | `/mcp` |
| `sandbox_command` | `/sandbox` |

For example `manthan --set ui.login_command=false`, or in `config.toml`:

```toml
[ui]
login_command = false
```
